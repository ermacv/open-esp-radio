//! What a link of 40 MHz does for a network without HT that overlaps it (IEEE Std 802.11-2024, 11.15.5 and 11.15.12), as
//! the observer hears it: the laptop serves the link's network, and the router is the neighbour.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_hil_host_air::{Overlap, Wide, Widening};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Operation, check};
use oer_hil_services_station::{LinkStands, Linked, Security, Stands};
use oer_lab_records::laptop::{LaptopCoexistence, LaptopOperation, LaptopServed, SERVED_ADDRESS};
use oer_lab_records::router::{CaptureWidth, EchoCount, RouterChannelWidth};
use oer_lab_records::second_router::{SECOND_ADDRESS, SecondStation};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{Listens, Network, SECONDARY};
use crate::pings;
use crate::station::{joins, leases_in, names, stands};
use crate::{LINK, leaves, refused, traffic};

pub const CASES: [Case; 4] = [
    Case {
        name: "overlap-search",
        within: Duration::from_secs(480),
        run: overlap_search,
    },
    Case {
        name: "overlap-unasked",
        within: Duration::from_secs(480),
        run: overlap_unasked,
    },
    Case {
        name: "width-follows",
        within: Duration::from_secs(720),
        run: width_follows,
    },
    Case {
        name: "absences-lose-nothing",
        within: Duration::from_secs(400),
        run: absences_lose_nothing,
    },
];

/// Those with the second router, for an image that is near to it.
pub const FOREIGN: [Case; 2] = [
    Case {
        name: "foreign-width-follows",
        within: Duration::from_secs(720),
        run: foreign_width_follows,
    },
    Case {
        name: "foreign-width-two",
        within: Duration::from_secs(900),
        run: foreign_width_two,
    },
];

/// How often the network asks its stations to look, the least that the standard has (9.4.2.57).
const INTERVAL: u16 = 10;
/// The first search is over so soon behind the link, with its report: an interval, and one more where the neighbour was not
/// heard in it.
const REPORTED: Duration = Duration::from_secs(2 * INTERVAL as u64 + 2);
/// From a report to the last frame of 40 MHz: the network says its width by its next beacon, and one may be missed.
const NARROWED: Duration = Duration::from_secs(1);
/// From the beginning of one absence to the next one's at the least: 400 ms, less what the frame that says it may have waited
/// for the air the first time.
const PACE: Duration = Duration::from_millis(380);
/// The absences of the hundred seconds of pings at the least. The station has twelve other channels to look at in each
/// interval, and the listener misses one of its frames in seven.
const ABSENCES: usize = 60;
/// How long the laptop may take to end.
pub const ENDS: Duration = Duration::from_secs(60);

/// A network that asks for reports. The station leaves its channel to look at the others, at a pace of its own; it reports the
/// neighbour; the network narrows by that, and the link goes on at 20 MHz.
fn overlap_search(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let asks = LaptopCoexistence::HeededUnscanned {
        scan_seconds: INTERVAL,
    };
    let (heard, served) = beside_a_neighbour(cx, asks)?;
    check(
        served.began != RouterChannelWidth::Mhz20,
        format!("the network began so: {served:?}"),
    )?;
    let pace = heard.pace();
    check(
        pace.is_none_or(|pace| pace >= PACE),
        format!("two absences began {pace:?} apart"),
    )?;
    let named = |report: &&oer_hil_host_air::Report| report.channels.contains(&SECONDARY);
    let Some(report) = heard.reports.iter().find(named) else {
        // The network's own word shows whether one came to it.
        check(
            served.ended == RouterChannelWidth::Mhz20,
            format!("nobody was reported: {served:?}"),
        )?;
        return Err(Failure::NotJudged(
            Cause::Evidence,
            "the report was not heard, and the network narrowed".to_owned(),
        ));
    };
    check(
        report.at <= REPORTED,
        format!("the neighbour was reported after {:?}", report.at),
    )?;
    check(
        served.ended == RouterChannelWidth::Mhz20,
        format!("the network did not narrow: {served:?}"),
    )?;
    let until = report.at.saturating_add(NARROWED);
    let late = heard.wide.iter().filter(|at| **at > until).count();
    check(
        late == 0,
        format!("{late} frames of 40 MHz went behind the report"),
    )?;
    if heard.absences.len() < ABSENCES || heard.wide.is_empty() {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!(
                "{} absences and {} frames of 40 MHz were heard",
                heard.absences.len(),
                heard.wide.len()
            ),
        ));
    }
    Ok(())
}

