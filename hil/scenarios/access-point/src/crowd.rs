//! As many clients as the network has places for, on one radio, and one more.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_air::{self as air, Rates};
use oer_hil_host_echo::link::{DUT, LASTS, OCTETS, moved, moves, told};
use oer_hil_host_echo::traffic::ECHO;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, Operating, Operation, check};
use oer_hil_services_access_point::{CLIENTS, Security};
use oer_hil_services_link::{Host, Way};
use oer_lab_records::router::{HeGuard, HeldRate, RouterOperation};
use oer_lab_records::station::{
    ACCESS_POINT_OVER_THE_ROUTER, StationJoined, StationLeft, StationPower, StationSecurity,
    address_of_many,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::phy::{LegacyRate, PhyRate};
use serde_json::json;

use crate::network::{
    CLIENT, NEEDS_OF_BOTH, Network, heard, pings_of_the_laptop, the_laptop_listens,
};
use crate::others::{came, unread};
use crate::{awaits, awaits_within, clients, ends, halts, none_lost, refused, runs};

/// The cases, the clients of the third by `at_held_rates`.
const fn cases(at_held_rates: fn(&mut Cx<'_>) -> Result<(), Failure>) -> [Case; 3] {
    [
        Case {
            name: "fifteen",
            within: Duration::from_secs(600),
            run: by_wpa2,
        },
        Case {
            name: "fifteen-by-sae",
            within: Duration::from_secs(600),
            run: by_sae,
        },
        Case {
            name: "fifteen-at-held-rates",
            within: Duration::from_secs(600),
            run: at_held_rates,
        },
    ]
}

/// MEASURE: one client, two, four, eight and fifteen of the one radio, and the same back: what goes to them.
const GROWS: [Case; 1] = [Case {
    name: "grows",
    within: Duration::from_secs(900),
    run: grows,
}];

fn grows(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (number, size) in [1_u8, 2, 4, 8, 15, 8, 4, 2, 1].into_iter().enumerate() {
        let (network, _) = Network::named(cx, Security::Wpa2)?;
        network.serves(cx)?;
        let runs = cx.operate(
            &format!("crowd-{number}"),
            network.joined_by_many(size, None)?,
        )?;
        runs.ready(COME)?;
        awaits(cx, |now| now.iter().count() == usize::from(size))?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(stand)?;
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .map_err(stand)?;
        let begun = oer_hil_host_echo::link::own_chains(cx)?;
        let mut came = vec![0_u32; usize::from(size)];
        for time in 0..20_u32 {
            for to in 0..usize::from(size) {
                let _lost = socket.send_to(&time.to_be_bytes(), (over(to), ECHO));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let mut text = [0; 2_048];
        while let Ok((_, SocketAddr::V4(from))) = socket.recv_from(&mut text) {
            for (to, count) in came.iter_mut().enumerate() {
                if *from.ip() == over(to) {
                    *count = count.saturating_add(1);
                }
            }
        }
        let echoed = oer_hil_host_echo::link::own_chains(cx)?;
        let SocketAddr::V4(own) = socket.local_addr().map_err(stand)? else {
            return Err(stand("no IPv4"));
        };
        let first = Host {
            address: CLIENT.octets(),
            port: own.port(),
        };
        let listens = the_laptop_listens(cx, &format!("to-{number}-of-{size}.pcap"))?;
        let moved = moved(cx.device(DUT)?.call(
            moves(Way::ToAll { first, hosts: size }),
            LASTS.saturating_add(LASTS),
        )?)?;
        drop(heard(listens)?);
        let sent = oer_hil_host_echo::link::own_chains(cx)?;
        cx.measure(
            format!("grows-{number}-{size}"),
            json!({
                "echoes_of_20": came,
                "mbit_per_s": mbit(moved.octets.into(), moved.us.into()),
                "chains_echoes": oer_hil_host_echo::link::difference(&begun, &echoed),
                "chains_sent": oer_hil_host_echo::link::difference(&echoed, &sent),
            }),
        );
        runs.end(LEAVE)?;
        halts(cx)?;
    }
    ends(cx)
}

const CASES: [Case; 3] = cases(|cx| at_held_rates(cx, HeldRate::Ht { mcs: 7 }));
const CASES_OF_HE: [Case; 3] = cases(|cx| {
    let guard = HeGuard::Ns800;
    at_held_rates(cx, HeldRate::He { mcs: 7, guard })
});

/// The program of the scenario `name`, which puts `image`, by its `build`, through the cases of the crowd.
pub fn main(
    name: &'static str,
    image: &'static str,
    build: &'static [(&'static str, &'static [&'static str])],
) -> Main {
    runs(
        name,
        image,
        &[
            Group::built(build, &CASES).leasing(&NEEDS_OF_BOTH),
            Group::built(build, &GROWS).leasing(&NEEDS_OF_BOTH),
        ],
    )
}

/// The same of an `image` that has HE, by which the clients come.
pub fn of_he(
    name: &'static str,
    image: &'static str,
    build: &'static [(&'static str, &'static [&'static str])],
) -> Main {
    runs(
        name,
        image,
        &[Group::built(build, &CASES_OF_HE).leasing(&NEEDS_OF_BOTH)],
    )
}

