//! An access point of ours, whose clients are the stand's router and its laptop. See the README.
#![forbid(unsafe_code)]

mod crowd;
pub mod group_key;
mod he;
mod loads;
pub mod network;
pub mod others;
mod own;
mod phone;
mod probed;
mod restart;
mod waits;

pub use crowd::{main as of_a_crowd, of_he as of_a_crowd_by_he};
pub use loads::main as under_load;
pub use own::main as of_our_stations;
pub use phone::main as with_the_phone;
pub use probed::main as asked_for;

use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{
    Goes, LASTS, OCTETS, from_the_device_at, own_stops, socket_to, streams, to_the_device,
};
use oer_hil_host_echo::traffic;
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_access_point::{
    Akm, Client, Clients, EndRadio, Halt, Halted, Management, NetworkStands, Protection,
    RadioEnded, Read, ReadClients, Security, Stands,
};
use oer_hil_services_link::{Counts, OwnStops, ReadRefused, Refused, StreamWay};
use oer_lab_records::station::ACCESS_POINT_OVER_THE_ROUTER;
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

use crate::network::{ACCESS_POINT, CHANNEL, CLIENT, Network, pings};

/// The access point's board.
const DUT: &str = "dut";
/// An answer that waits for no frame of the air, or for a few.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a change of the clients may take to be told, and how often it is looked for.
const TOLD: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(100);
/// How long the radio takes to be down, a stop that waits for the last unit among it.
const DOWN: Duration = Duration::from_secs(5);
/// The octets that go over TCP and come back.
const STREAM: usize = 64 * 1024;

const CASES: [Case; 6] = [
    Case {
        name: "wpa2",
        within: Duration::from_secs(300),
        run: |cx| serves(cx, Security::Wpa2),
    },
    Case {
        name: "wpa3",
        within: Duration::from_secs(300),
        run: |cx| serves(cx, Security::Wpa3),
    },
    Case {
        name: "again",
        within: Duration::from_secs(420),
        run: again,
    },
    Case {
        name: "twenty-ends",
        within: Duration::from_secs(1_200),
        run: twenty_ends,
    },
    Case {
        name: "ten-seconds",
        within: Duration::from_secs(300),
        run: ten_seconds,
    },
    Case {
        name: "a-stream-comes",
        within: Duration::from_secs(300),
        run: a_stream_comes,
    },
];

/// The program of scenario `name`, which puts `image` through the cases.
pub fn main(name: &'static str, image: &'static str) -> Main {
    runs(
        name,
        image,
        &[
            Group::built(&[("dut", &[])], &CASES).leasing(&network::NEEDS),
            Group::built(&[("dut", &[])], &others::CASES).leasing(&network::NEEDS_OF_BOTH),
            Group::built(&[("dut", &["groups"])], &others::GROUPS).leasing(&network::NEEDS_OF_BOTH),
            Group::built(&[("dut", &["mdns"])], &others::FOUND).leasing(&network::NEEDS_OF_BOTH),
            Group::built(&[("dut", &["short-group-keys"])], &group_key::CASES)
                .leasing(&network::NEEDS_OF_BOTH),
        ],
    )
}

/// The same against an `image` that has HE, and what goes by it.
pub fn of_he(name: &'static str, image: &'static str) -> Main {
    runs(
        name,
        image,
        &[
            Group::built(&[("dut", &[])], &CASES).leasing(&network::NEEDS),
            Group::built(&[("dut", &[])], &others::CASES).leasing(&network::NEEDS_OF_BOTH),
            Group::built(&[("dut", &[])], &he::CASES).leasing(&network::NEEDS_OF_BOTH),
        ],
    )
}

fn runs(name: &'static str, image: &'static str, groups: &[Group]) -> Main {
    let scenario = Scenario::new(
        name,
        image,
        &[
            oer_hil_services_link::Request::KEYS,
            oer_hil_services_access_point::Request::KEYS,
        ],
    )
    .using_air_exclusively();
    oer_hil_host_harness::main(&scenario, groups)
}

/// The router is a client, and this host sends a stream by it for ten seconds, as fast as the device takes it. Told, and
/// judged by nothing but its wholeness.
fn a_stream_comes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let joined = network.joined_by_the_router(cx, "joined")?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let streamed = streams(
        cx,
        ACCESS_POINT_OVER_THE_ROUTER,
        StreamWay::FromTheHost,
        |address| traffic::write_stream((address, traffic::ECHO), LASTS),
    )?;
    cx.measure("stream", streamed.told);
    joined.leaves()?;
    halts(cx)?;
    ends(cx)?;
    streamed.whole
}

