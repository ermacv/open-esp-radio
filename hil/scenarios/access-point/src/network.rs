//! The device's network, and the radios of the stand that join it: the router's, and the laptop's, which is this host.

use std::io::Read as _;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use oer_hil_host_echo::traffic::came;
use oer_hil_host_harness::{Cause, Cx, Failure, Need, Operating, Operation, check};
use oer_hil_services_access_point::{Halt, NameNetwork, Named, Security, Serve, Served};
use oer_lab_records::claims::spectrum::{self, Emits};
use oer_lab_records::laptop::LaptopOperation;
use oer_lab_records::phone::{
    PhoneEchoes, PhoneFound, PhoneJoined, PhoneKey, PhoneOperation, PhoneWifi,
};
use oer_lab_records::readiness::{LAPTOP, PHONE, ROUTER};
use oer_lab_records::router::{CaptureWidth, EchoCount, HeldRate, RouterOperation};
use oer_lab_records::station::{
    StationAddress, StationJoined, StationLeft, StationPower, StationProfile, StationSecurity,
    StationTells, StationTried,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::{ANSWER, DUT};

/// The network's channel, 20 MHz wide: the image's.
pub const CHANNEL: u8 = 13;
const ON: Ghz2_4Channel = match Ghz2_4Channel::new(CHANNEL, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 is one of 2.4 GHz"),
};
pub const NEEDS: [Need; 2] = [Need::Exclusive(ROUTER), AIR];
/// Those of a case with the laptop, too.
pub const NEEDS_OF_BOTH: [Need; 3] = [Need::Exclusive(ROUTER), Need::Exclusive(LAPTOP), AIR];
/// Those of a case with the phone.
pub const NEEDS_OF_ALL: [Need; 4] = [
    Need::Exclusive(ROUTER),
    Need::Exclusive(LAPTOP),
    Need::Exclusive(PHONE),
    AIR,
];
const AIR: Need = Need::Air {
    channel: ON,
    need: spectrum::Need::Strict,
    emits: Emits::Normal,
};

/// The access point there, and the first address that it leases: of a run's one client.
pub const ACCESS_POINT: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 1);
pub const CLIENT: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 2);
/// One that it does not lease: the router's beside another client, whose leases are the device's from case to case.
pub const ROUTER_THERE: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 100);
const PREFIX: u8 = 24;

/// How long the router may take to join, its DHCP among it, and to leave.
const JOINS: Duration = Duration::from_secs(90);
const LEAVES: Duration = Duration::from_secs(40);
/// How long the laptop tries with a password that is not the network's.
const TRIES: u8 = 15;
/// How long the phone may take for a join, which has 60 s, or a forgetting.
const TAKES: Duration = Duration::from_secs(90);
/// How long the network may take to come up: a radio's whole start.
const SERVES: Duration = Duration::from_secs(20);

/// What is kept of each frame that the router hears: radiotap, and the elements of an Association Request.
pub const KEPT: u16 = 512;
/// Where the headers are enough.
pub const KEPT_OF_A_STREAM: u16 = 128;

/// A network of the device's, its name and its password drawn for the case. Neither is printed or kept.
pub struct Network {
    name: String,
    password: String,
    pub security: Security,
}

impl Network {
    /// One that is joined by `security`, which the device is told: how long its secret took, in microseconds.
    pub fn named(cx: &mut Cx<'_>, security: Security) -> Result<(Self, u32), Failure> {
        let name = format!("oer-hil-{}", random(4)?);
        Self::called(cx, name, security)
    }