/// How long all may take to join, and a client that leaves to be gone.
const COME: Duration = Duration::from_secs(150);
const GOES: Duration = Duration::from_secs(10);
/// How long they may take to leave.
const LEAVE: Duration = Duration::from_secs(60);
/// Of what the air carries a little more: what each of them sends.
const OFFERED: u64 = 75_000_000;

/// The refusal of a station for which there is no place.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.1.9, status 17.
const NO_PLACE: &str = "status_code=17";

fn by_wpa2(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    let crowd = Crowd::comes(cx, &network, None)?;
    let answered = crowd.answered(cx, "answered")?;
    the_next_is_refused(cx, &network, StationSecurity::Wpa2)?;
    let went = crowd.is_sent_to(cx)?;
    // How fast a client without an agreement for its aggregates sends is its own choice.
    let (_, came) = crowd.sends(cx)?;
    let changed = crowd.makes_room(cx, &network)?;
    let left = crowd.leaves(cx)?;
    halts(cx)?;
    ends(cx)?;
    answered.and(went).and(came).and(changed).and(left)
}

/// The same joining by SAE, whose exchanges the access point has places for apart.
fn by_sae(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    let crowd = Crowd::comes(cx, &network, None)?;
    let answered = crowd.answered(cx, "answered")?;
    the_next_is_refused(cx, &network, StationSecurity::Wpa3)?;
    let left = crowd.leaves(cx)?;
    halts(cx)?;
    ends(cx)?;
    answered.and(left)
}

/// All fifteen send at once, each aggregate at `rate`, MCS 7 of their format, and each lone frame at 11 Mb/s, the fastest that the router's radio holds
/// for one: a mask of its rates has to have a basic rate of the network, and sends a lone frame by that. How fast they come so is
/// the access point's.
fn at_held_rates(cx: &mut Cx<'_>, rate: HeldRate) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    let crowd = Crowd::comes(cx, &network, Some(rate))?;
    let answered = crowd.answered(cx, "answered")?;
    let (sent, came) = crowd.sends(cx)?;
    let left = crowd.leaves(cx)?;
    halts(cx)?;
    ends(cx)?;
    if !sent.at_held_rates {
        return Err(stand("the router did not hold its clients' rates"));
    }
    let fast = check(
        sent.mbit_per_s >= 35.0,
        format!("{:.1} Mbit/s came of all at once", sent.mbit_per_s),
    );
    answered.and(came).and(fast).and(left)
}

/// What came of all at once.
struct Sent {
    mbit_per_s: f64,
    /// Most of each one's data that the laptop heard went at MCS 7 of HT or of HE, or at 11 Mb/s.
    at_held_rates: bool,
}

/// What the cases find is told in whole, and what of it is a fault comes behind the clean end.
type Judged = Result<(), Failure>;