/// The router joins by `security`, leases an address, and everything of this host's comes back over its radio. It leaves,
/// and the access point says so.
fn serves(cx: &mut Cx<'_>, security: Security) -> Result<(), Failure> {
    let (network, secret_us) = Network::named(cx, security)?;
    network.serves(cx)?;
    let before = clients(cx)?;
    let joined = network.joined_by_the_router(cx, "joined")?;
    let there = awaits(cx, |now| now.iter().count() == 1)?;
    let client = the_one(&there)?;
    cx.measure(
        "client",
        json!({
            "secret_us": secret_us,
            "protection": format!("{:?}", client.protection),
            "came": there.joined.wrapping_sub(before.joined),
        }),
    );
    let expected = Protection::Rsn {
        akm: match security {
            Security::Wpa2 => Akm::Psk,
            Security::Wpa3 | Security::Wpa2AndWpa3 | Security::Wpa3Overriding => Akm::Sae,
        },
        management: Management::Protected,
    };
    check(
        client.protection == expected
            || (security == Security::Wpa2
                && matches!(
                    client.protection,
                    Protection::Rsn {
                        akm: Akm::Psk | Akm::PskSha256,
                        ..
                    }
                )),
        format!("the client is protected so: {:?}", client.protection),
    )?;
    let answered = pings(cx, "pings")?;
    let datagrams = traffic::datagrams(ACCESS_POINT_OVER_THE_ROUTER)?;
    let took = traffic::stream(ACCESS_POINT_OVER_THE_ROUTER, STREAM)?;
    let lost = refused(cx)?;
    let (said, left) = joined.leaves()?;
    cx.measure(
        "traffic",
        json!({
            "pings": answered,
            "datagrams": datagrams,
            "stream": { "octets": STREAM, "ms": took.as_millis() },
            "lost_for_want_of_room": lost.for_want_of_room(),
            "refused": format!("{lost:?}"),
            "the_router": { "joined": said, "left": left },
        }),
    );
    let gone = awaits(cx, |now| now.iter().count() == 0)?;
    let now = stands(cx)?;
    cx.measure("left", json!(gone.left.wrapping_sub(before.left)));
    check(
        (said.access_point, said.address) == (ACCESS_POINT, CLIENT),
        format!(
            "the router leased {} of {}",
            said.address, said.access_point
        ),
    )?;
    check(
        left.joins == 1,
        format!("the router joined {} times", left.joins),
    )?;
    check(
        answered.len() >= 9,
        format!("{} of 10 pings came back", answered.len()),
    )?;
    check(
        datagrams >= 9,
        format!("{datagrams} of 10 datagrams came back"),
    )?;
    check(
        now.interrupted == 0 && now.network == NetworkStands::Serves { channel: CHANNEL },
        format!("the network fell: {now:?}"),
    )?;
    none_lost(&lost)?;
    halts(cx)?;
    ends(cx)
}

/// The network ends with its client on it and comes again; then the radio, three times. Each time the router joins and is
/// answered.
fn again(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let joined = network.joined_by_the_router(cx, "first")?;
    answers(cx, "first-pings")?;
    halts(cx)?;
    let now = stands(cx)?;
    check(
        now.network == NetworkStands::None && clients(cx)?.iter().count() == 0,
        format!("a network that ended says that it stands: {now:?}"),
    )?;
    // The router looks for it as long as it has the word to: it comes by itself.
    network.serves(cx)?;
    awaits_long(cx)?;
    answers(cx, "behind-a-halt")?;
    let (_, left) = joined.leaves()?;
    cx.measure("joins-over-a-halt", json!(left.joins));
    for time in 0..3 {
        // With a client on it, whom the end tells.
        let joined = network.joined_by_the_router(cx, &format!("on-{time}"))?;
        ends(cx)?;
        drop(joined);
        // The radio's end forgot the network too.
        network.names(cx)?;
        network.serves(cx)?;
        let joined = network.joined_by_the_router(cx, &format!("behind-{time}"))?;
        answers(cx, &format!("behind-the-radios-end-{time}"))?;
        joined.leaves()?;
        awaits(cx, |now| now.iter().count() == 0)?;
    }
    ends(cx)
}

/// The radio ends twenty times with its client on it. Each time the client is back by itself and is answered as at first.
fn twenty_ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const TIMES: u32 = 20;
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let joined = network.joined_by_the_router(cx, "joined")?;
    let first = the_one(&awaits_long(cx)?)?.protection;
    answers(cx, "at-first")?;
    for time in 0..TIMES {
        ends(cx)?;
        // The radio's end forgot the network too.
        network.names(cx)?;
        let begun = Instant::now();
        network.serves(cx)?;
        let back = the_one(&awaits_long(cx)?)?.protection;
        cx.measure(
            "back",
            json!({ "time": time, "ms": begun.elapsed().as_millis() }),
        );
        check(back == first, format!("{back:?} behind {first:?}"))?;
        answers(cx, &format!("behind-{time}"))?;
    }
    let (_, left) = joined.leaves()?;
    let (now, own) = (stands(cx)?, own_stops(cx)?);
    cx.measure("the-router-joined", json!(left.joins));
    check(
        now.interrupted == 0 && own == OwnStops::default(),
        format!("it ended by itself: {now:?}, {own:?}"),
    )?;
    ends(cx)
}

