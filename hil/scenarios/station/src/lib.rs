//! A Wi-Fi station of ours in a network of the stand's router. See the README.
#![forbid(unsafe_code)]

mod a_set;
mod beside;
mod fails;
mod foreign;
mod gate;
mod he;
mod held;
mod life;
mod many;
mod measured;
mod names;
pub mod network;
mod overlap;
mod pings;
pub mod station;
mod turns;
mod two;
mod vendors;

use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{OCTETS, first_echo, paced, socket_to};
use oer_hil_host_echo::traffic;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_link::{Counts, ReadRefused, Refused};
use oer_hil_services_station::{
    Akm, Beacons, Connect, Connected, Disconnect, Disconnected, EndRadio, LinkStands, Linked,
    Management, Protection, RadioEnded, Security, Transition, Why,
};
use oer_lab_records::laptop::SERVED_ADDRESS;
use oer_lab_records::router::{
    ManagementProtection, PersonalTransition, RouterSecurity, RsnOverriding,
};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::security::overriding::RsnVariant;
use serde_json::json;

pub use crate::beside::main as beside_others;
pub use crate::fails::main as fails;
pub use crate::gate::{main as gate, of_he as gate_of_he};
pub use crate::he::main as he;
pub use crate::held::main as he_held;
pub use crate::names::two as names_two;
use crate::network::Network;
use crate::station::{ANSWER, DUT, joins, leases, leases_in, names, stands};
pub use crate::turns::main as he_by_turns;
pub use crate::two::{main as he_two, of_the_vendors as he_two_vendors, with_a_phone as he_phone};
pub use crate::vendors::main as gate_of_the_vendors;

const CASES: [Case; 13] = [
    Case {
        name: "echoed",
        within: Duration::from_secs(240),
        run: echoed,
    },
    Case {
        name: "wpa2",
        within: Duration::from_secs(240),
        run: wpa2,
    },
    Case {
        name: "wpa3",
        within: Duration::from_secs(240),
        run: wpa3,
    },
    Case {
        name: "a-password-with-an-identifier",
        within: Duration::from_secs(300),
        run: identified,
    },
    Case {
        name: "overriding",
        within: Duration::from_secs(300),
        run: overriding,
    },
    Case {
        name: "transition-over",
        within: Duration::from_secs(480),
        run: transition_over,
    },
    Case {
        name: "traffic",
        within: Duration::from_secs(240),
        run: traffic,
    },
    Case {
        name: "a-silent-peer",
        within: Duration::from_secs(300),
        run: a_silent_peer,
    },
    Case {
        name: "again",
        within: Duration::from_secs(240),
        run: again,
    },
    Case {
        name: "answers-as-it-comes-back",
        within: Duration::from_secs(300),
        run: answers_as_it_comes_back,
    },
    Case {
        name: "five-minutes",
        within: Duration::from_secs(480),
        run: five_minutes,
    },
    Case {
        name: "protected-beacons",
        within: Duration::from_secs(420),
        run: protected_beacons,
    },
    Case {
        name: "restart-pmf-required",
        within: Duration::from_secs(240),
        run: life::restart_pmf_required,
    },
];

/// What one hart is slower than at 40 MHz, judged where the network has a hart of its own: all that the air brings,
/// and both ways at once.
const AT_40: [Case; 5] = [
    Case {
        name: "ht40-receives",
        within: Duration::from_secs(240),
        run: measured::ht40_receives,
    },
    Case {
        name: "ht40-both-ways-65",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways_65,
    },
    Case {
        name: "ht40-both-ways",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways,
    },
    Case {
        name: "ht40-both-ways-full",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways_full,
    },
    Case {
        name: "ht40-stream-both-ways",
        within: Duration::from_secs(240),
        run: measured::ht40_stream_both_ways,
    },
];