/// They are on the network, by the router's radio.
struct Crowd {
    runs: Operating,
    /// To each by an address of the router's, [`over`]: what goes there goes by that client.
    socket: UdpSocket,
}

/// Where this host reaches the access point by client `number`.
fn over(number: usize) -> Ipv4Addr {
    let behind = u32::try_from(number).unwrap_or(u32::MAX);
    Ipv4Addr::from_bits(
        ACCESS_POINT_OVER_THE_ROUTER
            .to_bits()
            .saturating_add(behind),
    )
}

fn stand(error: impl std::fmt::Display) -> Failure {
    Failure::NotJudged(Cause::Stand, error.to_string())
}

impl Crowd {
    fn comes(cx: &mut Cx<'_>, network: &Network, held: Option<HeldRate>) -> Result<Self, Failure> {
        network.serves(cx)?;
        let before = clients(cx)?;
        let begun = Instant::now();
        let size = u8::try_from(CLIENTS).unwrap_or(u8::MAX);
        let runs = cx.operate("crowd", network.joined_by_many(size, held)?)?;
        // The operation's own error says how many came.
        runs.ready(COME)?;
        let took = begun.elapsed();
        let there = awaits(cx, |now| now.iter().count() == CLIENTS)?;
        cx.measure(
            "came",
            json!({ "ms": took.as_millis(), "joined": came(&before, &there) }),
        );
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(stand)?;
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(stand)?;
        Ok(Self { runs, socket })
    }

    /// A datagram by each ten times, and who had its echoes.
    fn answered(&self, cx: &mut Cx<'_>, name: &str) -> Result<Judged, Failure> {
        const TIMES: u32 = 10;
        let mut answers = BTreeMap::<Ipv4Addr, u32>::new();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for time in 0..TIMES {
                    for number in 0..CLIENTS {
                        // One that this host refuses has no answer, and is told.
                        let _lost = self
                            .socket
                            .send_to(&time.to_be_bytes(), (over(number), ECHO));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            let mut text = [0; 64];
            while let Ok((_, SocketAddr::V4(from))) = self.socket.recv_from(&mut text) {
                let count = answers.entry(*from.ip()).or_default();
                *count = count.saturating_add(1);
            }
        });
        let of = (0..CLIENTS)
            .map(|number| answers.get(&over(number)).copied().unwrap_or(0))
            .collect::<Vec<_>>();
        cx.measure(name, json!(of));
        Ok(check(
            of.iter().all(|answers| *answers >= 9),
            format!("of {TIMES} datagrams by each came back: {of:?}"),
        ))
    }

    /// The device sends to all by turns for ten seconds, as fast as it can.
    fn is_sent_to(&self, cx: &mut Cx<'_>) -> Result<Judged, Failure> {
        let SocketAddr::V4(own) = self.socket.local_addr().map_err(stand)? else {
            return Err(stand("this host has no IPv4"));
        };
        // Each way back was opened by the echoes before.
        let posted = cx.device(DUT)?.post(moves(Way::ToAll {
            // The crowd has the first leases of a board that began with this run, one behind the other.
            first: Host {
                address: CLIENT.octets(),
                port: own.port(),
            },
            hosts: u8::try_from(CLIENTS).unwrap_or(u8::MAX),
        }))?;
        let mut octets = BTreeMap::<SocketAddrV4, u64>::new();
        let mut text = [0; 2_048];
        let mut span: Option<(Instant, Instant)> = None;
        while let Ok((length, SocketAddr::V4(from))) = self.socket.recv_from(&mut text) {
            let now = Instant::now();
            span = Some((span.map_or(now, |(first, _)| first), now));
            let count = octets.entry(from).or_default();
            *count = count.saturating_add(u64::try_from(length).unwrap_or(0));
        }
        let moved = moved(cx.device(DUT)?.wait(posted, LASTS.saturating_add(LASTS))?)?;
        let us = span.map_or(1, |(first, last)| {
            last.duration_since(first).as_micros().max(1)
        });
        // Bits over microseconds are millions of bits a second.
        let speed = |octets: u64| mbit(octets, us);
        let of = (0..CLIENTS)
            .map(|number| {
                let from = SocketAddrV4::new(over(number), ECHO);
                octets.get(&from).copied().unwrap_or(0)
            })
            .collect::<Vec<_>>();
        let all = speed(of.iter().sum());
        let (least, most) = (
            of.iter().min().copied().unwrap_or(0),
            of.iter().max().copied().unwrap_or(0),
        );
        cx.measure(
            "sent-to-all",
            json!({
                "mbit_per_s": all,
                "of_each": of.iter().map(|octets| speed(*octets)).collect::<Vec<_>>(),
                "device": told(&moved),
            }),
        );
        Ok(check(
            all >= 8.0 && least.saturating_mul(2) >= most,
            format!("{all:.1} Mbit/s to all, {least} octets to one and {most} to another"),
        ))
    }