/// Datagrams for ten seconds, one way after the other. Told, but for what the MAC had acknowledged.
fn ten_seconds(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let joined = network.joined_by_the_router(cx, "joined")?;
    let socket = socket_to(ACCESS_POINT_OVER_THE_ROUTER)?;
    // What every client of one stream carries, before anything lies in the router's queues.
    let light = to_the_device(cx, &socket, (10_000_000, OCTETS), &mut ())?;
    cx.measure("received-light", light.told);
    // The device sends to the router, which has this host's port open behind the first echo.
    let (sent, _) = from_the_device_at(cx, &socket, CLIENT, Goes::One, &mut ())?;
    cx.measure("sent", sent);
    // A little more than HT20 carries.
    let taken = to_the_device(cx, &socket, (75_000_000, OCTETS), &mut ())?;
    cx.measure("received", taken.told);
    let (_, left) = joined.leaves()?;
    cx.measure(
        "the-router",
        json!({ "left": left, "seconds": LASTS.as_secs().saturating_mul(3) }),
    );
    for refused in [&light.refused, &taken.refused].into_iter().flatten() {
        none_lost(refused)?;
    }
    halts(cx)?;
    ends(cx)
}

/// Where its network stands.
pub fn stands(cx: &mut Cx<'_>) -> Result<Stands, Failure> {
    cx.device(DUT)?.call(Read, ANSWER)
}

/// Who is on it.
pub fn clients(cx: &mut Cx<'_>) -> Result<Clients, Failure> {
    cx.device(DUT)?.call(ReadClients, ANSWER)
}

/// The clients, once they are as `are` says.
fn awaits(cx: &mut Cx<'_>, are: impl Fn(&Clients) -> bool) -> Result<Clients, Failure> {
    awaits_within(cx, TOLD, are)
}

/// A client that comes back by itself: it looks for its network again and again.
fn awaits_long(cx: &mut Cx<'_>) -> Result<Clients, Failure> {
    awaits_within(cx, Duration::from_secs(60), |now| now.iter().count() == 1)
}

/// The clients, once they are as `are` says, within so long.
pub fn awaits_within(
    cx: &mut Cx<'_>,
    within: Duration,
    are: impl Fn(&Clients) -> bool,
) -> Result<Clients, Failure> {
    let begun = Instant::now();
    loop {
        let now = clients(cx)?;
        if are(&now) {
            return Ok(now);
        }
        if begun.elapsed() > within {
            return Err(Failure::Fail(format!(
                "the access point says {} clients, {} came and {} went",
                now.iter().count(),
                now.joined,
                now.left
            )));
        }
        std::thread::sleep(LOOK);
    }
}

fn the_one(clients: &Clients) -> Result<Client, Failure> {
    clients
        .iter()
        .next()
        .copied()
        .ok_or_else(|| Failure::Fail("nobody is on the network".to_owned()))
}

/// The router's pings are answered.
fn answers(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let answered = pings(cx, name)?;
    cx.measure(name, json!(answered));
    check(
        answered.len() >= 9,
        format!("{} of 10 pings came back", answered.len()),
    )
}

/// Its network ends.
pub fn halts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let halted = cx.device(DUT)?.call(Halt, ANSWER)?;
    check(
        halted == Halted::Done,
        format!("the network's end: {halted:?}"),
    )
}

/// The radio ends.
pub fn ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let begun = Instant::now();
    let ended = cx.device(DUT)?.call(EndRadio, DOWN)?;
    cx.measure("radio-down", json!({ "ms": begun.elapsed().as_millis() }));
    check(
        ended == RadioEnded::Done,
        format!("the radio's end: {ended:?}"),
    )
}

/// What the radio refused since it began.
pub fn refused(cx: &mut Cx<'_>) -> Result<Counts, Failure> {
    match cx.device(DUT)?.call(ReadRefused, ANSWER)? {
        Refused::Counted(counts) => Ok(counts),
        other => Err(Failure::Fail(format!(
            "the radio counts nothing: {other:?}"
        ))),
    }
}

/// No frame that the MAC had acknowledged was lost for want of room.
fn none_lost(refused: &Counts) -> Result<(), Failure> {
    let lost = refused.for_want_of_room();
    check(
        lost == 0,
        format!("{lost} acknowledged frames found no room: {refused:?}"),
    )
}
