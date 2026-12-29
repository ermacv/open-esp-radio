//! How fast the link is, at 20 and at 40 MHz: datagrams of this host's by the router, each way for ten seconds, and
//! beside each figure how busy the channel was.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_station::{
    Chains, DatagramsMoved, MoveDatagrams, Moved, ReadChains, Security, Way,
};
use oer_lab_records::router::{RouterChannelWidth, RouterSecurity};
use oer_lab_records::station_link::{Bitrate, RateFormat, StationLink};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::Network;
use crate::station::{ANSWER, joins, leases, names, stands};
use crate::traffic::ECHO;
use crate::{LINK, leaves, refused};

/// The text of a datagram that fills an Ethernet's packet.
const OCTETS: u16 = 1_472;
const LASTS: Duration = Duration::from_secs(10);
/// How long the device's answer may take behind its ten seconds.
const BEHIND: Duration = Duration::from_secs(10);
/// How long the channel is looked at before anything goes.
const QUIET: Duration = Duration::from_secs(3);

/// The router's network, by its width.
#[derive(Clone, Copy)]
enum Wide {
    Mhz20,
    Mhz40,
}

impl Wide {
    const fn width(self) -> RouterChannelWidth {
        match self {
            Self::Mhz20 => RouterChannelWidth::Mhz20,
            Self::Mhz40 => RouterChannelWidth::Mhz40Below,
        }
    }

    const fn mhz(self) -> u32 {
        match self {
            Self::Mhz20 => 20,
            Self::Mhz40 => 40,
        }
    }

    /// What this host offers, in bits a second: a little more than the link carries at MCS 7.
    const fn offered(self) -> u64 {
        match self {
            Self::Mhz20 => 75_000_000,
            Self::Mhz40 => 135_000_000,
        }
    }
}

pub fn ht20_sends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    sends(cx, Wide::Mhz20)
}

pub fn ht20_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    receives(cx, Wide::Mhz20)
}

pub fn ht40_sends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    sends(cx, Wide::Mhz40)
}

pub fn ht40_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    receives(cx, Wide::Mhz40)
}

/// A station with an address in a network, and how the router's link to it stood behind a quiet time.
struct Joined {
    own: Eui48,
    socket: UdpSocket,
    quiet: StationLink,
    /// The network ends with the case.
    _network: Network,
}

impl Joined {
    fn to(cx: &mut Cx<'_>, wide: Wide) -> Result<Self, Failure> {
        let network = Network::wide(cx, RouterSecurity::Wpa3, wide.width())?;
        names(cx, &network, Security::Wpa3, network.passphrase())?;
        joins(cx, LINK)?;
        let address = leases(cx, LINK)?;
        let own = Eui48::new(stands(cx)?.own);
        let before = Network::link(cx, "quiet-begins", own)?;
        std::thread::sleep(QUIET);
        let quiet = Network::link(cx, "quiet-ends", own)?;
        cx.measure("channel-before", channel(&before, &quiet));
        // A measure: a hundred lone echoes.
        let mut lone = Vec::new();
        for at in 0..10 {
            lone.extend(crate::traffic::pings(cx, &format!("lone-{at}"), address)?);
        }
        cx.measure("lone-echoes", serde_json::json!(lone));
        check(
            quiet.width_mhz == Some(wide.mhz()),
            format!("the router's channel has {:?} MHz", quiet.width_mhz),
        )?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
        socket.connect((address, ECHO)).map_err(io("a socket"))?;
        Ok(Self {
            own,
            socket,
            quiet,
            _network: network,
        })
    }
}

fn sends(cx: &mut Cx<'_>, wide: Wide) -> Result<(), Failure> {
    let joined = Joined::to(cx, wide)?;
    let chains = own_chains(cx)?;
    let passes = own_passes(cx)?;
    let sent = from_the_station(cx, &joined.socket)?;
    let behind = Network::link(cx, "sent-ends", joined.own)?;
    let now = own_chains(cx)?;
    let rows: Vec<Vec<u32>> = passes
        .iter()
        .zip(&own_passes(cx)?)
        .map(|(from, to)| {
            from.iter()
                .zip(to)
                .map(|(from, to)| to.wrapping_sub(*from))
                .collect()
        })
        .collect();
    cx.measure("passes", json!(rows));
    cx.measure("sent", sent);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("its-chains", json!(difference(&chains, &now)));
    cx.measure("the-router-meanwhile", radio(&joined.quiet, &behind));
    cx.measure("rate-from-the-station", json!(behind.rx_bitrate));
    leaves(cx)?;
    let rate = behind.rx_bitrate.as_ref();
    fastest(rate, wide)?;
    // The guard interval of what it sends is the station's choice.
    check(
        rate.is_some_and(|rate| rate.short_gi),
        "the station sends the long guard interval",
    )
}