/// A network beside the same neighbour that takes no report: the station stays, and so does the width.
fn overlap_unasked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (heard, served) = beside_a_neighbour(cx, LaptopCoexistence::Ignored)?;
    check(
        heard.absences.is_empty() && heard.reports.is_empty(),
        format!("a network that takes no report was left: {heard:?}"),
    )?;
    check(
        served.ended == served.began && served.began != RouterChannelWidth::Mhz20,
        format!("the network's width: {served:?}"),
    )?;
    // Nothing heard proves nothing by an ear that hears nothing.
    if heard.wide.len() < 50 {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("{} frames of 40 MHz were heard", heard.wide.len()),
        ));
    }
    Ok(())
}

/// The router is the neighbour for as long as the station is watched, and has its own channel again however that ends.
fn beside_a_neighbour(
    cx: &mut Cx<'_>,
    coexistence: LaptopCoexistence,
) -> Result<(Overlap, LaptopServed), Failure> {
    let neighbour = Network::neighbour(cx)?;
    let watched = watched(cx, coexistence);
    let ended = neighbour.neighbour_ends(cx);
    let watched = watched?;
    ended?;
    Ok(watched)
}

/// What the observer hears of the station in a network of `coexistence` while the laptop pings it a hundred times.
fn watched(
    cx: &mut Cx<'_>,
    coexistence: LaptopCoexistence,
) -> Result<(Overlap, LaptopServed), Failure> {
    let (network, serves) = Network::of_the_laptop_among_others(cx, "network", coexistence)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    let ear = Listens::by_the_observer(cx, "air.pcap", CaptureWidth::Ht40Below)?;
    let linked = joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let before = stands(cx)?;
    let came = pings::of_the_laptop(cx, "pings", address)?;
    let heard = ear.ends_with_overlap(Eui48::new(before.own))?;
    let now = stands(cx)?;
    leaves(cx)?;
    let served = serves.end(ENDS)?;
    let served: LaptopServed = serde_json::from_value(served.result)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the laptop's word: {error}")))?;
    let ms = |at: &Duration| at.as_millis();
    let reports = heard.reports.iter();
    cx.measure(
        "heard",
        json!({
            "linked": format!("{linked:?}"),
            "served": served,
            "came_of_100": came,
            "frames": heard.frames,
            "wide": heard.wide.len(),
            "last_wide_ms": heard.wide.last().map(ms),
            "absences": heard.absences.len(),
            "first_absence_ms": heard.absences.first().map(ms),
            "least_apart_ms": heard.pace().map(|pace| pace.as_millis()),
            "reports": reports.map(|one| (ms(&one.at), &one.channels)).collect::<Vec<_>>(),
        }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(came >= 95, format!("{came} of 100 pings came back"))?;
    Ok((heard, served))
}

/// From the station's link to its report, and the network at 20 MHz behind it.
const NARROWS: Duration = Duration::from_secs(25);
/// `hostapd` is 40 MHz wide again once five intervals passed without a report (IEEE Std 802.11-2024, 11.15.12), and the
/// neighbours of the house may have been heard once more meanwhile. A frame of the access point's goes each 3 ms, so some go
/// while the port moves, and all of them take 150 s.
const ECHOES: u32 = 50_000;
const EACH: Duration = Duration::from_millis(3);
/// From the word of 40 MHz to the station's first frame of that width: half an interval behind a beacon with frames of the
/// group, the port's way, and what the listener missed.
const FOLLOWED: Duration = Duration::from_secs(1);

/// A station joins a network that narrowed for a neighbour, and the neighbour goes. The network widens, and the link goes to
/// 40 MHz with it without a new association. What the access point sent at 40 MHz before the port was there is told.
fn width_follows(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let neighbour = Network::neighbour(cx)?;
    let coexistence = LaptopCoexistence::HeededUnscanned {
        scan_seconds: INTERVAL,
    };
    let served = Network::of_the_laptop_among_others(cx, "network", coexistence);
    let narrowed = served.and_then(|(network, serves)| {
        names(cx, &network, Security::Wpa2, network.passphrase())?;
        joins(cx, LINK)?;
        std::thread::sleep(NARROWS);
        leaves(cx)?;
        Ok(serves)
    });
    // On its own channel it has HT, and stands against nobody's width.
    let ended = neighbour.neighbour_ends(cx);
    let serves = narrowed?;
    ended?;

    let ear = Listens::whole_by_the_observer(cx, "air.pcap", CaptureWidth::Ht40Below)?;
    let watched = Watched::of(cx, ear, SERVED_ADDRESS)?;
    let served = serves.end(ENDS)?;
    watched.followed(cx, &served.result)
}

/// The same in a network of the second router's, whose radio and its firmware are others: how soon it sends at 40 MHz is its
/// own. It looks for others itself, so it comes up at 20 MHz beside the neighbour, and the station reports that one.
fn foreign_width_follows(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let neighbour = Network::neighbour_by_the_laptop(cx)?;
    let (network, serves) = Network::of_the_second_router_among_others(cx, "network", INTERVAL)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    joins(cx, LINK)?;
    std::thread::sleep(NARROWS);
    leaves(cx)?;
    neighbour.end(ENDS)?;
    let ear = Listens::whole_by_the_laptop(cx, "air.pcap")?;
    let watched = Watched::of(cx, ear, SECOND_ADDRESS)?;
    let served = serves.end(ENDS)?;
    watched.followed(cx, &served.result)
}

/// How often the network's width is asked for while it is waited to widen, and the longest that this may take.
const LOOKS: usize = 40;
/// A look: so many echoes, three seconds of them, and one more until the last is back.
const LOOK: u32 = 1_000;
/// The same while the rates of a width are heard.
const HEARD: u32 = 5_000;

/// Two stations in the second router's network as it widens under them, ours and the laptop's, and both once more as they join
/// it wide. The router listens. Nothing of the access point's is judged: what it sends each of them at is told, and what it
/// says of them itself. By that a fault of one station is told from one of the access point's.
fn foreign_width_two(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let neighbour = Network::neighbour_by_the_laptop(cx)?;
    let (network, serves) = Network::of_the_second_router_among_others(cx, "network", INTERVAL)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    joins(cx, LINK)?;
    std::thread::sleep(NARROWS);
    neighbour.end(ENDS)?;

    let own = stands(cx)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop-joins")?;
    let address = leases_in(cx, LINK, SECOND_ADDRESS)?;
    let ear = Listens::whole_by_the_router(cx, "narrow.pcap")?;
    let mut phase = Phase::of(cx, "narrow", (address, LOOK))?;
    let mut widens = false;
    for look in 0..LOOKS {
        let next = Phase::of(cx, &format!("look-{look}"), (address, LOOK))?;
        widens = next.width != RouterChannelWidth::Mhz20;
        if widens {
            break;
        }
        phase = next;
    }
    if !widens {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            "the network did not widen".to_owned(),
        ));
    }
    phase.tells(cx, "narrow", ear, own.own)?;
    let ear = Listens::whole_by_the_router(cx, "widened.pcap")?;
    let widened = Phase::of(cx, "widened", (address, HEARD))?;
    widened.tells(cx, "widened", ear, own.own)?;
    let now = stands(cx)?;

    leaves(cx)?;
    laptop.end(ENDS)?;
    joins(cx, LINK)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop-joins-again")?;
    let address = leases_in(cx, LINK, SECOND_ADDRESS)?;
    let ear = Listens::whole_by_the_router(cx, "joined-wide.pcap")?;
    let joined = Phase::of(cx, "joined-wide", (address, HEARD))?;
    joined.tells(cx, "joined-wide", ear, own.own)?;
    leaves(cx)?;
    laptop.end(ENDS)?;
    serves.end(ENDS)?;
    check(
        now.interrupted == own.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )
}