/// The same, told: one hart is slower than the air.
const AT_40_TOLD: [Case; 5] = [
    Case {
        name: "ht40-receives",
        within: Duration::from_secs(240),
        run: measured::ht40_receives_told,
    },
    Case {
        name: "ht40-both-ways-65",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways_65_told,
    },
    Case {
        name: "ht40-both-ways",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways_told,
    },
    Case {
        name: "ht40-both-ways-full",
        within: Duration::from_secs(240),
        run: measured::ht40_both_ways_full_told,
    },
    Case {
        name: "ht40-stream-both-ways",
        within: Duration::from_secs(240),
        run: measured::ht40_stream_both_ways_told,
    },
];

/// Those of the figures of speed, each for an image that counts.
const SPEED: [Case; 9] = [
    Case {
        name: "network-stands",
        within: Duration::from_secs(240),
        run: measured::network_stands,
    },
    Case {
        name: "ht40-stream-sends",
        within: Duration::from_secs(240),
        run: measured::ht40_stream_sends,
    },
    Case {
        name: "ht40-stream-receives",
        within: Duration::from_secs(240),
        run: measured::ht40_stream_receives,
    },
    Case {
        name: "ht40-short",
        within: Duration::from_secs(240),
        run: measured::ht40_short,
    },
    Case {
        name: "ht20-both-ways",
        within: Duration::from_secs(240),
        run: measured::ht20_both_ways,
    },
    Case {
        name: "ht20-light",
        within: Duration::from_secs(240),
        run: measured::ht20_light,
    },
    Case {
        name: "ht20-sends",
        within: Duration::from_secs(240),
        run: measured::ht20_sends,
    },
    Case {
        name: "ht20-receives",
        within: Duration::from_secs(240),
        run: measured::ht20_receives,
    },
    Case {
        name: "ht40-sends",
        within: Duration::from_secs(240),
        run: measured::ht40_sends,
    },
];

/// Of an image whose echo hears groups of hosts.
const GROUPS: [Case; 1] = [Case {
    name: "groups",
    within: Duration::from_secs(240),
    run: groups,
}];

/// The services of an image of a station: the link's and its own.
pub(crate) const KEYS: [&[oer_protocols_host_link_wire::Key]; 2] = [
    oer_hil_services_link::Request::KEYS,
    oer_hil_services_station::Request::KEYS,
];

/// How long a link, an address and a network that is not to be come take at the most.
const LINK: Duration = Duration::from_secs(20);
const GIVES_UP: Duration = Duration::from_secs(60);
/// How long the radio takes to be down, a stop that waits for the last unit among it.
const DOWN: Duration = Duration::from_secs(5);
/// The octets that go over TCP and come back.
const STREAM: usize = 64 * 1024;
/// How often the router renews its group key, in seconds, by its profile for a station.
const REKEYS: u64 = 30;
/// The echoes of the five minutes, ten a second.
const ECHOES: u32 = 3_000;
/// Of those, how many may be missing.
const MISSING: usize = 30;

/// Whether the figures at 40 MHz that ask for more than one hart have a gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum At40 {
    Judged,
    Told,
}

/// The program of scenario `name`, which puts `image` through the cases.
pub fn main(name: &'static str, image: &'static str, judges: At40) -> Main {
    let at_40: &'static [Case] = match judges {
        At40::Judged => &AT_40,
        At40::Told => &AT_40_TOLD,
    };
    let scenario = Scenario::new(name, image, &KEYS).using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[
            Group::built(&[("dut", &[])], &CASES).leasing(&network::NEEDS),
            Group::built(&[("dut", &[])], &a_set::CASES).leasing(&network::NEEDS),
            Group::built(&[("dut", &[])], &life::CASES).leasing(&network::WIDE_NEEDS),
            Group::built(&[("dut", &[])], &many::OF_HT).leasing(&network::WIDE_NEEDS),
            Group::built(&[("dut", &["names"])], &names::CASES).leasing(&network::NEEDS),
            Group::built(&[("dut", &["groups"])], &GROUPS).leasing(&network::NEEDS),
            Group::built(&[("dut", &[])], &overlap::CASES).leasing(&network::OVERLAP_NEEDS),
            Group::built(&[("dut", &["near"])], &overlap::FOREIGN).leasing(&network::OVERLAP_NEEDS),
            Group::built(&[("dut", &["speed", "near"])], &foreign::CASES)
                .leasing(&network::OVERLAP_NEEDS),
            Group::built(&[("dut", &["speed"])], &SPEED).leasing(&network::HEARD_NEEDS),
            Group::built(&[("dut", &["speed"])], at_40).leasing(&network::HEARD_NEEDS),
        ],
    )
}