fn receives(cx: &mut Cx<'_>, wide: Wide) -> Result<(), Failure> {
    let joined = Joined::to(cx, wide)?;
    let passes = own_passes(cx)?;
    let taken = to_the_station(cx, &joined.socket, wide.offered())?;
    let rows: Vec<Vec<u32>> = passes
        .iter()
        .zip(&own_passes(cx)?)
        .map(|(from, to)| {
            from.iter()
                .zip(to)
                .map(|(from, to)| to.wrapping_sub(*from))
                .collect()
        })
        .collect();
    cx.measure("passes", json!(rows));
    let behind = Network::link(cx, "received-ends", joined.own)?;
    cx.measure("received", taken);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    cx.measure("rate-to-the-station", json!(behind.tx_bitrate));
    let lost = refused(cx)?;
    cx.measure("refused", json!(format!("{lost:?}")));
    leaves(cx)?;
    // The guard interval is the router's choice: it sends the long one to other stations too, whatever they receive.
    fastest(behind.tx_bitrate.as_ref(), wide)
}

/// The last frame went at MCS 7, as wide as the network.
fn fastest(rate: Option<&Bitrate>, wide: Wide) -> Result<(), Failure> {
    let is = rate.is_some_and(|rate| {
        (rate.format, rate.mcs, rate.width_mhz) == (RateFormat::Ht, Some(7), wide.mhz())
    });
    check(
        is,
        format!(
            "the last frame went at {}",
            rate.map_or("no rate", |rate| rate.text.as_str())
        ),
    )
}

/// The device sends for ten seconds, and this host counts.
fn from_the_station(cx: &mut Cx<'_>, socket: &UdpSocket) -> Result<serde_json::Value, Failure> {
    let own = match socket.local_addr().map_err(io("a socket"))? {
        std::net::SocketAddr::V4(own) => own,
        std::net::SocketAddr::V6(own) => {
            return Err(Failure::Incomplete(format!("this host is at {own}")));
        }
    };
    // The way back is open to who was asked first, and its echo is the first that comes.
    socket.send(&[0; 1]).map_err(io("a datagram"))?;
    let mut text = [0; 2_048];
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(io("a socket"))?;
    socket.recv(&mut text).map_err(io("an echo"))?;
    let posted = cx.device(DUT)?.post(moves(way_to(own)))?;
    let (mut came, mut octets) = (0_u64, 0_u64);
    let mut span: Option<(Instant, Instant)> = None;
    // It ends as nothing comes for the time of the socket.
    while let Ok(length) = socket.recv(&mut text) {
        let now = Instant::now();
        came = came.saturating_add(1);
        octets = octets.saturating_add(u64::try_from(length).unwrap_or(0));
        span = Some((span.map_or(now, |(first, _)| first), now));
    }
    let moved = moved(cx.device(DUT)?.wait(posted, LASTS.saturating_add(BEHIND))?)?;
    let us = span.map_or(0, |(first, last)| last.duration_since(first).as_micros());
    Ok(json!({
        "device": told(&moved),
        "came": came,
        "missing": u64::from(moved.datagrams).saturating_sub(came),
        "us": us,
        "mbit_per_s": mbit(octets, us),
    }))
}

