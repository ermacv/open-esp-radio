//! One board that is a station of the stand's router and an access point of the laptop at once. See the README.
#![forbid(unsafe_code)]

use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{
    Echoed, OCTETS, echoed, echoes, opens, paced, socket_from, socket_to,
};
use oer_hil_host_echo::traffic;
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_scenarios_access_point::network::{
    ACCESS_POINT, Joined, Network as Ours, pings_of_the_laptop, the_laptop_s,
};
use oer_hil_scenarios_access_point::{self as ours, awaits_within, group_key};
use oer_hil_scenarios_station::leaves;
use oer_hil_scenarios_station::network::{CHANNEL, MOVING_NEEDS, Network as Routers, SECONDARY};
use oer_hil_scenarios_station::station::{DUT, joins, leases, names, stands};
use oer_hil_services_access_point::{NetworkStands, Security};
use oer_hil_services_station::{Connect, Connected, LinkStands, Security as By};
use oer_lab_records::router::RouterSecurity;
use oer_lab_records::station::{StationPower, StationSecurity};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

/// How long a join may take, its three attempts among it, and how long a station seeks before it is given up.
const LINK: Duration = Duration::from_secs(20);
const GIVES_UP: Duration = Duration::from_secs(60);
/// How often something is looked for that is to come by itself.
const LOOK: Duration = Duration::from_millis(100);
/// What one role alone is offered, which the air carries there and back, and each of the two at once: together the same. With more
/// than the air carries the hosts would take it from the device's answers, two of them twice as much.
const OF_ONE: u64 = 20_000_000;
const OF_EACH: u64 = OF_ONE / 2;
/// What a client has beside a search.
const A_STREAM: u64 = 4_000_000;
/// The router's network is one of WPA3, so each join of ours has the curve's work.
const ROUTERS: RouterSecurity = RouterSecurity::Wpa3;

/// Of an image whose network's group has its keys for ten seconds.
const OF_SHORT_KEYS: [Case; 1] = [Case {
    name: "the-group-s-next-key",
    within: Duration::from_secs(420),
    run: the_group_s_next_key,
}];

const CASES: [Case; 7] = [
    Case {
        name: "both-up",
        within: Duration::from_secs(420),
        run: both_up,
    },
    Case {
        name: "one-alone",
        within: Duration::from_secs(480),
        run: one_alone,
    },
    Case {
        name: "each-carries",
        within: Duration::from_secs(480),
        run: each_carries,
    },
    Case {
        name: "one-stops-under-load",
        within: Duration::from_secs(480),
        run: one_stops_under_load,
    },
    Case {
        name: "the-router-leaves",
        within: Duration::from_secs(420),
        run: the_router_leaves,
    },
    Case {
        name: "a-search-beside",
        within: Duration::from_secs(420),
        run: a_search_beside,
    },
    Case {
        name: "the-router-moves",
        within: Duration::from_secs(480),
        run: the_router_moves,
    },
];

fn main() -> Main {
    let scenario = Scenario::new(
        "station-and-access-point",
        "hil-station-and-access-point",
        &[
            oer_hil_services_link::Request::KEYS,
            oer_hil_services_station::Request::KEYS,
            oer_hil_services_access_point::Request::KEYS,
        ],
    )
    .using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[
            Group::built(&[("dut", &[])], &CASES).leasing(&MOVING_NEEDS),
            Group::built(&[("dut", &["short-group-keys"])], &OF_SHORT_KEYS).leasing(&MOVING_NEEDS),
        ],
    )
}

/// The two networks of a case: the router's, which the station is told, and ours.
struct Both {
    routers: Routers,
    ours: Ours,
}

impl Both {
    fn named(cx: &mut Cx<'_>) -> Result<Self, Failure> {
        let routers = Routers::served(cx, ROUTERS)?;
        // Ours ends first, if a case that failed left it up.
        let (ours, _) = Ours::named(cx, Security::Wpa2AndWpa3)?;
        leaves(cx)?;
        names(cx, &routers, By::Wpa3, routers.passphrase())?;
        Ok(Self { routers, ours })
    }