/// What the station echoes, by the measures that the image of both roles has too. Told.
fn echoed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    let told = oer_hil_host_echo::link::echoes(std::net::Ipv4Addr::UNSPECIFIED, address)?;
    cx.measure("echoed", told);
    leaves(cx)?;
    ends(cx)
}

/// By WPA2: a wrong password first, which ends as one, then the right one.
fn wpa2(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let security = RouterSecurity::Wpa2(ManagementProtection::Offered);
    joined_by(cx, security, Security::Wpa2, |why| {
        // The access point verifies Message 2 and does not answer: its deauthentication comes, or our time
        // ends (IEEE Std 802.11-2024, 9.4.1.7: 2, or 15 of the handshake's timeout).
        matches!(why, Why::Handshake | Why::AccessPoint { reason: 2 | 15 })
    })
}

/// By WPA3, the same.
fn wpa3(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(cx, RouterSecurity::Wpa3, Security::Wpa3, |why| {
        // The access point answers a Confirm that does not verify with 15, or not at all (IEEE Std 802.11-2024,
        // Table 9-80: the challenge's failure).
        matches!(why, Why::Sae | Why::SaeRefused { status: 15 })
    })
}

/// The network's password has an identifier. The station that names it joins; one that names another is refused, and told
/// so.
fn identified(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, own) = Network::identified(cx, RouterSecurity::Wpa3)?;
    let named = |identifier: &str| {
        heapless::Vec::from_slice(identifier.as_bytes())
            .map(Security::Wpa3Named)
            .map_err(|_| Failure::Defect("an identifier is too long".to_owned()))
    };
    names(
        cx,
        &network,
        named(&format!("{own}-another"))?,
        network.passphrase(),
    )?;
    let refused = cx.device(DUT)?.call(Connect, GIVES_UP)?;
    cx.measure("another-identifier", json!(format!("{refused:?}")));
    check(
        refused == Connected::GivenUp(Why::SaeRefused { status: 123 }),
        format!("another identifier ended so: {refused:?}"),
    )?;
    names(cx, &network, named(&own)?, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    cx.measure("its-identifier", json!(format!("{linked:?}")));
    let expected = Protection::Rsn {
        akm: Akm::Sae,
        management: Management::Protected,
    };
    check(
        linked.protection == expected,
        format!("it is protected so: {:?}", linked.protection),
    )?;
    let address = leases(cx, LINK)?;
    pings::answers(cx, "by-its-identifier", address)?;
    leaves(cx)
}

/// A network of WPA2 and WPA3 as the next ones say it.
const fn mixed(overriding: RsnOverriding, transition: PersonalTransition) -> RouterSecurity {
    RouterSecurity::Wpa2AndWpa3 {
        overriding,
        transition,
    }
}

/// The network's RSN element has the pre-shared key alone, and SAE lies in the elements that override it. The station joins
/// by the one that its profile takes, and its request names which.
fn overriding(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let security = mixed(RsnOverriding::Alone, PersonalTransition::Open);
    let network = Network::served(cx, security)?;
    let mut missed = Vec::new();
    for (profile, sae, selection) in [
        (Security::Wpa3, true, RsnVariant::RsneOverride),
        (Security::Wpa2, false, RsnVariant::Rsne),
    ] {
        let name = format!("{profile:?}");
        names(cx, &network, profile, network.passphrase())?;
        let ear = network::Listens::to_a_joining(cx, &format!("{name}.pcap"))?;
        let linked = joins(cx, LINK)?;
        let own = Eui48::new(stands(cx)?.own);
        let heard = ear.ends(own)?;
        cx.measure(
            &name,
            json!({
                "linked": format!("{linked:?}"),
                "heard": heard,
                "names": format!("{:?}", heard.selection),
            }),
        );
        let is_sae = matches!(linked.protection, Protection::Rsn { akm: Akm::Sae, .. });
        check(
            is_sae == sae,
            format!("{name} joined so: {:?}", linked.protection),
        )?;
        match (heard.request, heard.selection) {
            (Some(_), said) => check(
                said == Some(selection),
                format!("the request of {name} says {said:?}, not {selection:?}"),
            )?,
            (None, _) => missed.push(name),
        }
        leaves(cx)?;
    }
    if missed.is_empty() {
        Ok(())
    } else {
        Err(Failure::NotJudged(
            Cause::Evidence,
            format!("the ear missed the requests of {missed:?}"),
        ))
    }
}