    /// The same of a name that others ask for.
    pub fn called(
        cx: &mut Cx<'_>,
        name: String,
        security: Security,
    ) -> Result<(Self, u32), Failure> {
        let network = Self {
            name,
            password: random(16)?,
            security,
        };
        // That of a case that failed may run yet.
        cx.device(DUT)?.call(Halt, ANSWER)?;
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

    /// The station of ours on the board of `role` is told it.
    pub fn names_to(&self, cx: &mut Cx<'_>, role: &str) -> Result<(), Failure> {
        use oer_hil_services_station as station;
        let long = |_| Failure::Defect("a name or a password is too long".to_owned());
        let asked = station::NameNetwork {
            name: heapless::Vec::from_slice(self.name.as_bytes()).map_err(long)?,
            password: heapless::Vec::from_slice(self.password.as_bytes()).map_err(long)?,
            security: station::Security::Wpa2AndWpa3,
        };
        let named = cx.device(role)?.call(asked, ANSWER)?;
        check(
            matches!(named, station::Named::Taken { .. }),
            format!("{role} did not take the network: {named:?}"),
        )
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
        self.router_joins(cx, name, StationAddress::Dhcp)
    }

    /// The same at [`ROUTER_THERE`].
    pub fn joined_by_the_router_there(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
    ) -> Result<Joined, Failure> {
        let address = StationAddress::Static {
            address: ROUTER_THERE,
            prefix: PREFIX,
            access_point: ACCESS_POINT,
        };
        self.router_joins(cx, name, address)
    }

    /// What a client of it is told, which joins by `security` where it has both ways.
    fn profile(&self, security: StationSecurity) -> StationProfile {
        StationProfile {
            ssid: self.name.clone(),
            passphrase: self.password.clone(),
            password_identifier: None,
            channel: CHANNEL,
            security,
            address: StationAddress::Dhcp,
            power: StationPower::Awake,
            tells: StationTells::Events,
        }
    }

    /// The laptop joins it by `security`.
    pub fn joined_by_the_laptop(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        (security, power): (StationSecurity, StationPower),
    ) -> Result<Joined, Failure> {
        self.laptop_joins(
            cx,
            name,
            StationProfile {
                power,
                ..self.profile(security)
            },
        )
    }

    /// The same awake, and behind its leaving it says which IGTK it was given.
    pub fn joined_by_the_laptop_that_tells_its_keys(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        security: StationSecurity,
    ) -> Result<Joined, Failure> {
        self.laptop_joins(
            cx,
            name,
            StationProfile {
                tells: StationTells::Keys,
                ..self.profile(security)
            },
        )
    }

    fn laptop_joins(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        profile: StationProfile,
    ) -> Result<Joined, Failure> {
        let request = LaptopOperation::Join { profile };
        let joins = cx.operate(name, Operation::Laptop { request })?;
        joins.ready(JOINS)?;
        Ok(Joined(joins))
    }

    /// So many clients of the router's radio join it and send at the rate `held`, or at the router's choice, each of which carries what this host sends to its address there.
    pub fn joined_by_many(
        &self,
        clients: u8,
        held: Option<HeldRate>,
    ) -> Result<Operation, Failure> {
        let request = RouterOperation::JoinMany {
            profile: self.profile(self.of_the_router()),
            clients,
            held,
            forward_host: Some(this_host()?),
        };
        Ok(Operation::Router { request })
    }

    /// The laptop tries to join it with its own password.
    pub fn tried_by_the_laptop(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        security: StationSecurity,
    ) -> Result<StationTried, Failure> {
        tried(cx, name, self.profile(security))
    }

    /// The laptop tries to join it with a password that is not its own.
    pub fn tried_with_another_password(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        security: StationSecurity,
    ) -> Result<StationTried, Failure> {
        let profile = StationProfile {
            passphrase: random(16)?,
            ..self.profile(security)
        };
        tried(cx, name, profile)
    }

    /// The stand's phone is offered it, joins it by itself and has an address: by SAE where its RSN element has that.
    pub fn joined_by_the_phone(&self, cx: &mut Cx<'_>, name: &str) -> Result<PhoneJoined, Failure> {
        let request = PhoneOperation::Join {
            ssid: self.name.clone(),
            by: match self.security {
                // It knows nothing of the elements that override.
                Security::Wpa2 | Security::Wpa3Overriding => PhoneKey::Wpa2(self.password.clone()),
                Security::Wpa3 | Security::Wpa2AndWpa3 => PhoneKey::Wpa3(self.password.clone()),
            },
        };
        let given = cx
            .operate(name, Operation::Phone { request })?
            .finished(TAKES)?;
        serde_json::from_value(given.result)
            .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the phone: {error}")))
    }

    /// The phone has it no longer, as the lease's end would do.
    pub fn forgotten_by_the_phone(&self, cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
        let request = PhoneOperation::Forget {
            ssid: self.name.clone(),
        };
        cx.operate(name, Operation::Phone { request })?
            .finished(TAKES)?;
        Ok(())
    }

    /// By which way the router joins it.
    const fn of_the_router(&self) -> StationSecurity {
        match self.security {
            Security::Wpa2 => StationSecurity::Wpa2,
            Security::Wpa3 | Security::Wpa2AndWpa3 => StationSecurity::Wpa3,
            Security::Wpa3Overriding => StationSecurity::Wpa3Overriding,
        }
    }

    fn router_joins(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        address: StationAddress,
    ) -> Result<Joined, Failure> {
        let request = RouterOperation::Join {
            profile: StationProfile {
                address,
                ..self.profile(self.of_the_router())
            },
            forward_host: Some(this_host()?),
        };
        let joins = cx.operate(name, Operation::Router { request })?;
        joins.ready(JOINS)?;
        Ok(Joined(joins))
    }
}

/// The laptop tries to join by `profile` for a while.
fn tried(cx: &mut Cx<'_>, name: &str, profile: StationProfile) -> Result<StationTried, Failure> {
    let request = LaptopOperation::Try {
        profile,
        seconds: TRIES,
    };
    let given = cx
        .operate(name, Operation::Laptop { request })?
        .finished(Duration::from_secs(TRIES.into()).saturating_add(LEAVES))?;
    serde_json::from_value(given.result)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the laptop: {error}")))
}

/// The router or the laptop, joined.
pub struct Joined(Operating);

impl Joined {
    /// It leaves: what it said as it joined, and what its radio carried.
    pub fn leaves(self) -> Result<(StationJoined, StationLeft), Failure> {
        let given = self.0.end(LEAVES)?;
        let unread =
            |error: String| Failure::NotJudged(Cause::Stand, format!("the client: {error}"));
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

/// Ten pings of the laptop's radio.
pub fn pings_of_the_laptop(cx: &mut Cx<'_>, name: &str) -> Result<Vec<u64>, Failure> {
    let count = EchoCount::Ten;
    let request = LaptopOperation::Ping {
        address: ACCESS_POINT,
        count,
    };
    came(
        cx.operate(name, Operation::Laptop { request })?,
        count.get(),
    )
}

/// Ten pings of the phone to the access point.
pub fn pings_of_the_phone(cx: &mut Cx<'_>, name: &str) -> Result<Vec<u32>, Failure> {
    let count = EchoCount::Ten;
    let request = PhoneOperation::Ping {
        address: ACCESS_POINT,
        count,
    };
    let given = cx
        .operate(name, Operation::Phone { request })?
        .finished(JOINS)?;
    serde_json::from_value::<PhoneEchoes>(given.result)
        .map(|echoes| echoes.answered_us)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the phone: {error}")))
}

/// The address at which the phone's system finds the host `host` of the local network.
pub fn the_phone_finds(
    cx: &mut Cx<'_>,
    name: &str,
    host: &str,
) -> Result<Option<Ipv4Addr>, Failure> {
    let request = PhoneOperation::Find {
        name: host.to_owned(),
    };
    let given = cx
        .operate(name, Operation::Phone { request })?
        .finished(JOINS)?;
    serde_json::from_value::<PhoneFound>(given.result)
        .map(|found| found.address)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the phone: {error}")))
}

/// Where the phone's Wi-Fi is, as it says.
pub fn the_phone_is(cx: &mut Cx<'_>, name: &str) -> Result<PhoneWifi, Failure> {
    let request = PhoneOperation::State;
    let given = cx
        .operate(name, Operation::Phone { request })?
        .finished(JOINS)?;
    serde_json::from_value(given.result)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the phone: {error}")))
}

/// The laptop's address there: the one of the device's leases that is this host's.
pub fn the_laptop_s() -> Result<Ipv4Addr, Failure> {
    (CLIENT.to_bits()..ROUTER_THERE.to_bits())
        .map(Ipv4Addr::from_bits)
        .find(|own| UdpSocket::bind((*own, 0)).is_ok())
        .ok_or_else(|| {
            Failure::NotJudged(
                Cause::Stand,
                "this host has no address in the device's network".to_owned(),
            )
        })
}

/// The router listens to the network's channel; what it hears goes to the run's `file`.
pub fn the_router_listens(cx: &mut Cx<'_>, file: &str, octets: u16) -> Result<Operating, Failure> {
    let request = RouterOperation::MonitorCapture {
        channel: CHANNEL,
        width: CaptureWidth::Ht20,
        octets,
    };
    let listening = cx.operate(file, Operation::Router { request })?;
    listening.ready(JOINS)?;
    Ok(listening)
}

/// The laptop listens, and keeps the headers.
pub fn the_laptop_listens(cx: &mut Cx<'_>, file: &str) -> Result<Operating, Failure> {
    let request = LaptopOperation::Listen {
        channel: CHANNEL,
        width: CaptureWidth::Ht20,
        octets: KEPT_OF_A_STREAM,
    };
    let listening = cx.operate(file, Operation::Laptop { request })?;
    listening.ready(JOINS)?;
    Ok(listening)
}

/// What it heard.
pub fn heard(listening: Operating) -> Result<Vec<u8>, Failure> {
    let given = listening.end(LEAVES)?;
    std::fs::read(&given.file)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the capture: {error}")))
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