    /// Each sends its part of more than the air carries, all at once, for ten seconds.
    fn sends(&self, cx: &mut Cx<'_>) -> Result<(Sent, Judged), Failure> {
        let before = clients(cx)?;
        // What each has of the air is the laptop's to hear.
        let listens = the_laptop_listens(cx, "sent-by-all.pcap")?;
        let posted = cx.device(DUT)?.post(moves(Way::FromTheHost))?;
        let begun = Instant::now();
        let text = vec![0; OCTETS.into()];
        let bits = u64::from(OCTETS).saturating_mul(8);
        let (mut sent, mut unsent) = (0_u64, 0_u64);
        while begun.elapsed() < LASTS.saturating_add(Duration::from_millis(500)) {
            let due = u64::try_from(begun.elapsed().as_micros())
                .unwrap_or(u64::MAX)
                .saturating_mul(OFFERED / 1_000_000)
                .checked_div(bits)
                .unwrap_or(0);
            while sent < due {
                let number = usize::try_from(sent)
                    .unwrap_or(0)
                    .checked_rem(CLIENTS)
                    .unwrap_or(0);
                if self.socket.send_to(&text, (over(number), ECHO)).is_err() {
                    unsent = unsent.saturating_add(1);
                }
                sent = sent.saturating_add(1);
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        let moved = moved(cx.device(DUT)?.wait(posted, LASTS)?)?;
        let now = clients(cx)?;
        let file = heard(listens)?;
        let of = (0..u8::try_from(CLIENTS).unwrap_or(u8::MAX))
            .map(|number| Rates::of(&file, air::Way::From(Eui48::new(address_of_many(number)))))
            .collect::<Result<Vec<_>, _>>()
            .map_err(unread)?;
        let frames = of.iter().map(Rates::data).collect::<Vec<_>>();
        let at_mcs_7 = of
            .iter()
            .map(|rates| {
                rates.most(|rate| match rate {
                    PhyRate::Ht(rate) => rate.mcs().index() == 7,
                    PhyRate::He(rate) => rate.mcs().index() == 7,
                    PhyRate::Legacy(_) => false,
                })
            })
            .collect::<Vec<_>>();
        let held = of.iter().zip(&at_mcs_7).all(|(rates, fast)| {
            *fast || rates.most(|rate| matches!(rate, PhyRate::Legacy(LegacyRate::Cck11M(_))))
        });
        let all = mbit(moved.octets.into(), moved.us.into());
        let lost = refused(cx)?;
        cx.measure(
            "sent-by-all",
            json!({
                "mbit_per_s": all,
                "offered_mbit_per_s": OFFERED / 1_000_000,
                "sent": sent,
                "unsent": unsent,
                "device": told(&moved),
                "refused": format!("{lost:?}"),
                "heard_of_each": frames,
                "of_each_at_mcs_7": at_mcs_7,
            }),
        );
        let stayed = (now.joined, now.left) == (before.joined, before.left);
        let judged = none_lost(&lost).and(check(
            stayed && frames.iter().all(|frames| *frames > 0),
            format!("{before:?}, then {now:?}; of each were heard {frames:?}"),
        ));
        let sent = Sent {
            mbit_per_s: all,
            at_held_rates: held,
        };
        Ok((sent, judged))
    }

    /// One goes, and the laptop has its place; the others stay.
    fn makes_room(&self, cx: &mut Cx<'_>, network: &Network) -> Result<Judged, Failure> {
        let before = clients(cx)?;
        let request = RouterOperation::LeaveOne { client: 3 };
        cx.operate("one-leaves", Operation::Router { request })?
            .finished(LEAVE)?;
        let gone = awaits_within(cx, GOES, |now| {
            now.iter().count() == CLIENTS.saturating_sub(1)
        })?;
        let begun = Instant::now();
        let laptop = network.joined_by_the_laptop(
            cx,
            "in-its-place",
            (StationSecurity::Wpa2, StationPower::Awake),
        )?;
        let took = begun.elapsed();
        let there = awaits(cx, |now| now.iter().count() == CLIENTS)?;
        let pinged = pings_of_the_laptop(cx, "pings-in-its-place")?;
        let now = clients(cx)?;
        let (_, left) = laptop.leaves()?;
        cx.measure(
            "one-for-another",
            json!({
                "ms": took.as_millis(),
                "pings": pinged,
                "went": gone.left.wrapping_sub(before.left),
                "came": came(&gone, &there),
                "joins_of_the_laptop": left.joins,
            }),
        );
        Ok(check(
            pinged.len() >= 9
                && gone.left.wrapping_sub(before.left) == 1
                && came(&gone, &now) == 1
                && now.left == gone.left,
            format!(
                "{} of 10 pings came back; {before:?}, then {gone:?}, then {now:?}",
                pinged.len()
            ),
        ))
    }

    /// Each joined once, but for who was sent away.
    fn leaves(self, cx: &mut Cx<'_>) -> Result<Judged, Failure> {
        let given = self.runs.end(LEAVE)?;
        let addresses = serde_json::from_slice::<Vec<StationJoined>>(
            &std::fs::read(&given.file).map_err(stand)?,
        )
        .map_err(stand)?
        .into_iter()
        .map(|joined| joined.address)
        .collect::<BTreeSet<_>>();
        let left = serde_json::from_value::<Vec<StationLeft>>(given.result).map_err(stand)?;
        let joins = left.iter().map(|left| left.joins).collect::<Vec<_>>();
        cx.measure(
            "the-crowd",
            json!({ "joins": joins, "addresses": addresses.len() }),
        );
        Ok(check(
            joins.iter().all(|joins| *joins == 1) && addresses.len() == CLIENTS,
            format!(
                "they joined so many times: {joins:?}, and had {} addresses",
                addresses.len()
            ),
        ))
    }
}

/// The laptop asks for a place where there is none: it is refused and told why, and nobody falls off for it.
fn the_next_is_refused(
    cx: &mut Cx<'_>,
    network: &Network,
    by: StationSecurity,
) -> Result<(), Failure> {
    let before = clients(cx)?;
    let tried = network.tried_by_the_laptop(cx, "one-too-many", by)?;
    let now = clients(cx)?;
    cx.measure(
        "one-too-many",
        json!({ "tried": tried, "came": came(&before, &now), "left": now.left.wrapping_sub(before.left) }),
    );
    check(
        tried.joins == 0
            && tried.refusals.iter().any(|why| why.contains(NO_PLACE))
            && now.iter().count() == CLIENTS
            && (now.joined, now.left) == (before.joined, before.left),
        format!("the one too many: {tried:?}; {before:?}, then {now:?}"),
    )
}

/// Bits over microseconds are millions of bits a second.
fn mbit(octets: u64, us: u128) -> f64 {
    let bits = u128::from(octets).saturating_mul(8);
    let hundredths = bits.saturating_mul(100).checked_div(us).unwrap_or(0);
    f64::from(u32::try_from(hundredths).unwrap_or(u32::MAX)) / 100.0
}
