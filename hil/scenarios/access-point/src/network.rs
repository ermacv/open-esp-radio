//! The device's network, and the router that joins it.

use std::io::Read as _;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use oer_hil_host_echo::traffic::came;
use oer_hil_host_harness::{Cause, Cx, Failure, Need, Operating, Operation};
use oer_hil_services_access_point::{NameNetwork, Named, Security, Serve, Served};
use oer_lab_records::claims::spectrum::{self, Emits};
use oer_lab_records::readiness::ROUTER;
use oer_lab_records::router::{EchoCount, RouterOperation};
use oer_lab_records::station::{
    StationAddress, StationJoined, StationLeft, StationProfile, StationSecurity,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::{ANSWER, DUT};

/// The network's channel, 20 MHz wide: the image's.
pub const CHANNEL: u8 = 13;
const ON: Ghz2_4Channel = match Ghz2_4Channel::new(CHANNEL, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 is one of 2.4 GHz"),
};
pub const NEEDS: [Need; 2] = [
    Need::Exclusive(ROUTER),
    Need::Air {
        channel: ON,
        need: spectrum::Need::Strict,
        emits: Emits::Normal,
    },
];

/// The access point there, and the first address that it leases: of a run's one client.
pub const ACCESS_POINT: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 1);
pub const CLIENT: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 2);

/// How long the router may take to join, its DHCP among it, and to leave.
const JOINS: Duration = Duration::from_secs(90);
const LEAVES: Duration = Duration::from_secs(40);
/// How long the network may take to come up: a radio's whole start.
const SERVES: Duration = Duration::from_secs(20);

/// A network of the device's, its name and its password drawn for the case. Neither is printed or kept.
pub struct Network {
    name: String,
    password: String,
    security: Security,
}

impl Network {
    /// One that is joined by `security`, which the device is told: how long its secret took, in microseconds.
    pub fn named(cx: &mut Cx<'_>, security: Security) -> Result<(Self, u32), Failure> {
        let network = Self {
            name: format!("oer-hil-{}", random(4)?),
            password: random(16)?,
            security,
        };
        let took = network.names(cx)?;
        Ok((network, took))
    }

    /// The device is told it.
    pub fn names(&self, cx: &mut Cx<'_>) -> Result<u32, Failure> {
        let long = |_| Failure::Defect("a name or a password is too long".to_owned());
        let asked = NameNetwork {
            name: heapless::Vec::from_slice(self.name.as_bytes()).map_err(long)?,
            password: heapless::Vec::from_slice(self.password.as_bytes()).map_err(long)?,
            security: self.security,
        };
        match cx.device(DUT)?.call(asked, ANSWER)? {
            Named::Taken { secret_us } => Ok(secret_us),
            other => Err(Failure::Fail(format!(
                "the network was not taken: {other:?}"
            ))),
        }
    }

    /// The device serves it.
    pub fn serves(&self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        match cx.device(DUT)?.call(Serve, SERVES)? {
            Served::Serves { channel: CHANNEL } => Ok(()),
            other => Err(Failure::Fail(format!(
                "the network does not run: {other:?}"
            ))),
        }
    }

    /// The router joins it, and carries what this host sends to
    /// [`ACCESS_POINT_OVER_THE_ROUTER`](oer_lab_records::station::ACCESS_POINT_OVER_THE_ROUTER) there.
    pub fn joined_by_the_router(&self, cx: &mut Cx<'_>, name: &str) -> Result<Joined, Failure> {
        let profile = StationProfile {
            ssid: self.name.clone(),
            passphrase: self.password.clone(),
            password_identifier: None,
            channel: CHANNEL,
            security: match self.security {
                Security::Wpa2 => StationSecurity::Wpa2,
                Security::Wpa3 | Security::Wpa2AndWpa3 => StationSecurity::Wpa3,
                Security::Wpa3Overriding => StationSecurity::Wpa3Overriding,
            },
            address: StationAddress::Dhcp,
        };
        let request = RouterOperation::Join {
            profile,
            forward_host: Some(this_host()?),
        };
        let joins = cx.operate(name, Operation::Router { request })?;
        joins.ready(JOINS)?;
        Ok(Joined(joins))
    }
}

/// The router, joined.
pub struct Joined(Operating);

impl Joined {
    /// It leaves: what it said as it joined, and what its radio carried.
    pub fn leaves(self) -> Result<(StationJoined, StationLeft), Failure> {
        let given = self.0.end(LEAVES)?;
        let unread =
            |error: String| Failure::NotJudged(Cause::Stand, format!("the router: {error}"));
        let said = std::fs::read(&given.file).map_err(|error| unread(error.to_string()))?;
        let joined = serde_json::from_slice(&said).map_err(|error| unread(error.to_string()))?;
        let left =
            serde_json::from_value(given.result).map_err(|error| unread(error.to_string()))?;
        Ok((joined, left))
    }
}

/// Ten pings of the router to the access point: the round trips of those that came back, in microseconds.
pub fn pings(cx: &mut Cx<'_>, name: &str) -> Result<Vec<u64>, Failure> {
    let count = EchoCount::Ten;
    let request = RouterOperation::Ping {
        address: ACCESS_POINT,
        count,
    };
    came(
        cx.operate(name, Operation::Router { request })?,
        count.get(),
    )
}

/// `octets` of the host's random source, as hexadecimal digits.
fn random(octets: usize) -> Result<String, Failure> {
    let mut drawn = vec![0; octets];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut drawn))
        .map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("the host's random source: {error}"))
        })?;
    Ok(drawn.iter().map(|octet| format!("{octet:02x}")).collect())
}

/// The address from which this host reaches the router's radio.
fn this_host() -> Result<Ipv4Addr, Failure> {
    let of = || -> std::io::Result<SocketAddr> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        // A socket for datagrams sends nothing as it is connected.
        socket.connect((oer_lab_records::station::ACCESS_POINT_OVER_THE_ROUTER, 9))?;
        socket.local_addr()
    };
    match of() {
        Ok(SocketAddr::V4(own)) => Ok(*own.ip()),
        Ok(SocketAddr::V6(own)) => Err(Failure::NotJudged(
            Cause::Stand,
            format!("this host is at {own}"),
        )),
        Err(error) => Err(Failure::NotJudged(
            Cause::Stand,
            format!("this host's way to the router: {error}"),
        )),
    }
}