    /// The station joins: its address.
    fn joined(&self, cx: &mut Cx<'_>) -> Result<Ipv4Addr, Failure> {
        joins(cx, LINK)?;
        leases(cx, LINK)
    }

    /// Ours serves, and the laptop is on it.
    fn served(&self, cx: &mut Cx<'_>, name: &str, power: StationPower) -> Result<Joined, Failure> {
        self.ours.serves(cx)?;
        self.client(cx, name, power)
    }

    fn client(&self, cx: &mut Cx<'_>, name: &str, power: StationPower) -> Result<Joined, Failure> {
        let laptop = self
            .ours
            .joined_by_the_laptop(cx, name, (StationSecurity::Wpa3, power))?;
        awaits_within(cx, LINK, |now| now.iter().count() == 1)?;
        Ok(laptop)
    }
}

/// Datagrams to the station by its router and pings of the laptop to our access point come back.
fn both_answer(cx: &mut Cx<'_>, name: &str, station: Ipv4Addr) -> Result<(), Failure> {
    its_station_answers(cx, name, station)?;
    our_network_answers(cx, name)
}

fn its_station_answers(cx: &mut Cx<'_>, name: &str, station: Ipv4Addr) -> Result<(), Failure> {
    let came = traffic::datagrams(station)?;
    cx.measure(format!("{name}-station"), json!(came));
    check(
        came >= 9,
        format!("{name}: {came} of 10 came back of the station"),
    )
}

fn our_network_answers(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let pings = pings_of_the_laptop(cx, &format!("{name}-pings"))?;
    cx.measure(format!("{name}-network"), json!(pings));
    check(
        pings.len() >= 9,
        format!("{name}: {} of 10 came back of our network", pings.len()),
    )
}

/// Ours runs on `channel`, where the station's link is.
fn serves_on(cx: &mut Cx<'_>, channel: u8) -> Result<(), Failure> {
    let (now, link) = (ours::stands(cx)?.network, stands(cx)?.link);
    check(
        now == NetworkStands::Serves { channel }
            && matches!(link, LinkStands::Linked(on) if on.channel == channel),
        format!("on {channel} are to be both: our network {now:?}, the link {link:?}"),
    )
}

/// Where the link stands once `is_it` says so of it, within `limit`.
fn until(
    cx: &mut Cx<'_>,
    limit: Duration,
    is_it: impl Fn(&LinkStands) -> bool,
) -> Result<LinkStands, Failure> {
    let begun = Instant::now();
    loop {
        let link = stands(cx)?.link;
        if is_it(&link) {
            return Ok(link);
        }
        check(
            begun.elapsed() < limit,
            format!("the link stands so yet: {link:?}"),
        )?;
        std::thread::sleep(LOOK);
    }
}

/// Everything ends, and each says so.
fn all_ends(cx: &mut Cx<'_>, laptop: Joined) -> Result<(), Failure> {
    let (_, left) = laptop.leaves()?;
    cx.measure("the-laptop", json!(left));
    ours::halts(cx)?;
    leaves(cx)?;
    ours::ends(cx)?;
    check(
        left.joins == 1,
        format!("the laptop joined {} times", left.joins),
    )
}

/// In either order both stand on the router's channel, and both answer.
fn both_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    let station = both.joined(cx)?;
    let laptop = both.served(cx, "behind-the-station", StationPower::Awake)?;
    serves_on(cx, CHANNEL)?;
    both_answer(cx, "the-station-first", station)?;
    all_ends(cx, laptop)?;

    let laptop = both.served(cx, "before-the-station", StationPower::Awake)?;
    our_network_answers(cx, "alone")?;
    let station = both.joined(cx)?;
    serves_on(cx, CHANNEL)?;
    both_answer(cx, "the-network-first", station)?;
    let now = ours::clients(cx)?;
    check(
        now.iter().count() == 1,
        format!("the client fell off as the station joined: {now:?}"),
    )?;
    all_ends(cx, laptop)
}