/// What went on in the network while echoes went to our station and pings to the laptop, and what the access point said of
/// both behind that.
struct Phase {
    width: RouterChannelWidth,
    stations: Vec<SecondStation>,
    lost: usize,
}

impl Phase {
    fn of(
        cx: &mut Cx<'_>,
        name: &str,
        (address, echoes): (Ipv4Addr, u32),
    ) -> Result<Self, Failure> {
        let pings = Operation::Laptop {
            request: LaptopOperation::Ping {
                address: SECOND_ADDRESS,
                count: EchoCount::Ten,
            },
        };
        let pings = cx.operate(&format!("{name}-pings"), pings)?;
        let lost = traffic::each(address, echoes, EACH)?.len();
        pings.finished(ENDS)?;
        let state = Network::second_state(cx, &format!("{name}-state"))?;
        Ok(Self {
            width: state.width,
            stations: state.stations,
            lost,
        })
    }

    /// Tell it, with the rates that `ear` heard. The laptop's station is the one that is not `own`.
    fn tells(self, cx: &mut Cx<'_>, name: &str, ear: Listens, own: [u8; 6]) -> Result<(), Failure> {
        let address = |station: &SecondStation| {
            let mut octets = [0; 6];
            for (octet, text) in octets.iter_mut().zip(station.mac.split(':')) {
                *octet = u8::from_str_radix(text, 16).unwrap_or(0);
            }
            octets
        };
        let who: Vec<_> = self.stations.iter().map(address).collect();
        let heard =
            ear.ends_with_rates_to(&who.iter().copied().map(Eui48::new).collect::<Vec<_>>())?;
        let mut told = serde_json::Map::new();
        for ((station, who), rates) in self.stations.into_iter().zip(who).zip(heard) {
            let name = if who == own { "ours" } else { "laptop" };
            let mut frames = rates.told();
            frames.retain(|(kind, ..)| kind.starts_with("Data"));
            told.insert(
                name.to_owned(),
                json!({ "it_says": station.says, "frames_to_it": frames }),
            );
        }
        cx.measure(
            name,
            json!({ "width": self.width, "echoes_lost": self.lost, "stations": told }),
        );
        Ok(())
    }
}

