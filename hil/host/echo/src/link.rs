//! How fast the link of a device's radio is: datagrams and streams between this host and the image's echo, whose
//! [service](oer_hil_services_link) counts them on the other side.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cause, Cx, Failure, check};
use oer_hil_services_link::{
    Chains, Counts, DatagramsMoved, Mac, MacLosses, MoveDatagrams, MoveStream, Moved, Others,
    OwnStops, OwnStopsTold, ReadChains, ReadMac, ReadOwnStops, Spent, StreamMoved, StreamWay, Way,
};
use serde_json::json;

use crate::hart;
use crate::traffic::ECHO;

/// The device that is measured, beside which a scenario may have others.
pub const DUT: &str = "dut";
/// An answer that waits for no frame of the air, or for a few.
const ANSWER: Duration = Duration::from_secs(10);

/// What goes on beside a measurement.
pub trait Beside {
    /// Do `work` while it goes on.
    fn while_it_goes<T: Send>(
        &mut self,
        cx: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure>;
}

/// Nothing.
impl Beside for () {
    fn while_it_goes<T: Send>(
        &mut self,
        _: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure> {
        Ok(work())
    }
}

/// The text of a datagram that fills an Ethernet's packet.
pub const OCTETS: u16 = 1_472;

pub const LASTS: Duration = Duration::from_secs(10);

/// How long the device's answer may take behind its ten seconds.
pub const BEHIND: Duration = Duration::from_secs(10);

/// The text of a segment that fills an Ethernet's packet.
const SEGMENT: u64 = 1_460;

/// A stream, and whether both ends had all of it.
pub struct Streamed {
    pub told: serde_json::Value,
    pub whole: Result<(), Failure>,
}

/// The device at `address` moves a stream `way`, and `host` does its part of it.
pub fn streams(
    cx: &mut Cx<'_>,
    address: Ipv4Addr,
    way: StreamWay,
    host: impl FnOnce(Ipv4Addr) -> Result<(u64, Duration), Failure>,
) -> Result<Streamed, Failure> {
    cx.device(DUT)?.profile_from_here();
    let posted = cx.device(DUT)?.post(MoveStream { way })?;
    // The question is there before who connects for it.
    std::thread::sleep(Duration::from_millis(500));
    let (octets, whole) = host(address)?;
    let answer = cx.device(DUT)?.wait(posted, BEHIND)?;
    let StreamMoved::Moved(moved) = answer else {
        return Err(Failure::Fail(format!("the stream did not go: {answer:?}")));
    };
    let segments = octets.div_ceil(SEGMENT);
    owners(cx, moved.spent, segments)?;
    Ok(Streamed {
        told: json!({
            "octets_of_the_host": octets,
            "octets_of_the_device": moved.octets,
            "us": moved.us,
            "mbit_per_s": mbit(moved.octets.into(), moved.us.into()),
            "mbit_per_s_by_the_host": mbit(octets, whole.as_micros()),
            "network_hart_busy_permille": moved.idle_us.map(|idle| busy(moved.us, idle)),
            "console_hart_busy_permille": moved.beside.map(|beside| busy(beside.us, beside.idle_us)),
            "refused": format!("{:?}", moved.refused),
            "hart_1_by_the_segment": of_hart_1(moved.of_hart_1, segments),
            "hart_by_the_segment": hart::by_the_frame(moved.spent, segments),
        }),
        whole: check(
            octets == u64::from(moved.octets),
            format!("{octets} octets here and {} there", moved.octets),
        ),
    })
}

/// A socket of this host's for datagrams of the device at `address`.
pub fn socket_to(address: Ipv4Addr) -> Result<UdpSocket, Failure> {
    socket_from(Ipv4Addr::UNSPECIFIED, address)
}

/// The same from `own`, one of this host's addresses, which chooses the way.
pub fn socket_from(own: Ipv4Addr, address: Ipv4Addr) -> Result<UdpSocket, Failure> {
    let socket = UdpSocket::bind((own, 0)).map_err(io("a socket"))?;
    socket.connect((address, ECHO)).map_err(io("a socket"))?;
    Ok(socket)
}

/// The two ends of two hosts' datagrams: the socket, and where the device reaches it.
pub type OfTwo<'a> = [(&'a UdpSocket, Ipv4Addr); 2];