/// The keys of our network's group change each ten seconds beside the station's link: the laptop hears what goes to everybody and
/// stays, the station's router is answered all the while, and the laptop has the key behind the fifth change, which has the
/// second of the two identifiers. Who leaves then has been told of it.
fn the_group_s_next_key(cx: &mut Cx<'_>) -> Result<(), Failure> {
    /// Half a key's time behind the fifth change.
    const LEAVES_AT: Duration = Duration::from_secs(55);
    /// The laptop's join lies before, and a while behind.
    const WHOLE: Duration = Duration::from_secs(30);
    /// The second Key ID of an IGTK (IEEE Std 802.11-2024, 12.7.2).
    const SECOND: u8 = 5;
    let both = Both::named(cx)?;
    let station = both.joined(cx)?;
    both.ours.serves(cx)?;
    let begun = Instant::now();
    let laptop =
        both.ours
            .joined_by_the_laptop_that_tells_its_keys(cx, "laptop", StationSecurity::Wpa3)?;
    awaits_within(cx, LINK, |now| now.iter().count() == 1)?;
    let (hears, port) = group_key::hears()?;
    let (of_the_station, sent) = group_key::to_everybody(cx, port, WHOLE, |_| {
        traffic::each_from(
            Ipv4Addr::UNSPECIFIED,
            station,
            50,
            Duration::from_millis(500),
        )
    })?;
    let came = ours::others::numbered(&hears);
    let told = group_key::few_missing(&came);
    std::thread::sleep(LEAVES_AT.saturating_sub(begun.elapsed()));
    let left_at = begun.elapsed();
    let (_, left) = laptop.leaves()?;
    cx.measure(
        "the-group-s-next-key",
        json!({
            "sent": sent,
            "came": came.len(),
            "missing_of_50_of_the_station": of_the_station.len(),
            "left_at_ms": left_at.as_millis(),
            "left": left,
        }),
    );
    ours::halts(cx)?;
    leaves(cx)?;
    ours::ends(cx)?;
    told?;
    check(
        of_the_station.len() <= 1,
        format!("{} of 50 of the station are missing", of_the_station.len()),
    )?;
    check(
        left.joins == 1 && left.igtk == Some(SECOND),
        format!("the laptop behind the fifth change: {left:?}"),
    )
}

/// In one boot each role runs alone, ends and gives way to the other, twice, and then each ends beside the other, which
/// stays. The second time is as the first.
fn one_alone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    for time in 0..2 {
        let station = both.joined(cx)?;
        its_station_answers(cx, &format!("alone-{time}"), station)?;
        leaves(cx)?;
        let laptop = both.served(cx, &format!("on-{time}"), StationPower::Awake)?;
        our_network_answers(cx, &format!("alone-{time}"))?;
        laptop.leaves()?;
        ours::halts(cx)?;
    }
    let station = both.joined(cx)?;
    let laptop = both.served(cx, "on-both", StationPower::Awake)?;
    ours::halts(cx)?;
    its_station_answers(cx, "behind-a-halt", station)?;
    both.ours.serves(cx)?;
    awaits_within(cx, GIVES_UP, |now| now.iter().count() == 1)?;
    leaves(cx)?;
    our_network_answers(cx, "behind-a-disconnect")?;
    laptop.leaves()?;
    ours::halts(cx)?;
    ours::ends(cx)
}