/// The station goes while it echoes, by its leave and by its radio's end, four times each in one boot, and comes back. It
/// has its address yet, and answers of it wait as it is linked: it asks for its neighbor in its first moment, which the
/// access point may not let pass yet. It answers all the same within half a second.
fn answers_as_it_comes_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    /// The lab's own look and a lone echo among it.
    const SOON: Duration = Duration::from_millis(500);
    /// How long it echoes until it goes, and how long this host goes on behind that.
    const ECHOES: Duration = Duration::from_secs(1);
    const ON: Duration = Duration::from_millis(500);
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let first = first_echo(address, LINK)?;
    let socket = socket_to(address)?;
    let mut took = Vec::new();
    for radio_ends in [false, false, false, false, true, true, true, true] {
        std::thread::scope(|scope| {
            scope.spawn(|| paced(&socket, (20_000_000, OCTETS), ECHOES.saturating_add(ON)));
            std::thread::sleep(ECHOES);
            if radio_ends { ends(cx) } else { leaves(cx) }
        })?;
        if radio_ends {
            // The radio's end forgot the network too.
            names(cx, &network, Security::Wpa3, network.passphrase())?;
        }
        joins(cx, LINK)?;
        took.push(first_echo(address, LINK)?);
    }
    let ms: Vec<_> = took.iter().map(Duration::as_millis).collect();
    cx.measure(
        "ms-from-the-link-to-an-echo",
        json!({ "first": first.as_millis(), "again": ms }),
    );
    leaves(cx)?;
    check(
        took.iter().all(|took| *took <= SOON),
        format!("it answers so many ms behind its link: {ms:?}"),
    )
}

/// A network of WPA2 and WPA3 says that its transition is over: the station, whose profile takes both, comes by the
/// pre-shared key no more, where the same name offers nothing else. One that says nothing of it is joined so.
///
/// The station that takes both asks the network of both with protection of management frames that it can and does
/// not require, and has it (Wi-Fi Alliance, WPA3 Specification 4.0, 2.3).
fn transition_over(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut is_heard = false;
    for (said, expected) in [
        (PersonalTransition::Open, Transition::Unsaid),
        (PersonalTransition::Over, Transition::Over),
    ] {
        let network = Network::unserved()?;
        let of = |what: &str| format!("{said:?}-{what}").to_lowercase();
        network.joined_by(cx, &of("both"), mixed(RsnOverriding::Without, said))?;
        names(cx, &network, Security::Wpa2AndWpa3, network.passphrase())?;
        let ear = network::Listens::to_a_joining(cx, &of("both.pcap"))?;
        let first = joins(cx, LINK)?;
        let stood = stands(cx)?;
        let told = stood.transition;
        let asked = ear.ends(Eui48::new(stood.own))?;
        is_heard |= asked.request.is_some();
        let asks = asked.capabilities.map(|said| (said.mfpc(), said.mfpr()));
        leaves(cx)?;
        let alone = RouterSecurity::Wpa2(ManagementProtection::Offered);
        network.joined_by(cx, &of("wpa2-alone"), alone)?;
        let then = cx.device(DUT)?.call(Connect, GIVES_UP)?;
        cx.measure(
            of("transition"),
            json!({
                "first": format!("{first:?}"),
                "asked": asked,
                "protection-can-and-requires": asks,
                "told": format!("{told:?}"),
                "then": format!("{then:?}"),
            }),
        );
        check(
            first.protection
                == Protection::Rsn {
                    akm: Akm::Sae,
                    management: Management::Protected,
                },
            format!("a network of both is joined so: {:?}", first.protection),
        )?;
        if asked.request.is_some() {
            check(
                asks == Some((true, false)),
                format!("its request says that it can and that it requires: {asks:?}"),
            )?;
        }
        check(told == expected, format!("the station heard {told:?}"))?;
        let by_the_key = matches!(
            then,
            Connected::Linked(Linked {
                protection: Protection::Rsn {
                    akm: Akm::Psk | Akm::PskSha256,
                    ..
                },
                ..
            })
        );
        match expected {
            Transition::Unsaid => {
                check(by_the_key, format!("by WPA2 alone: {then:?}"))?;
                leaves(cx)?;
            }
            Transition::Over => check(
                then == Connected::GivenUp(Why::NotFound),
                format!("a network that said WPA2 was over ended so: {then:?}"),
            )?,
        }
    }
    if is_heard {
        Ok(())
    } else {
        Err(Failure::NotJudged(
            Cause::Evidence,
            "the ear missed both requests".into(),
        ))
    }
}

