//! A Wi-Fi station of ours in a network of the stand's router. See the README.
#![forbid(unsafe_code)]

mod network;
mod station;
mod traffic;

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_station::{
    Akm, Connect, Connected, Counts, Disconnect, Disconnected, EndRadio, LinkStands, Linked,
    Management, Protection, RadioEnded, ReadRefused, Refused, Request, Security, Why,
};
use oer_lab_records::router::{ManagementProtection, RouterSecurity};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::Network;
use crate::station::{ANSWER, joins, leases, names, stands};

const CASES: [Case; 5] = [
    Case {
        name: "wpa2",
        run: wpa2,
    },
    Case {
        name: "wpa3",
        run: wpa3,
    },
    Case {
        name: "traffic",
        run: traffic,
    },
    Case {
        name: "again",
        run: again,
    },
    Case {
        name: "an-hour",
        run: an_hour,
    },
];

/// How long a link, an address and a network that is not to be come take at the most.
const LINK: Duration = Duration::from_secs(20);
const GIVES_UP: Duration = Duration::from_secs(60);
/// How long the radio takes to be down, a stop that waits for the last unit among it.
const DOWN: Duration = Duration::from_secs(5);
/// The octets that go over TCP and come back.
const STREAM: usize = 64 * 1024;
/// The hour, a series of a hundred pings at a time.
const SERIES: usize = 36;
/// Of the echoes of the hour, those that may be missing.
const MISSING: usize = 36;

fn main() -> Main {
    let scenario =
        Scenario::new("station", "hil-station", &[Request::KEYS]).using_air_exclusively();
    oer_hil_host_harness::main(&scenario, &[Group::any(&CASES).leasing(&network::NEEDS)])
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
        why == Why::Sae
    })
}

fn joined_by(
    cx: &mut Cx<'_>,
    network: RouterSecurity,
    security: Security,
    is_wrong: impl Fn(Why) -> bool,
) -> Result<(), Failure> {
    let network = Network::served(cx, network)?;
    names(cx, &network, security, network.another())?;
    let wrong = cx.call(Connect, GIVES_UP)?;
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
    let took = names(cx, &network, security, network.passphrase())?;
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
    let expected = match (security, linked.protection) {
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
        (Security::Wpa2 | Security::Wpa3, _) => false,
    };
    check(
        expected,
        format!("it is protected so: {:?}", linked.protection),
    )?;
    leaves(cx)?;
    // The ear shows that a frame was, and never that none was.
    let whole = |ways: oer_hil_host_air::Ways| ways.from_station >= 2 && ways.to_station >= 2;
    let sae = security == Security::Wpa2 || whole(heard.sae);
    if whole(heard.eapol) && sae {
        Ok(())
    } else {
        Err(Failure::Incomplete(format!(
            "the ear missed some of it: {heard:?}"
        )))
    }
}

/// An address, echoes of the router and of this host, and a stream there and back.
fn traffic(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let begun = Instant::now();
    let (_network, _) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    cx.measure(
        "to-an-address",
        json!({ "ms": begun.elapsed().as_millis() }),
    );
    let answered = traffic::pings(cx, "pings", address)?;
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
    leaves(cx)
}

/// A link that ends and is made again; then the radio's end, and its second start.
fn again(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (_network, first) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    leaves(cx)?;
    check(
        matches!(stands(cx)?.link, LinkStands::None),
        "a station that left says that it stands",
    )?;
    let second = joins(cx, LINK)?;
    check(second == first, format!("{second:?} behind {first:?}"))?;
    let behind = leases(cx, LINK)?;
    traffic::answers(cx, "behind-a-disconnect", behind)?;
    ends(cx)?;
    let third = joins(cx, LINK)?;
    check(
        third == first,
        format!("{third:?} behind the radio's end, {first:?} before"),
    )?;
    let last = leases(cx, LINK)?;
    check(last == address, "the router leased another address")?;
    traffic::answers(cx, "behind-the-radios-end", last)?;
    leaves(cx)
}

/// An hour of standing linked, a ping a second.
fn an_hour(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (_network, _) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    let before = stands(cx)?;
    let mut answered = Vec::new();
    for series in 0..SERIES {
        let some = traffic::series(cx, &format!("hour-{series}"), address)?;
        answered.push(some.len());
        let now = stands(cx)?;
        check(
            now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
            format!("the link fell in series {series}: {now:?}"),
        )?;
    }
    let lost = refused(cx)?;
    let missing = (100 * SERIES).saturating_sub(answered.iter().sum());
    cx.measure(
        "hour",
        json!({
            "answered": answered,
            "missing": missing,
            "lost_for_want_of_room": lost.for_want_of_room(),
            "refused": format!("{lost:?}"),
        }),
    );
    check(missing <= MISSING, format!("{missing} echoes are missing"))?;
    // The radio is down once every buffer is home.
    ends(cx)
}

/// The station in a fresh network of WPA2 and WPA3, by WPA3.
fn in_a_network(cx: &mut Cx<'_>) -> Result<(Network, Linked), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    Ok((network, linked))
}

fn leaves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let left = cx.call(Disconnect, ANSWER)?;
    check(
        left == Disconnected::Done,
        format!("its disconnect: {left:?}"),
    )
}

fn ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let begun = Instant::now();
    let ended = cx.call(EndRadio, DOWN)?;
    cx.measure("radio-down", json!({ "ms": begun.elapsed().as_millis() }));
    check(
        ended == RadioEnded::Done,
        format!("the radio's end: {ended:?}"),
    )
}

fn refused(cx: &mut Cx<'_>) -> Result<Counts, Failure> {
    match cx.call(ReadRefused, ANSWER)? {
        Refused::Counted(counts) => Ok(counts),
        other => Err(Failure::Fail(format!("the radio's counts: {other:?}"))),
    }
}