/// What the station echoes alone, what our network does, and both at once; and again with a client that sleeps.
fn each_carries(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    let station = both.joined(cx)?;
    let by_the_station = socket_to(station)?;
    let without = echoes(Ipv4Addr::UNSPECIFIED, station)?;
    cx.measure("the-station-and-no-network", without);
    for (name, power) in [
        ("awake", StationPower::Awake),
        ("asleep", StationPower::Saves),
    ] {
        let laptop = both.served(cx, name, power)?;
        let by_ours = socket_from(the_laptop_s()?, ACCESS_POINT)?;
        let alone = [echoed(&by_the_station, OF_ONE)?, echoed(&by_ours, OF_ONE)?];
        if power == StationPower::Awake {
            let told = [
                echoes(Ipv4Addr::UNSPECIFIED, station)?,
                echoes(the_laptop_s()?, ACCESS_POINT)?,
            ];
            cx.measure("each-beside-the-other-at-rest", json!(told));
        }
        let at_once = two(&by_the_station, &by_ours)?;
        let sum = at_once[0].mbit_per_s + at_once[1].mbit_per_s;
        let quick = traffic::quick_from(the_laptop_s()?, ACCESS_POINT)?;
        let missing = traffic::each_from(
            the_laptop_s()?,
            ACCESS_POINT,
            40,
            Duration::from_millis(500),
        )?;
        let refused = ours::refused(cx)?;
        cx.measure(
            name,
            json!({
                "the_station": alone[0].told(),
                "our_network": alone[1].told(),
                "both": [at_once[0].told(), at_once[1].told()],
                "sum_mbit_per_s": sum,
                "quick_us": oer_hil_host_echo::link::spread(&quick),
                "missing_of_40_one_each_half_second": missing.len(),
                "refused": format!("{refused:?}"),
            }),
        );
        let (_, left) = laptop.leaves()?;
        cx.measure(format!("{name}-left"), json!(left));
        ours::halts(cx)?;
        check(
            left.joins == 1,
            format!("the laptop joined {} times", left.joins),
        )?;
        check(
            missing.len() <= 1,
            format!("{} of 40 datagrams are missing", missing.len()),
        )?;
        let less = alone[0].mbit_per_s.min(alone[1].mbit_per_s);
        check(
            sum >= 0.9 * less,
            format!("both carry {sum:.1} Mbit/s, and the slower one alone {less:.1}"),
        )?;
        its_station_answers(cx, name, station)?;
    }
    leaves(cx)?;
    ours::ends(cx)
}

/// Both echoes at once.
fn two(one: &UdpSocket, other: &UdpSocket) -> Result<[Echoed; 2], Failure> {
    std::thread::scope(|scope| {
        let other = scope.spawn(|| echoed(other, OF_EACH));
        let one = echoed(one, OF_EACH)?;
        let other = other
            .join()
            .map_err(|_| Failure::Defect("a host's thread panicked".to_owned()))??;
        Ok([one, other])
    })
}

/// How long both have their load before one of them is stopped, and for how long the other has its own in all.
const UNDER_LOAD: Duration = Duration::from_secs(3);
const RUNS_ON: Duration = Duration::from_secs(30);

/// Which role stops.
#[derive(Clone, Copy, Debug)]
enum Stops {
    Station,
    OurNetwork,
}