/// The device sends to both for ten seconds, to each as fast as it takes it: what came to each, and the sum.
pub fn to_two(cx: &mut Cx<'_>, hosts: OfTwo<'_>) -> Result<(serde_json::Value, Moved), Failure> {
    let mut ends = Vec::new();
    for (socket, address) in hosts {
        ends.push(oer_hil_services_link::Host {
            address: address.octets(),
            port: opens(socket)?.port(),
        });
    }
    let hosts_of_it =
        <[_; 2]>::try_from(ends).map_err(|_| Failure::Defect("two hosts are two".to_owned()))?;
    let posted = cx
        .device(DUT)?
        .post(moves(Way::ToTwo { hosts: hosts_of_it }))?;
    let came = both(hosts.map(|(socket, _)| move || counted(socket)))?;
    let moved = moved(cx.device(DUT)?.wait(posted, LASTS.saturating_add(BEHIND))?)?;
    let sent = [moved.datagrams, moved.others.datagrams()];
    let speeds = came.map(|(_, octets, us)| mbit(octets, us));
    let told = json!({
        "mbit_per_s": speeds,
        "sum_mbit_per_s": speeds.iter().flatten().sum::<f64>(),
        "came": came.map(|(came, ..)| came),
        "sent": sent,
        "device": told(&moved),
    });
    Ok((told, moved))
}

/// Both hosts send `offered` bits a second each in texts of so many octets, and the device counts each.
pub fn from_two(
    cx: &mut Cx<'_>,
    hosts: OfTwo<'_>,
    offered: (u64, u16),
) -> Result<(serde_json::Value, Moved), Failure> {
    let [_, (_, second)] = hosts;
    let posted = cx.device(DUT)?.post(moves(Way::FromTwo {
        second: second.octets(),
    }))?;
    let whole = LASTS.saturating_add(Duration::from_millis(500));
    both(hosts.map(|(socket, _)| move || paced(socket, offered, whole)))?;
    let moved = moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    let Others::Second { datagrams, next } = moved.others else {
        return Err(Failure::Defect("two hosts are told apart".to_owned()));
    };
    let speeds = [moved.datagrams, datagrams].map(|count| {
        let octets = u64::from(count).saturating_mul(offered.1.into());
        mbit(octets, moved.us.into())
    });
    let told = json!({
        "offered_mbit_per_s_each": offered.0 / 1_000_000,
        "mbit_per_s": speeds,
        "sum_mbit_per_s": speeds.iter().flatten().sum::<f64>(),
        "missing": [
            moved.next.saturating_sub(moved.datagrams),
            next.saturating_sub(datagrams),
        ],
        "device": told(&moved),
        "refused": format!("{:?}", moved.refused),
    });
    Ok((told, moved))
}

/// Do both at once.
fn both<T: Send>(works: [impl FnOnce() -> T + Send; 2]) -> Result<[T; 2], Failure> {
    let panicked = |_| Failure::Defect("a host's thread panicked".to_owned());
    let [one, other] = works;
    std::thread::scope(|scope| {
        let other = scope.spawn(other);
        let one = one();
        Ok([one, other.join().map_err(panicked)?])
    })
}

/// Which way the datagrams go as the device sends.
#[derive(Clone, Copy)]
pub enum Goes {
    /// From it alone, as fast as it can.
    One,
    /// Both ways, the device's at so many thousands of bits a second.
    Both(Option<u32>),
}

/// The device sends for ten seconds, and this host counts; both ways, the device counts what comes meanwhile.
pub fn from_the_device(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    goes: Goes,
    beside: &mut impl Beside,
) -> Result<(serde_json::Value, Moved), Failure> {
    let own = opens(socket)?;
    from_the_device_to(cx, socket, own, goes, beside)
}

/// The same of a device that has this host behind another machine: at `address`, by the port that this host sends from.
pub fn from_the_device_at(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    address: Ipv4Addr,
    goes: Goes,
    beside: &mut impl Beside,
) -> Result<(serde_json::Value, Moved), Failure> {
    let own = SocketAddrV4::new(address, opens(socket)?.port());
    from_the_device_to(cx, socket, own, goes, beside)
}