fn joined_by(
    cx: &mut Cx<'_>,
    network: RouterSecurity,
    security: Security,
    is_wrong: impl Fn(Why) -> bool,
) -> Result<(), Failure> {
    let network = Network::served(cx, network)?;
    names(cx, &network, security.clone(), network.another())?;
    let wrong = cx.device(DUT)?.call(Connect, GIVES_UP)?;
    cx.measure("wrong-password", json!(format!("{wrong:?}")));
    let Connected::GivenUp(why) = wrong else {
        return Err(Failure::Fail(format!(
            "a wrong password ended so: {wrong:?}"
        )));
    };
    check(
        is_wrong(why),
        format!("a wrong password is told as {why:?}"),
    )?;

    let listens = network::Listens::begins(cx)?;
    let took = names(cx, &network, security.clone(), network.passphrase())?;
    let linked = joins(cx, LINK)?;
    let since = stands(cx)?;
    let heard = listens.ends(Eui48::new(since.own))?;
    cx.measure(
        "joined",
        json!({
            "secret_us": took,
            "protection": format!("{:?}", linked.protection),
            "linked_us": since.linked_us,
            "heard": heard,
        }),
    );
    check(
        linked.channel == network::CHANNEL,
        "it is on another channel",
    )?;
    let expected = match (&security, linked.protection) {
        (
            Security::Wpa2,
            Protection::Rsn {
                akm: Akm::Psk | Akm::PskSha256,
                management: Management::Protected,
            },
        )
        | (
            Security::Wpa3,
            Protection::Rsn {
                akm: Akm::Sae,
                management: Management::Protected,
            },
        ) => true,
        (Security::Wpa2 | Security::Wpa3 | Security::Wpa3Named(_) | Security::Wpa2AndWpa3, _) => {
            false
        }
    };
    check(
        expected,
        format!("it is protected so: {:?}", linked.protection),
    )?;
    leases(cx, LINK)?;
    leaves(cx)?;
    // The ear shows that a frame was, and never that none was.
    let whole = |ways: oer_hil_host_air::Ways| ways.from_station >= 2 && ways.to_station >= 2;
    let sae = security == Security::Wpa2 || whole(heard.sae);
    if whole(heard.eapol) && sae {
        Ok(())
    } else {
        Err(Failure::NotJudged(
            Cause::Evidence,
            format!("the ear missed some of it: {heard:?}"),
        ))
    }
}