/// Each role is stopped while both echo, and started again, while the other echoes on. Behind it both carry what they
/// did before.
fn one_stops_under_load(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    let mut station = both.joined(cx)?;
    let laptop = both.served(cx, "on", StationPower::Awake)?;
    for stops in [Stops::OurNetwork, Stops::Station] {
        let by_the_station = socket_to(station)?;
        let by_ours = socket_from(the_laptop_s()?, ACCESS_POINT)?;
        let before = two(&by_the_station, &by_ours)?;
        let (one, other) = match stops {
            Stops::Station => (&by_the_station, &by_ours),
            Stops::OurNetwork => (&by_ours, &by_the_station),
        };
        opens(one)?;
        opens(other)?;
        let (on, back) = std::thread::scope(|scope| {
            let on = scope.spawn(|| on_and_on(other, RUNS_ON));
            let under = scope.spawn(|| on_and_on(one, UNDER_LOAD.saturating_mul(2)));
            std::thread::sleep(UNDER_LOAD);
            let begun = Instant::now();
            let back = stopped_and_started(cx, &both, stops);
            let took = begun.elapsed();
            let (on, under) = (ended(on)?, ended(under)?);
            back.map(|(stopped, address)| (on, (under, stopped, took, address)))
        })?;
        let (under, stopped, took, address) = back;
        station = address.unwrap_or(station);
        both_answer(cx, &format!("behind-{stops:?}"), station)?;
        let by_the_station = socket_to(station)?;
        let behind = two(&by_the_station, &by_ours)?;
        cx.measure(
            format!("{stops:?}-stops"),
            json!({
                "before": before.map(|echoed| echoed.told()),
                "stopped_ms": stopped.as_millis(),
                "back_ms": took.as_millis(),
                "of_its_own_load": under.told(),
                "of_the_others_load": on.told(),
                "behind": behind.map(|echoed| echoed.told()),
            }),
        );
        check(
            under.came != 0 && under.came < under.sent,
            format!("{stops:?} was to be stopped under its load: {under:?}"),
        )?;
        check(
            on.came >= on.sent.saturating_mul(9) / 10,
            format!("beside the stop of {stops:?} the other lost more than a tenth: {on:?}"),
        )?;
        for echoed in before.iter().chain(&behind) {
            check(
                echoed.came >= echoed.sent.saturating_mul(9) / 10,
                format!("{stops:?}: of 10 Mbit/s there and back came {echoed:?}"),
            )?;
        }
    }
    let (_, left) = laptop.leaves()?;
    cx.measure("the-laptop", json!(left));
    ours::halts(cx)?;
    leaves(cx)?;
    ours::ends(cx)?;
    check(
        left.joins == 2,
        format!(
            "the laptop joined {} times, once for each start of ours",
            left.joins
        ),
    )
}

/// The role is stopped and started at once: how long its stop took, and the address that the station has then.
fn stopped_and_started(
    cx: &mut Cx<'_>,
    both: &Both,
    stops: Stops,
) -> Result<(Duration, Option<Ipv4Addr>), Failure> {
    let begun = Instant::now();
    match stops {
        Stops::Station => {
            leaves(cx)?;
            let stopped = begun.elapsed();
            both.joined(cx).map(|address| (stopped, Some(address)))
        }
        Stops::OurNetwork => {
            ours::halts(cx)?;
            let stopped = begun.elapsed();
            both.ours.serves(cx)?;
            awaits_within(cx, GIVES_UP, |now| now.iter().count() == 1)?;
            Ok((stopped, None))
        }
    }
}

/// What came back of a load, however long nothing did.
#[derive(Clone, Copy, Debug)]
struct Load {
    sent: u32,
    came: u32,
    /// The longest time between two that came.
    silence: Duration,
}

impl Load {
    fn told(&self) -> serde_json::Value {
        json!({ "sent": self.sent, "came": self.came, "longest_silence_ms": self.silence.as_millis() })
    }
}

/// [`OF_EACH`] goes to the echo by `socket` for `whole`.
fn on_and_on(socket: &UdpSocket, whole: Duration) -> Load {
    std::thread::scope(|scope| {
        let sends = scope.spawn(|| paced(socket, (OF_EACH, OCTETS), whole).0);
        let mut text = [0; 2_048];
        let (mut came, mut silence) = (0_u32, Duration::ZERO);
        let mut last = Instant::now();
        loop {
            // It waits for no longer than the socket does.
            if socket.recv(&mut text).is_ok() {
                came = came.saturating_add(1);
                silence = silence.max(last.elapsed());
                last = Instant::now();
                continue;
            }
            if sends.is_finished() {
                break;
            }
        }
        Load {
            sent: sends.join().unwrap_or(0),
            came,
            silence,
        }
    })
}

fn ended<T>(thread: std::thread::ScopedJoinHandle<'_, T>) -> Result<T, Failure> {
    thread
        .join()
        .map_err(|_| Failure::Defect("a host's thread panicked".to_owned()))
}