fn from_the_device_to(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    own: SocketAddrV4,
    goes: Goes,
    beside: &mut impl Beside,
) -> Result<(serde_json::Value, Moved), Failure> {
    cx.device(DUT)?.profile_from_here();
    let posted = cx.device(DUT)?.post(way_to(own, goes))?;
    let (came, octets, us) = beside.while_it_goes(cx, || counted(socket))?;
    let moved = moved(cx.device(DUT)?.wait(posted, LASTS.saturating_add(BEHIND))?)?;
    owners(cx, moved.spent, frames(&moved))?;
    let told = json!({
        "device": told(&moved),
        "came": came,
        "missing": u64::from(moved.datagrams).saturating_sub(came),
        "us": us,
        "mbit_per_s": mbit(octets, us),
    });
    Ok((told, moved))
}

/// Open the way back of `socket` to who was asked first, by an echo: this host's end of it.
pub fn opens(socket: &UdpSocket) -> Result<SocketAddrV4, Failure> {
    let own = match socket.local_addr().map_err(io("a socket"))? {
        std::net::SocketAddr::V4(own) => own,
        std::net::SocketAddr::V6(own) => {
            return Err(Failure::NotJudged(
                Cause::Stand,
                format!("this host is at {own}"),
            ));
        }
    };
    // Its echo is the first that comes.
    socket.send(&[0; 1]).map_err(io("a datagram"))?;
    let mut text = [0; 2_048];
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(io("a socket"))?;
    socket.recv(&mut text).map_err(io("an echo"))?;
    Ok(own)
}

/// The datagrams that come to `socket` until nothing comes for the time of the socket: how many, their octets, and the
/// microseconds from the first to the last.
pub fn counted(socket: &UdpSocket) -> (u64, u64, u128) {
    let mut text = [0; 2_048];
    let (mut came, mut octets) = (0_u64, 0_u64);
    let mut span: Option<(Instant, Instant)> = None;
    while let Ok(length) = socket.recv(&mut text) {
        let now = Instant::now();
        came = came.saturating_add(1);
        octets = octets.saturating_add(u64::try_from(length).unwrap_or(0));
        span = Some((span.map_or(now, |(first, _)| first), now));
    }
    let us = span.map_or(0, |(first, last)| last.duration_since(first).as_micros());
    (came, octets, us)
}

/// How long [`echoed`] sends.
const ECHOED: Duration = Duration::from_secs(5);

/// This host offers `offered` bits a second to the device's echo, and counts what comes back: each octet goes over the device's
/// radio twice. What came back in a second, in Mbit, and how many of how many datagrams.
pub fn echoed(socket: &UdpSocket, offered: u64) -> Result<Echoed, Failure> {
    opens(socket)?;
    let sent = || u64::from(paced(socket, (offered, OCTETS), ECHOED).0);
    let counted = || {
        let (came, octets, us) = counted(socket);
        (came, mbit(octets, us))
    };
    std::thread::scope(|scope| {
        let came = scope.spawn(counted);
        let sent = sent();
        let (came, mbit_per_s) = came
            .join()
            .map_err(|_| Failure::Defect("a host's thread panicked".to_owned()))?;
        Ok(Echoed {
            sent,
            came,
            mbit_per_s: mbit_per_s.unwrap_or(0.0),
        })
    })
}

/// What a role of the device echoes to `own` of this host: what the air carries there and back, more than that, and a lone
/// datagram. The same three of every image, so that one of both roles stands beside those of one.
pub fn echoes(own: Ipv4Addr, address: Ipv4Addr) -> Result<serde_json::Value, Failure> {
    let socket = socket_from(own, address)?;
    Ok(json!({
        "of_20_mbit": echoed(&socket, 20_000_000)?.told(),
        "of_40_mbit": echoed(&socket, 40_000_000)?.told(),
        "quick_us": spread(&crate::traffic::quick_from(own, address)?),
    }))
}

/// What [`echoed`] saw.
#[derive(Clone, Copy, Debug)]
pub struct Echoed {
    pub sent: u64,
    pub came: u64,
    pub mbit_per_s: f64,
}

impl Echoed {
    pub fn told(&self) -> serde_json::Value {
        json!({ "sent": self.sent, "came": self.came, "mbit_per_s": self.mbit_per_s })
    }
}

/// Send `offered` bits a second in texts of `octets` for `whole`, numbered: how many went, and how many of them this host refused.
pub fn paced(socket: &UdpSocket, offered: (u64, u16), whole: Duration) -> (u32, u32) {
    paced_with(socket, offered, whole, |number, text| {
        if let Some(front) = text.first_chunk_mut::<4>() {
            *front = number.to_be_bytes();
        }
    })
}