/// An address, echoes of the router and of this host, and a stream there and back.
fn traffic(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (_network, _) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    let answered = pings::pings(cx, "pings", address)?;
    let datagrams = traffic::datagrams(address)?;
    let took = traffic::stream(address, STREAM)?;
    let lost = refused(cx)?;
    cx.measure(
        "traffic",
        json!({
            "pings": answered,
            "datagrams": datagrams,
            "stream": { "octets": STREAM, "ms": took.as_millis() },
            "lost_for_want_of_room": lost.for_want_of_room(),
            "refused": format!("{lost:?}"),
        }),
    );
    check(
        answered.len() >= 9,
        format!("{} of 10 pings came back", answered.len()),
    )?;
    check(
        datagrams >= 9,
        format!("{datagrams} of 10 datagrams came back"),
    )?;
    leaves(cx)?;
    none_lost(&lost)
}

/// How long the peer of a connection says nothing: longer than the image takes to find one gone, 25 s, and shorter than
/// it waits for one to speak, 60 s.
const SAYS_NOTHING: Duration = Duration::from_secs(40);
/// How long the router drops what is the device's: the end comes by the router's own time, before the next connection.
const UNREACHED: Duration = Duration::from_secs(35);
/// How long the echo of a connection may take whose seat is free: the device's server has one.
const HAS_A_SEAT: Duration = Duration::from_secs(5);

/// The device asks this host's TCP whether it lives (RFC 9293, 3.8.4). One that answers keeps its connection, however
/// long nobody says anything; one that has gone without a word loses it, and the next has its seat.
fn a_silent_peer(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    let mut talk = traffic::Talk::begin(address)?;
    let ms = |took: std::io::Result<Duration>| match took {
        Ok(took) => json!(took.as_millis()),
        Err(error) => json!(format!("{:?}", error.kind())),
    };
    let first = talk.echoes();
    std::thread::sleep(SAYS_NOTHING);
    let still = talk.echoes();
    network.unreaches(cx, address, UNREACHED)?;
    std::thread::sleep(SAYS_NOTHING);
    let next = traffic::Talk::begin(address)?.echoes();
    let gone = talk.echoes();
    network.reaches(cx)?;
    let (kept, seated, ended) = (
        still.is_ok(),
        next.as_ref().is_ok_and(|took| *took < HAS_A_SEAT),
        gone.as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset),
    );
    cx.measure(
        "a-silent-peer",
        json!({
            "first_ms": ms(first), "after_silence_ms": ms(still),
            "next_connection_ms": ms(next), "the_one_that_went": ms(gone),
        }),
    );
    check(kept, "a peer that answers lost its connection")?;
    check(seated, "the connection of a peer that went kept its seat")?;
    check(ended, "the connection of a peer that went lives yet")?;
    leaves(cx)
}

/// A link that ends and is made again; then the radio's end, and its second start.
fn again(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, first) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    leaves(cx)?;
    check(
        matches!(stands(cx)?.link, LinkStands::None),
        "a station that left says that it stands",
    )?;
    let second = joins(cx, LINK)?;
    check(second == first, format!("{second:?} behind {first:?}"))?;
    let behind = leases(cx, LINK)?;
    pings::answers(cx, "behind-a-disconnect", behind)?;
    ends(cx)?;
    // The radio's end forgot the network too.
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let third = joins(cx, LINK)?;
    check(
        third == first,
        format!("{third:?} behind the radio's end, {first:?} before"),
    )?;
    let last = leases(cx, LINK)?;
    check(last == address, "the router leased another address")?;
    pings::answers(cx, "behind-the-radios-end", last)?;
    leaves(cx)
}