/// A link that was watched from its joining on, while a frame went each [`EACH`].
struct Watched {
    linked: Linked,
    before: Stands,
    now: Stands,
    heard: Widening,
    lost: usize,
}

impl Watched {
    /// The station joins the network that it was named, and leaves it; its address comes from `server`.
    fn of(cx: &mut Cx<'_>, ear: Listens, server: Ipv4Addr) -> Result<Self, Failure> {
        let linked = joins(cx, LINK)?;
        let address = leases_in(cx, LINK, server)?;
        let before = stands(cx)?;
        let lost = traffic::each(address, ECHOES, EACH)?.len();
        let heard = ear.ends_with_widening(Eui48::new(before.own))?;
        let now = stands(cx)?;
        leaves(cx)?;
        Ok(Self {
            linked,
            before,
            now,
            heard,
            lost,
        })
    }

    /// Tell what it was, and judge whether the link went to 40 MHz with its network.
    fn followed(self, cx: &mut Cx<'_>, served: &serde_json::Value) -> Result<(), Failure> {
        let Self {
            linked,
            before,
            now,
            heard,
            lost,
        } = self;
        let ms = |at: &Duration| at.as_millis();
        let says = heard.says.iter();
        cx.measure(
            "heard",
            json!({
                "linked": format!("{linked:?}"),
                "served": served,
                "says": says.map(|(at, wide)| (ms(at), format!("{wide:?}"))).collect::<Vec<_>>(),
                "sent_at_40": heard.to_station,
                "unheard_at_40": heard.unheard,
                "first_heard_ms": heard.heard.as_ref().map(ms),
                "first_of_ours_ms": heard.from_station.as_ref().map(ms),
                "echoes": ECHOES,
                "echoes_lost": lost,
            }),
        );
        check(
            now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
            format!("the link fell: {now:?}"),
        )?;
        let [(_, Wide::No), .., (widened, Wide::Yes)] = &heard.says[..] else {
            return Err(Failure::NotJudged(
                Cause::Evidence,
                format!("the network's width, by its beacons: {:?}", heard.says),
            ));
        };
        let Some(followed) = heard.from_station else {
            return Err(Failure::Fail(format!(
                "no frame of the station went at 40 MHz behind {widened:?}"
            )));
        };
        let took = followed.saturating_sub(*widened);
        check(
            took <= FOLLOWED,
            format!("the link followed {took:?} behind the word"),
        )
    }
}

/// The milliseconds from one echo to the next, and how many go: 40 s of each pace. The least absences that the listener has of each.
const PACES: [(u64, u32); 2] = [(3, 13_333), (10, 4_000)];
const LEFT: usize = 50;

/// The station looks for overlapping networks for as long as its link stands, some 400 ms from one absence to the next, and
/// echoes go to it meanwhile. What the access point sent before it heard that the station sleeps was acknowledged, so all of
/// it is to come to the network. Echoes each 3 ms have such a frame ahead of most absences; of those each 10 ms fewer do, and
/// one that is missing holds the next ones back for the 300 ms of the reorder.
fn absences_lose_nothing(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let coexistence = LaptopCoexistence::HeededUnscanned {
        scan_seconds: INTERVAL,
    };
    let (network, serves) = Network::of_the_laptop_among_others(cx, "network", coexistence)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    joins(cx, LINK)?;
    let own = Eui48::new(stands(cx)?.own);
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    for (ms, count) in PACES {
        let ear = Listens::whole_by_the_router(cx, &format!("each-{ms}-ms.pcap"))?;
        let before = refused(cx)?;
        let lost = traffic::each(address, count, Duration::from_millis(ms))?.len();
        let after = refused(cx)?;
        let heard = ear.ends_with_overlap(own)?;
        let refused = after.link_held.saturating_sub(before.link_held);
        cx.measure(
            format!("each-{ms}-ms"),
            json!({
                "echoes": count,
                "lost": lost,
                "refused_of_a_held_link": refused,
                "absences_heard": heard.absences.len(),
            }),
        );
        check(
            refused == 0,
            format!("{refused} frames of echoes each {ms} ms were refused as the station left"),
        )?;
        if heard.absences.len() < LEFT {
            return Err(Failure::NotJudged(
                Cause::Evidence,
                format!("{} absences were heard", heard.absences.len()),
            ));
        }
    }
    leaves(cx)?;
    serves.end(ENDS)?;
    Ok(())
}