/// The same, whose texts begin as `begins` writes them by their numbers.
pub fn paced_with(
    socket: &UdpSocket,
    (offered, octets): (u64, u16),
    whole: Duration,
    begins: impl Fn(u32, &mut [u8]),
) -> (u32, u32) {
    let begun = Instant::now();
    let bits = u64::from(octets).saturating_mul(8);
    let mut text = vec![0; octets.into()];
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
            begins(number, &mut text);
            // One that this host refuses is missing at the device, and no fault of the case.
            if socket.send(&text).is_err() {
                unsent = unsent.saturating_add(1);
            }
            number = number.saturating_add(1);
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    (number, unsent)
}

/// This host sends `offered` bits a second for a little longer than ten seconds, and the device counts.
pub fn to_the_device(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    offered: (u64, u16),
    beside: &mut impl Beside,
) -> Result<Taken, Failure> {
    let before = mac_counts(cx)?;
    cx.device(DUT)?.profile_from_here();
    let posted = cx.device(DUT)?.post(moves(Way::FromTheHost))?;
    let whole = LASTS.saturating_add(Duration::from_millis(500));
    let (_, unsent) = beside.while_it_goes(cx, || paced(socket, offered, whole))?;
    let moved = moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    let mac = mac_counts(cx)?.since(&before);
    owners(cx, moved.spent, frames(&moved))?;
    Ok(Taken {
        of: moved.next.into(),
        missing: moved.next.saturating_sub(moved.datagrams).into(),
        told: json!({
            "device": told(&moved),
            "offered_mbit_per_s": offered.0 / 1_000_000,
            "unsent": unsent,
            "missing": moved.next.saturating_sub(moved.datagrams),
            "mbit_per_s": mbit(moved.octets.into(), moved.us.into()),
            "refused": format!("{:?}", moved.refused),
            "mac_meanwhile": {
                "spoiled": mac.spoiled,
                "without_a_buffer": mac.without_a_buffer,
                "overflows": mac.overflows,
            },
        }),
        refused: moved.refused,
    })
}

/// What the device took of the host's datagrams.
pub struct Taken {
    pub told: serde_json::Value,
    /// The number behind the last that came, and of those before it the ones that did not.
    pub of: u64,
    pub missing: u64,
    /// What its radio refused meanwhile.
    pub refused: Option<Counts>,
}

pub fn way_to(own: SocketAddrV4, goes: Goes) -> MoveDatagrams {
    let (address, port) = (own.ip().octets(), own.port());
    match goes {
        Goes::One => moves(Way::ToTheHost { address, port }),
        Goes::Both(kbit_per_s) => MoveDatagrams {
            kbit_per_s,
            ..moves(Way::Both { address, port })
        },
    }
}

pub fn moves(way: Way) -> MoveDatagrams {
    MoveDatagrams {
        way,
        octets: OCTETS,
        ms: u32::try_from(LASTS.as_millis()).unwrap_or(u32::MAX),
        kbit_per_s: None,
    }
}

pub fn moved(answer: DatagramsMoved) -> Result<Moved, Failure> {
    match answer {
        DatagramsMoved::Moved(moved) => Ok(moved),
        other => Err(Failure::Fail(format!(
            "the device moved nothing: {other:?}"
        ))),
    }
}

/// Those that went and those that came.
fn frames(moved: &Moved) -> u64 {
    u64::from(moved.datagrams).saturating_add(moved.others.datagrams().into())
}

/// Tell whose the hart's work of `spent` was, in a run that asks for a profile.
fn owners(cx: &mut Cx<'_>, spent: Option<Spent>, frames: u64) -> Result<(), Failure> {
    let profiled = cx.device(DUT)?.profile_if_asked()?;
    if let Some((profiled, spent)) = profiled.zip(spent) {
        let owned = profiled.hart0.owned(oer_build_repository_owners::owner);
        cx.measure(
            "hart-by-the-owner",
            hart::by_the_owner(&owned, &spent, frames),
        );
        if let Some(table) = hart::Table::of(&owned, &spent, frames) {
            println!("{table}");
        }
    }
    Ok(())
}