/// Five minutes of a link whose group key the router renews twice a minute: ten echoes a second.
///
/// An access point ends the link of a station that does not answer a group key handshake
/// (IEEE Std 802.11-2024, 12.7.7.4), so a link that stands has answered each.
fn five_minutes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = in_a_network(cx)?;
    let rekeys = network.renews_its_group_key(cx)?;
    check(
        rekeys == Some(REKEYS),
        format!("the router renews its group key every {rekeys:?} s, not {REKEYS}"),
    )?;
    let address = leases(cx, LINK)?;
    let before = stands(cx)?;
    let missing = traffic::steady(address, ECHOES)?;
    let now = stands(cx)?;
    let lost = refused(cx)?;
    cx.measure(
        "five-minutes",
        json!({
            "missing": missing,
            "lost_for_want_of_room": lost.for_want_of_room(),
            "refused": format!("{lost:?}"),
        }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(
        missing.len() <= MISSING,
        format!("{} echoes are missing", missing.len()),
    )?;
    // The radio is down once every buffer is home.
    ends(cx)
}

/// This host is the access point by the laptop's radio: what it sends to a group goes to the group's station address on the
/// air, and the station's radio hears it or does not. What the station sends to one comes here.
fn groups(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, serves) = Network::of_the_laptop(cx)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let heard = oer_hil_host_echo::groups::both_ways(cx, SERVED_ADDRESS, address);
    leaves(cx)?;
    serves.end(ANSWER)?;
    heard
}

/// The laptop's network, which protects its beacons and renews their key three times while the laptop pings the
/// station a hundred times: the station reads them by the network's key, and the link never falls.
///
/// The laptop signs with every second key that it gives, and for the others goes on with the one before
/// (hostapd 2.12 over an Intel radio, the stand, 2026-12-29), and at the beginning with one that it gave nobody. So the
/// beacons may be refused until its first renewal, and are proven at the end.
fn protected_beacons(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, serves) = Network::of_the_laptop(cx)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let listens = network::Listens::by_the_router(cx)?;
    let linked = joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let before = stands(cx)?;
    let heard = listens.ends(Eui48::new(before.own))?;
    let answered = pings::of_the_laptop(cx, "laptop-pings", address)?;
    let now = stands(cx)?;
    cx.measure(
        "protected-beacons",
        json!({
            "protection": format!("{:?}", linked.protection),
            "heard": heard,
            "answered": answered,
            "beacons": format!("{:?}", now.beacons),
            "news": now.beacon_news,
        }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(answered >= 95, format!("{answered} of 100 pings came back"))?;
    check(
        now.beacons == Beacons::Proven,
        format!("the beacons are read so: {:?}", now.beacons),
    )?;
    leaves(cx)?;
    serves.end(ANSWER)?;
    // The network said that its Message 3 has the name, and the station's request that it wants it so.
    match heard.asks {
        Some(said) if said[2] & 0x20 != 0 => Ok(()),
        Some(said) => Err(Failure::Fail(format!(
            "the request does not ask for the network's name: {said:02x?}"
        ))),
        None => Err(Failure::NotJudged(
            Cause::Evidence,
            "the ear missed the request".to_owned(),
        )),
    }
}

/// The station in a fresh network of WPA2 and WPA3, by WPA3.
fn in_a_network(cx: &mut Cx<'_>) -> Result<(Network, Linked), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    Ok((network, linked))
}

/// Its Disconnect ends.
pub fn leaves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    leaves_at(cx, DUT)
}

fn leaves_at(cx: &mut Cx<'_>, role: &str) -> Result<(), Failure> {
    let left = cx.device(role)?.call(Disconnect, ANSWER)?;
    check(
        left == Disconnected::Done,
        format!("its disconnect: {left:?}"),
    )
}

fn ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let begun = Instant::now();
    let ended = cx.device(DUT)?.call(EndRadio, DOWN)?;
    cx.measure("radio-down", json!({ "ms": begun.elapsed().as_millis() }));
    check(
        ended == RadioEnded::Done,
        format!("the radio's end: {ended:?}"),
    )
}

/// No frame that the MAC had acknowledged was lost for want of room.
fn none_lost(refused: &Counts) -> Result<(), Failure> {
    let lost = refused.for_want_of_room();
    check(
        lost == 0,
        format!("{lost} acknowledged frames found no room: {refused:?}"),
    )
}

fn refused(cx: &mut Cx<'_>) -> Result<Counts, Failure> {
    match cx.device(DUT)?.call(ReadRefused, ANSWER)? {
        Refused::Counted(counts) => Ok(counts),
        other => Err(Failure::Fail(format!("the radio's counts: {other:?}"))),
    }
}