/// The router goes while the laptop is on ours: the station is given up, and ours stands with its client. The router comes
/// back, and is joined.
fn the_router_leaves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    both.joined(cx)?;
    let laptop = both.served(cx, "on", StationPower::Awake)?;
    both.routers.goes(cx)?;
    let begun = Instant::now();
    let missing = traffic::each_from(the_laptop_s()?, ACCESS_POINT, 100, LOOK)?;
    let link = until(cx, GIVES_UP, |link| matches!(link, LinkStands::GivenUp(_)))?;
    cx.measure(
        "without-the-router",
        json!({ "given_up": format!("{link:?}"), "ms": begun.elapsed().as_millis(), "missing_of_100": missing.len() }),
    );
    our_network_answers(cx, "without-the-router")?;
    both.routers.joined_by(cx, "router-on-again", ROUTERS)?;
    let station = both.joined(cx)?;
    both_answer(cx, "again", station)?;
    all_ends(cx, laptop)?;
    check(
        missing.len() <= 10,
        format!("{} of 100 are missing of our network", missing.len()),
    )
}

/// The station seeks a network that is nowhere while the laptop has a stream with ours: what that costs the stream, told.
fn a_search_beside(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    let laptop = both.served(cx, "on", StationPower::Awake)?;
    let nowhere = Routers::unserved()?;
    names(cx, &nowhere, By::Wpa3, nowhere.passphrase())?;
    let by_ours = socket_from(the_laptop_s()?, ACCESS_POINT)?;
    let quiet = (
        echoed(&by_ours, A_STREAM)?,
        traffic::quick_from(the_laptop_s()?, ACCESS_POINT)?,
    );
    let posted = cx.device(DUT)?.post(Connect)?;
    let beside = (
        echoed(&by_ours, A_STREAM)?,
        traffic::quick_from(the_laptop_s()?, ACCESS_POINT)?,
    );
    let came = cx.device(DUT)?.wait(posted, GIVES_UP)?;
    let now = ours::clients(cx)?;
    let told = |(stream, quick): &(Echoed, Vec<u64>)| {
        json!({
            "stream": stream.told(),
            "quick": { "came": quick.len(), "us": oer_hil_host_echo::link::spread(quick) },
        })
    };
    cx.measure(
        "a-search",
        json!({ "quiet": told(&quiet), "beside": told(&beside), "came_to": format!("{came:?}") }),
    );
    check(
        matches!(came, Connected::GivenUp(_)),
        format!("a network that is nowhere came to {came:?}"),
    )?;
    check(
        now.iter().count() == 1,
        format!("the client fell off under the search: {now:?}"),
    )?;
    our_network_answers(cx, "behind-the-search")?;
    all_ends(cx, laptop)
}

/// The router goes to another channel: the station finds it there, ours moves with the station, and the client stays.
fn the_router_moves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = Both::named(cx)?;
    both.joined(cx)?;
    let laptop = both.served(cx, "on", StationPower::Awake)?;
    let before = stands(cx)?.linked_us;
    both.routers.moves(cx, "router-moves", ROUTERS)?;
    let begun = Instant::now();
    // It may be given up before the router is there: then it is asked again, as a program does.
    loop {
        let now = stands(cx)?;
        match now.link {
            LinkStands::Linked(_) if now.linked_us != before => break,
            LinkStands::GivenUp(_) => {
                joins(cx, LINK)?;
            }
            LinkStands::Linked(_) | LinkStands::Interrupted(_) | LinkStands::None => {
                check(
                    begun.elapsed() < GIVES_UP,
                    format!("the station does not find its network: {now:?}"),
                )?;
                std::thread::sleep(LOOK);
            }
        }
    }
    let station = leases(cx, LINK)?;
    cx.measure("found-again", json!({ "ms": begun.elapsed().as_millis() }));
    serves_on(cx, SECONDARY)?;
    awaits_within(cx, GIVES_UP, |now| now.iter().count() == 1)?;
    both_answer(cx, "on-the-other-channel", station)?;
    let (_, left) = laptop.leaves()?;
    cx.measure("the-laptop", json!(left));
    ours::halts(cx)?;
    leaves(cx)?;
    both.routers.joined_by(cx, "router-back", ROUTERS)?;
    ours::ends(cx)?;
    check(
        left.joins == 1,
        format!("the laptop joined {} times", left.joins),
    )
}