pub fn told(moved: &Moved) -> serde_json::Value {
    json!({
        "datagrams": moved.datagrams,
        "octets": moved.octets,
        "us": moved.us,
        "network_hart_busy_permille": moved.idle_us.map(|idle| busy(moved.us, idle)),
        "console_hart_busy_permille": moved.beside.map(|beside| busy(beside.us, beside.idle_us)),
        "hart_1_by_the_datagram": of_hart_1(moved.of_hart_1, frames(moved)),
        "hart_by_the_datagram": hart::by_the_frame(
            moved.spent,
            frames(moved),
        ),
    })
}

/// Of a thousand parts of `us`, those in which a hart did not wait.
fn busy(us: u32, idle_us: u32) -> Option<u64> {
    let busy = u64::from(us.saturating_sub(idle_us)).saturating_mul(1_000);
    busy.checked_div(us.into())
}

/// Megabits of a payload a second, to a tenth.
pub fn mbit(octets: u64, us: u128) -> Option<f64> {
    let tenths = u128::from(octets).saturating_mul(80).checked_div(us)?;
    u32::try_from(tenths)
        .ok()
        .map(|tenths| f64::from(tenths) / 10.0)
}

/// Where the counters of the device's MAC stand.
fn mac_counts(cx: &mut Cx<'_>) -> Result<MacLosses, Failure> {
    match cx.device(DUT)?.call(ReadMac, ANSWER)? {
        Mac::Counted(counts) => Ok(counts),
        other => Err(Failure::Fail(format!(
            "the device's MAC counts nothing: {other:?}"
        ))),
    }
}

/// The stops that the device's radio asked for itself since it was made, with what it saw at the last.
pub fn own_stops(cx: &mut Cx<'_>) -> Result<OwnStops, Failure> {
    match cx.device(DUT)?.call(ReadOwnStops, ANSWER)? {
        OwnStopsTold::Told(own) => Ok(own),
        OwnStopsTold::Unserved => Err(Failure::Fail("the radio's level is gone".to_owned())),
    }
}

/// The chains that the device sent since its radio began.
pub fn own_chains(cx: &mut Cx<'_>) -> Result<Vec<(&'static str, u32)>, Failure> {
    let Chains::Counted(counts) = cx.device(DUT)?.call(ReadChains, ANSWER)? else {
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
        ("lost_indeterminate", counts.lost.indeterminate),
        ("lost_expired", counts.lost.expired),
        ("lost_retry_limit", counts.lost.retry_limit),
        ("lost_left_behind", counts.lost.left_behind),
        ("lost_held_too_long", counts.lost.held_too_long),
        ("not_taken", counts.not_taken),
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

pub fn difference(
    from: &[(&'static str, u32)],
    to: &[(&'static str, u32)],
) -> BTreeMap<&'static str, u32> {
    from.iter()
        .zip(to)
        .map(|((name, from), (_, to))| (*name, to.saturating_sub(*from)))
        .collect()
}

/// The megabits a second of what was `told` of a way, none where nothing came.
pub fn speed(told: &serde_json::Value) -> f64 {
    told.get("mbit_per_s")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0)
}

/// The round trips of `echoes`, in microseconds, by their places in their order.
pub fn spread(echoes: &[u64]) -> serde_json::Value {
    let mut sorted = echoes.to_vec();
    sorted.sort_unstable();
    let at = |percent: usize| sorted.get(sorted.len().saturating_mul(percent) / 100);
    json!({ "came": sorted.len(), "median_us": at(50), "p95_us": at(95), "most_us": sorted.last() })
}

pub fn io(what: &str) -> impl Fn(std::io::Error) -> Failure {
    move |error| Failure::NotJudged(Cause::Stand, format!("{what}: {error}"))
}

/// MEASURE (764/10): what hart 1 spent on a frame, and its lines of a thousand.
fn of_hart_1(spent: Option<oer_hil_services_link::OfHart1>, frames: u64) -> serde_json::Value {
    let each = |count: u32| u64::from(count).checked_div(frames);
    let thousand = |count: u32| u64::from(count).saturating_mul(1_000).checked_div(frames);
    spent.map_or(serde_json::Value::Null, |spent| {
        json!({
            "counted_cycles": each(spent.cycles),
            "instructions": each(spent.instructions),
            "code": { "lines_of_a_thousand_frames": thousand(spent.code_lines), "cycles_waited": each(spent.code_waited) },
            "data": { "lines_of_a_thousand_frames": thousand(spent.data_lines), "cycles_waited": each(spent.data_waited) },
            "overflowed": spent.overflowed,
        })
    })
}