/// This host sends `offered` bits a second for a little longer than ten seconds, and the device counts.
fn to_the_station(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    offered: u64,
) -> Result<serde_json::Value, Failure> {
    let posted = cx.device(DUT)?.post(moves(Way::FromTheHost))?;
    let begun = Instant::now();
    let whole = LASTS.saturating_add(Duration::from_millis(500));
    let bits = u64::from(OCTETS).saturating_mul(8);
    let mut text = [0; OCTETS as usize];
    let (mut number, mut unsent) = (0_u32, 0_u32);
    loop {
        let run = begun.elapsed();
        if run >= whole {
            break;
        }
        let due = u64::try_from(run.as_micros())
            .unwrap_or(u64::MAX)
            .saturating_mul(offered / 1_000_000)
            .checked_div(bits)
            .unwrap_or(0);
        while u64::from(number) < due {
            if let Some(front) = text.first_chunk_mut::<4>() {
                *front = number.to_be_bytes();
            }
            // One that this host refuses is missing at the device, and no fault of the case.
            if socket.send(&text).is_err() {
                unsent = unsent.saturating_add(1);
            }
            number = number.saturating_add(1);
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    let moved = moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    Ok(json!({
        "device": told(&moved),
        "offered_mbit_per_s": offered / 1_000_000,
        "unsent": unsent,
        "missing": moved.next.saturating_sub(moved.datagrams),
        "mbit_per_s": mbit(moved.octets.into(), moved.us.into()),
    }))
}

/// The one device of this scenario.
const DUT: &str = "dut";

fn way_to(own: SocketAddrV4) -> Way {
    Way::ToTheHost {
        address: own.ip().octets(),
        port: own.port(),
    }
}

fn moves(way: Way) -> MoveDatagrams {
    MoveDatagrams {
        way,
        octets: OCTETS,
        ms: u32::try_from(LASTS.as_millis()).unwrap_or(u32::MAX),
    }
}

fn moved(answer: DatagramsMoved) -> Result<Moved, Failure> {
    match answer {
        DatagramsMoved::Moved(moved) => Ok(moved),
        other => Err(Failure::Fail(format!(
            "the device moved nothing: {other:?}"
        ))),
    }
}

fn told(moved: &Moved) -> serde_json::Value {
    json!({
        "datagrams": moved.datagrams,
        "octets": moved.octets,
        "us": moved.us,
        "network_hart_busy_permille": moved.idle_us.map(|idle| busy(moved.us, idle)),
        "console_hart_busy_permille": moved.beside.map(|beside| busy(beside.us, beside.idle_us)),
    })
}

/// Of a thousand parts of `us`, those in which a hart did not wait.
fn busy(us: u32, idle_us: u32) -> Option<u64> {
    let busy = u64::from(us.saturating_sub(idle_us)).saturating_mul(1_000);
    busy.checked_div(us.into())
}

/// Megabits of a payload a second, to a tenth.
fn mbit(octets: u64, us: u128) -> Option<f64> {
    let tenths = u128::from(octets).saturating_mul(80).checked_div(us)?;
    u32::try_from(tenths)
        .ok()
        .map(|tenths| f64::from(tenths) / 10.0)
}

/// How busy the router's channel was between two of its answers: in milliseconds, and of a thousand of them.
fn channel(from: &StationLink, to: &StationLink) -> serde_json::Value {
    let between = |of: fn(&oer_lab_records::station_link::Survey) -> Option<u64>| {
        let (from, to) = (from.survey.as_ref()?, to.survey.as_ref()?);
        of(to)?.checked_sub(of(from)?)
    };
    let (active, busy) = (between(|s| s.active_ms), between(|s| s.busy_ms));
    let sent = between(|s| s.transmit_ms);
    let own = between(|s| s.bss_receive_ms);
    let permille = |part: Option<u64>| part?.saturating_mul(1_000).checked_div(active?);
    json!({
        "active_ms": active,
        "busy_permille": permille(busy),
        "transmitted_permille": permille(sent),
        "received_permille": permille(between(|s| s.receive_ms)),
        "received_of_its_own_permille": permille(own),
    })
}

/// The counters of the router's radio that moved.
fn radio(from: &StationLink, to: &StationLink) -> serde_json::Value {
    let moved: BTreeMap<&str, u64> = to
        .radio
        .iter()
        .map(|(name, count)| {
            let before = from.radio.get(name).copied().unwrap_or(0);
            (name.as_str(), count.saturating_sub(before))
        })
        .filter(|(_, count)| *count != 0)
        .collect();
    json!({
        "radio": moved,
        "retries": to.tx_retries.saturating_sub(from.tx_retries),
        "failed": to.tx_failed.saturating_sub(from.tx_failed),
    })
}

/// The chains that the device sent since its radio began.
fn own_chains(cx: &mut Cx<'_>) -> Result<Vec<(&'static str, u32)>, Failure> {
    let Chains::Counted(counts) = cx.call(ReadChains, ANSWER)? else {
        return Err(Failure::Fail("the image counts no chains".to_owned()));
    };
    let [a, b, c, d, e, f, g, h] = counts.lengths;
    Ok(vec![
        ("answered", counts.answered),
        ("unanswered", counts.unanswered),
        ("acknowledged", counts.acknowledged),
        ("retried", counts.retried),
        ("dropped", counts.dropped),
        ("alone", counts.alone),
        ("of_1_to_4", a),
        ("of_5_to_8", b),
        ("of_9_to_12", c),
        ("of_13_to_16", d),
        ("of_17_to_20", e),
        ("of_21_to_24", f),
        ("of_25_to_28", g),
        ("of_29_to_32", h),
    ])
}

fn own_passes(cx: &mut Cx<'_>) -> Result<[[u32; 32]; 4], Failure> {
    let mut rows = [[0; 32]; 4];
    for _ in 0..4 {
        let Chains::Counted(counts) = cx.call(ReadChains, ANSWER)? else {
            return Err(Failure::Fail("the image counts no chains".to_owned()));
        };
        if let Some(row) = rows.get_mut(usize::from(counts.row)) {
            *row = counts.passes;
        }
    }
    Ok(rows)
}

fn difference(
    from: &[(&'static str, u32)],
    to: &[(&'static str, u32)],
) -> BTreeMap<&'static str, u32> {
    from.iter()
        .zip(to)
        .map(|((name, from), (_, to))| (*name, to.saturating_sub(*from)))
        .collect()
}

fn io(what: &str) -> impl Fn(std::io::Error) -> Failure {
    move |error| Failure::Incomplete(format!("{what}: {error}"))
}
