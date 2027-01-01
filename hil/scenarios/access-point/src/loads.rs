//! How the access point's air is shared, what its clients cost it, and how late its beacons go.

use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use oer_hil_host_air::beacons_late;
use oer_hil_host_echo::link::{
    Goes, LASTS, OCTETS, OfTwo, difference, from_the_device_at, from_two, opens, own_chains, paced,
    socket_from, socket_to, to_the_device, to_two,
};
use oer_hil_host_echo::traffic::highest_class;
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, check};
use oer_hil_services_access_point::{NetworkStands, Security};
use oer_lab_records::station::{ACCESS_POINT_OVER_THE_ROUTER, StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::network::{
    ACCESS_POINT, CHANNEL, KEPT_OF_A_STREAM, NEEDS_OF_BOTH, Network, ROUTER_THERE, heard, pings,
    pings_of_the_laptop, the_laptop_s, the_router_listens,
};
use crate::others::{came, unread};
use crate::{awaits, awaits_within, clients, ends, halts, none_lost, refused, runs, stands};

const CASES: [Case; 5] = [
    Case {
        name: "one-client",
        within: Duration::from_secs(420),
        run: one_client,
    },
    Case {
        name: "a-silent-second",
        within: Duration::from_secs(600),
        run: a_silent_second,
    },
    Case {
        name: "two-at-full-rate",
        within: Duration::from_secs(600),
        run: two_at_full_rate,
    },
    Case {
        name: "beacons",
        within: Duration::from_secs(600),
        run: beacons,
    },
    Case {
        name: "stops",
        within: Duration::from_secs(900),
        run: stops,
    },
];

/// The program of the scenario `name`, which puts `image` under its loads.
pub fn main(name: &'static str, image: &'static str) -> Main {
    runs(
        name,
        image,
        &[Group::built(&[("dut", &["speed"])], &CASES).leasing(&NEEDS_OF_BOTH)],
    )
}

/// A little more than HT20 carries.
pub const MORE_THAN_IT_CARRIES: (u64, u16) = (75_000_000, OCTETS);
pub const BY_WPA2: (StationSecurity, StationPower) = (StationSecurity::Wpa2, StationPower::Awake);

/// What was offered above the air's rate lies in the client's queues, and goes yet.
const EMPTIES: Duration = Duration::from_secs(5);

/// A client to measure by: this host's socket to the device over its radio, and where the device reaches it.
pub struct Over {
    pub socket: UdpSocket,
    pub there: Ipv4Addr,
}

impl Over {
    fn the_router() -> Result<Self, Failure> {
        Ok(Self {
            socket: socket_to(ACCESS_POINT_OVER_THE_ROUTER)?,
            there: ROUTER_THERE,
        })
    }

    pub fn the_laptop() -> Result<Self, Failure> {
        let own = the_laptop_s()?;
        Ok(Self {
            socket: socket_from(own, ACCESS_POINT)?,
            there: own,
        })
    }

    /// Ten seconds from the device and ten to it, each as fast as they go.
    fn both_ways(&self, cx: &mut Cx<'_>) -> Result<Value, Failure> {
        let before = own_chains(cx)?;
        let (sent, _) = from_the_device_at(cx, &self.socket, self.there, Goes::One, &mut ())?;
        let chains = difference(&before, &own_chains(cx)?);
        let taken = to_the_device(cx, &self.socket, MORE_THAN_IT_CARRIES, &mut ())?;
        if let Some(refused) = &taken.refused {
            none_lost(refused)?;
        }
        std::thread::sleep(EMPTIES);
        Ok(json!({ "from_the_device": sent, "chains": chains, "to_the_device": taken.told }))
    }
}

/// Each of the two alone on the network.
fn one_client(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop", BY_WPA2)?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let told = Over::the_laptop()?.both_ways(cx)?;
    cx.measure("the-laptop-alone", told);
    laptop.leaves()?;
    awaits(cx, |now| now.iter().count() == 0)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let told = Over::the_router()?.both_ways(cx)?;
    cx.measure("the-router-alone", told);
    router.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// One measured while the other is on the network and says nothing: awake, asleep, and the other way about.
fn a_silent_second(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    for (name, power) in [
        ("awake", StationPower::Awake),
        ("asleep", StationPower::Saves),
    ] {
        let laptop = network.joined_by_the_laptop(cx, name, (StationSecurity::Wpa2, power))?;
        let before = awaits(cx, |now| now.iter().count() == 2)?;
        // Until it sleeps.
        std::thread::sleep(Duration::from_secs(15));
        let told = Over::the_router()?.both_ways(cx)?;
        cx.measure(format!("the-router-beside-a-laptop-{name}"), told);
        if power == StationPower::Awake {
            let told = Over::the_laptop()?.both_ways(cx)?;
            cx.measure("the-laptop-beside-the-router", told);
        }
        check(
            came(&before, &clients(cx)?) == 0,
            "a client fell off and came again",
        )?;
        laptop.leaves()?;
        awaits(cx, |now| now.iter().count() == 1)?;
    }
    router.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// Both at full rate at once, the device sending and then taking, each against itself with the other silent.
fn two_at_full_rate(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    let laptop = network.joined_by_the_laptop(cx, "laptop", BY_WPA2)?;
    let before = awaits(cx, |now| now.iter().count() == 2)?;
    let (by_the_router, by_the_laptop) = (Over::the_router()?, Over::the_laptop()?);
    let alone = by_the_router.both_ways(cx)?;
    cx.measure("the-router", alone);
    let alone = by_the_laptop.both_ways(cx)?;
    cx.measure("the-laptop", alone);
    let hosts = [
        (&by_the_router.socket, by_the_router.there),
        (&by_the_laptop.socket, by_the_laptop.there),
    ];
    let (told, chains) = to_both(cx, hosts)?;
    cx.measure("from-the-device-to-both", told);
    cx.measure("chains-to-both", chains);
    // The same halves of the socket's credits, and one client: what the halves cost, and what the second client.
    let again = Over::the_laptop()?;
    let halves = [
        (&by_the_laptop.socket, by_the_laptop.there),
        (&again.socket, again.there),
    ];
    let (told, chains) = to_both(cx, halves)?;
    cx.measure("from-the-device-to-one-by-halves", told);
    cx.measure("chains-to-one-by-halves", chains);
    let (told, moved) = from_two(cx, hosts, MORE_THAN_IT_CARRIES)?;
    cx.measure("to-the-device-from-both", told);
    if let Some(refused) = &moved.refused {
        none_lost(refused)?;
    }
    check(
        came(&before, &clients(cx)?) == 0,
        "a client fell off and came again",
    )?;
    laptop.leaves()?;
    router.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// The device sends to both, and what chains its radio made of it.
fn to_both(cx: &mut Cx<'_>, hosts: OfTwo<'_>) -> Result<(Value, Value), Failure> {
    let before = own_chains(cx)?;
    let (told, _) = to_two(cx, hosts)?;
    Ok((told, json!(difference(&before, &own_chains(cx)?))))
}

/// How late each beacon goes behind its time, as the router hears it: nobody sends, the device does, the laptop does, and the
/// laptop does by its voice queue.
fn beacons(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop", BY_WPA2)?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let over = Over::the_laptop()?;
    let own = Eui48::new(stands(cx)?.own);
    for load in [Load::Nobody, Load::TheDevice, Load::TheLaptop, Load::Voice] {
        let name = format!("{load:?}");
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT_OF_A_STREAM)?;
        match load {
            Load::Nobody => std::thread::sleep(LASTS),
            Load::TheDevice => {
                from_the_device_at(cx, &over.socket, over.there, Goes::One, &mut ())?;
            }
            Load::TheLaptop => {
                to_the_device(cx, &over.socket, MORE_THAN_IT_CARRIES, &mut ())?;
            }
            Load::Voice => {
                let voice = socket_from(over.there, ACCESS_POINT)?;
                highest_class(&voice)?;
                opens(&voice)?;
                // Short ones, a thousand a second: as many accesses as a queue gets.
                paced(&voice, (1_280_000, 160), LASTS);
            }
        }
        let file = heard(listens)?;
        let late = Late::of(&file, own)?;
        cx.measure(&name, late.told());
        late.heard(&name)?;
    }
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// How late each beacon of the access point's went, in microseconds, in their order.
pub struct Late(Vec<u64>);

impl Late {
    /// Those that the capture `file` has.
    pub fn of(file: &[u8], own: Eui48) -> Result<Self, Failure> {
        let mut late = beacons_late(file, own)
            .map_err(unread)?
            .into_iter()
            .map(|late| u64::try_from(late.as_micros()).unwrap_or(u64::MAX))
            .collect::<Vec<_>>();
        late.sort_unstable();
        Ok(Self(late))
    }

    pub fn told(&self) -> Value {
        let at = |percent: usize| {
            let place = self.0.len().saturating_mul(percent) / 100;
            self.0.get(place).copied()
        };
        json!({
            "heard": self.0.len(),
            "late_us": { "least": self.0.first(), "median": at(50), "p95": at(95), "most": self.0.last() },
        })
    }

    /// Ten seconds have ninety-seven.
    pub fn heard(&self, what: &str) -> Result<(), Failure> {
        check(
            self.0.len() > 50,
            format!("{what}: {} beacons heard", self.0.len()),
        )
    }
}

#[derive(Clone, Copy, Debug)]
enum Load {
    Nobody,
    TheDevice,
    TheLaptop,
    Voice,
}

/// Ten stops of the network with two clients that come back to it by themselves: by turns while the laptop sleeps on it, and
/// while both are somewhere in their joining. Behind them both are there again.
fn stops(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const TIMES: u32 = 10;
    /// How long the laptop is left alone until it sleeps.
    const SLEEPS: Duration = Duration::from_secs(15);
    /// A stop amid a joining comes so long behind the network's start, and each next one so much later.
    const FIRST: Duration = Duration::from_millis(300);
    const LATER: Duration = Duration::from_millis(250);
    /// A client whose joining was cut looks for the network again only behind a while.
    const BACK: Duration = Duration::from_secs(120);
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa3, StationPower::Saves))?;
    let mut there = Vec::new();
    for time in 0..TIMES {
        if time.is_multiple_of(2) {
            awaits_within(cx, BACK, |now| now.iter().count() == 2)?;
            std::thread::sleep(SLEEPS);
        } else {
            std::thread::sleep(FIRST.saturating_add(LATER.saturating_mul(time)));
        }
        there.push(clients(cx)?.iter().count());
        halts(cx)?;
        let now = stands(cx)?;
        check(
            now.network == NetworkStands::None && clients(cx)?.iter().count() == 0,
            format!("a network that ended says that it stands: {now:?}"),
        )?;
        network.serves(cx)?;
    }
    awaits_within(cx, BACK, |now| now.iter().count() == 2)?;
    let answered = (
        pings(cx, "router-pings")?,
        pings_of_the_laptop(cx, "laptop-pings")?,
    );
    let (_, of_the_laptop) = laptop.leaves()?;
    let (_, of_the_router) = router.leaves()?;
    cx.measure(
        "stops",
        json!({
            "clients_at_each": there,
            "the_laptop_joined": of_the_laptop.joins,
            "the_router_joined": of_the_router.joins,
            "pings": answered,
        }),
    );
    check(
        answered.0.len() >= 9 && answered.1.len() >= 9,
        "the clients are not answered behind the stops",
    )?;
    let now = stands(cx)?;
    check(
        now.interrupted == 0 && now.network == NetworkStands::Serves { channel: CHANNEL },
        format!("the network fell: {now:?}"),
    )?;
    none_lost(&refused(cx)?)?;
    halts(cx)?;
    ends(cx)
}

/// MEASURE (tasks/766, 13).
pub const GAIN: [Case; 3] = [
    Case {
        name: "gain",
        within: Duration::from_secs(900),
        run: |cx| turns(cx, ["H", "E", "H", "E", "H"]),
    },
    Case {
        name: "padding",
        within: Duration::from_secs(2_400),
        run: paddings,
    },
    Case {
        name: "air",
        within: Duration::from_secs(600),
        run: |cx| {
            for mode in ["E", "H"] {
                let (network, laptop) = of_mode(cx, mode, 0)?;
                let over = Over::the_laptop()?;
                let listens = the_router_listens(cx, &format!("air-{mode}.pcap"), 512)?;
                over.both(cx, &format!("air-{mode}"))?;
                heard(listens)?;
                laptop.leaves()?;
                halts(cx)?;
                ends(cx)?;
                drop(network);
            }
            Ok(())
        },
    },
];

fn of_mode(
    cx: &mut Cx<'_>,
    mode: &str,
    turn: usize,
) -> Result<(Network, crate::network::Joined), Failure> {
    let name = format!("oer-hil-{}-{turn}{mode}", std::process::id());
    let (network, _) = Network::called(cx, name, Security::Wpa3)?;
    network.serves(cx)?;
    let by = (StationSecurity::Wpa3, StationPower::Awake);
    let laptop = network.joined_by_the_laptop(cx, &format!("laptop-{turn}{mode}"), by)?;
    awaits(cx, |now| now.iter().count() == 1)?;
    Ok((network, laptop))
}

/// From the device alone, by turns, each turn a network of its own; the next naming tells the padding that its MAC had.
fn paddings(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for turn in 0..26_usize {
        // E Z Z E, so that a drift favours neither.
        let mode = ["E", "Z", "Z", "E"][turn % 4];
        let (network, laptop) = of_mode(cx, mode, turn)?;
        let over = Over::the_laptop()?;
        let (sent, _) = from_the_device_at(cx, &over.socket, over.there, Goes::One, &mut ())?;
        cx.measure(format!("{turn}-{mode}"), sent);
        laptop.leaves()?;
        halts(cx)?;
        ends(cx)?;
        let had = network.names(cx)?;
        cx.measure(format!("{turn}-{mode}-padding"), json!(had));
    }
    Ok(())
}

fn turns(cx: &mut Cx<'_>, modes: [&str; 5]) -> Result<(), Failure> {
    for (turn, mode) in modes.into_iter().enumerate() {
        let (_network, laptop) = of_mode(cx, mode, turn)?;
        Over::the_laptop()?.both(cx, &format!("{turn}-{mode}"))?;
        laptop.leaves()?;
        halts(cx)?;
        ends(cx)?;
    }
    Ok(())
}

impl Over {
    fn both(&self, cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
        let (sent, _) = from_the_device_at(cx, &self.socket, self.there, Goes::One, &mut ())?;
        cx.measure(format!("{name}-from-the-device"), sent);
        let taken = to_the_device(cx, &self.socket, (130_000_000, OCTETS), &mut ())?;
        cx.measure(format!("{name}-to-the-device"), taken.told);
        std::thread::sleep(EMPTIES);
        Ok(())
    }
}
