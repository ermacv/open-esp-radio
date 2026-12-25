//! The ESP32-S31's Wi-Fi port under the data engine, on three boards of one image: an access point
//! and its two stations. Frames each way, open and sealed, each chain counted by how its end was
//! found, keys renewed under traffic, and a second start. See the README.
#![forbid(unsafe_code)]

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Role, Scenario, check};
use oer_hil_services_wifi_port::{
    BringUp, BroughtUp, FromPeer, Join, Joined, Key, Leave, Left, Protection, Received, Renew,
    Renewed, Request, Send, Sent, Settled, Stop, Stopped, Take, Taken,
};
use oer_protocols_hil_protocol::Service as _;

const AP: &str = "ap";
/// The stations, in the order of their numbers at the access point.
const STATIONS: [&str; 2] = ["b", "c"];
const IMAGE: &str = "esp32s31-port";
const ROLES: &[Role] = &[
    Role::new(AP, IMAGE, &[Request::KEYS]),
    Role::new("b", IMAGE, &[Request::KEYS]),
    Role::new("c", IMAGE, &[Request::KEYS]),
];
const SCENARIO: Scenario = Scenario::with_roles("wifi-port", ROLES).using_air_exclusively();

const CASES: [Case; 6] = [
    Case {
        name: "bring-up",
        run: bring_up,
    },
    Case {
        name: "each-way",
        run: each_way,
    },
    Case {
        name: "sealed",
        run: sealed,
    },
    Case {
        name: "key-change",
        run: key_change,
    },
    Case {
        name: "open-behind-sealed",
        run: open_behind_sealed,
    },
    // Last: it ends the first run of all three.
    Case {
        name: "second-start",
        run: second_start,
    },
];

/// The frames of one way of a case.
const FRAMES: u16 = 200;
/// The renewals under each stream.
const RENEWALS: u16 = 10;
/// The streams.
const STREAMS: u16 = 6;
/// The frames under which a link ends.
const LEAVE_UNDER: u16 = 40;
/// A start: the PHY's registration is most of it.
const BRING_UP: Duration = Duration::from_secs(20);
/// Any other command, the longest a [`Send`] whose every frame meets its lifetime.
const STEP: Duration = Duration::from_secs(20);

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[Group::for_role(AP, &["access-point"], &CASES)])
}

/// Keep `value` as the measure `name` of `role`.
fn keep(cx: &mut Cx<'_>, role: &str, name: &str, value: &impl serde::Serialize) {
    cx.measure(
        format!("{role}/{name}"),
        serde_json::to_value(value).unwrap_or_default(),
    );
}

/// Start `role`'s radio; its address.
fn start(cx: &mut Cx<'_>, role: &str) -> Result<[u8; 6], Failure> {
    match cx.device(role)?.call(BringUp {}, BRING_UP)? {
        BroughtUp::Up {
            address,
            port_octets,
            engine_octets,
            lent_micros,
            channel_micros,
        } => {
            keep(cx, role, "port-octets", &port_octets);
            keep(cx, role, "engine-octets", &engine_octets);
            keep(cx, role, "lent-micros", &lent_micros);
            keep(cx, role, "channel-micros", &channel_micros);
            Ok(address)
        }
        other => Err(Failure::Fail(format!("{role}: bring-up: {other:?}"))),
    }
}

/// Every board.
fn boards() -> impl Iterator<Item = &'static str> {
    [AP].into_iter().chain(STATIONS)
}

/// The access point's number of each station, with the station.
fn numbered() -> impl Iterator<Item = (u8, &'static str)> {
    (0..).zip(STATIONS)
}

fn join(cx: &mut Cx<'_>, role: &str, asked: Join) -> Result<(), Failure> {
    match cx.device(role)?.call(asked, STEP)? {
        Joined::Joined => Ok(()),
        other @ Joined::Refused(_) => Err(Failure::Fail(format!("{role}: join: {other:?}"))),
    }
}

/// Start every board, and link each station with the access point, both sides alike.
fn meet(cx: &mut Cx<'_>, protection: Protection) -> Result<(), Failure> {
    meet_as(cx, protection, protection).map(|_| ())
}

/// The boards' addresses.
struct Addresses {
    ap: [u8; 6],
    stations: Vec<[u8; 6]>,
}

/// Start every board, and link each station with the access point, each side with its protection.
fn meet_as(cx: &mut Cx<'_>, ap: Protection, stations: Protection) -> Result<Addresses, Failure> {
    let access_point = start(cx, AP)?;
    let mut addresses = Addresses {
        ap: access_point,
        stations: Vec::new(),
    };
    for (at, station) in numbered() {
        let peer = start(cx, station)?;
        addresses.stations.push(peer);
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection: ap,
            },
        )?;
        join(
            cx,
            station,
            Join {
                at: 0,
                peer: access_point,
                protection: stations,
            },
        )?;
    }
    Ok(addresses)
}

/// Every board afresh.
fn boot(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for role in boards() {
        cx.device(role)?.reset()?;
    }
    Ok(())
}

/// Every board afresh, met.
fn afresh(cx: &mut Cx<'_>, protection: Protection) -> Result<(), Failure> {
    boot(cx)?;
    meet(cx, protection)
}

fn renew(cx: &mut Cx<'_>, role: &str, at: u8, key: Key) -> Result<(), Failure> {
    match cx.device(role)?.call(Renew { at, key }, STEP)? {
        Renewed::Renewed => Ok(()),
        other @ Renewed::Refused(_) => Err(Failure::Fail(format!("{role}: renew: {other:?}"))),
    }
}

fn take(cx: &mut Cx<'_>, role: &str) -> Result<Received, Failure> {
    match cx.device(role)?.call(Take {}, STEP)? {
        Taken::Taken(received) => Ok(received),
        other @ Taken::Refused(_) => Err(Failure::Fail(format!("{role}: take: {other:?}"))),
    }
}

/// The settled chains of `sent`, or how it failed.
fn settled(role: &str, sent: Sent) -> Result<Settled, Failure> {
    match sent {
        Sent::Sent(settled) => Ok(settled),
        other => Err(Failure::Fail(format!("{role}: send: {other:?}"))),
    }
}

/// Every chain settled behind an end that the handler had counted.
const fn by_their_interrupts(settled: &Settled) -> bool {
    settled.by_interrupt == FRAMES && settled.otherwise == 0
}

/// Whether a key was renewed at the receiver right before the frames.
#[derive(Clone, Copy)]
enum Behind {
    Nothing,
    /// For as long as the longest frame runs, the port cannot tell whose key opened a frame, and
    /// says it was the earlier one's.
    Renewal,
}

/// A way: the sender and its number for the receiver, the receiver and its number for the sender.
type Way<'a> = ((&'a str, u8), (&'a str, u8));

/// `FRAMES` frames of one board to another, numbered from `first`: every chain settled at its own
/// interrupt, every acknowledged frame given whole to the network of the right peer.
fn one_way(
    cx: &mut Cx<'_>,
    ((from, to_number), (to, from_number)): Way<'_>,
    first: u16,
    behind: Behind,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let sent = cx.device(from)?.call(
        Send {
            to: to_number,
            first,
            frames: FRAMES,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/sent-to-{to}"), &sent);
    keep(cx, to, &format!("{name}/received-from-{from}"), &received);
    let settled = settled(from, sent)?;
    let at = usize::from(from_number);
    let of = received.from.get(at).copied().unwrap_or_default();
    let elsewhere = received
        .from
        .iter()
        .enumerate()
        .any(|(peer, counts)| peer != at && *counts != FromPeer::default());
    let doubted = match behind {
        Behind::Nothing => received.earlier_key == 0,
        Behind::Renewal => of.whole > 0,
    };
    check(
        by_their_interrupts(&settled)
            // A frame whose acknowledgement was lost was received too.
            && (settled.acknowledged..=FRAMES)
                .contains(&of.whole.saturating_add(received.earlier_key))
            // The air loses some, a deaf board all.
            && settled.acknowledged >= const { FRAMES / 2 }
            && of.mismatched == 0
            && !elsewhere
            && doubted
            && !received.needs_stop,
        format!("{name}: {from} sent {settled:?}, {to} received {received:?}"),
    )
}

/// Each station's frames to the access point, and the access point's to each.
fn every_way(cx: &mut Cx<'_>, first: u16, behind: Behind, name: &str) -> Result<(), Failure> {
    for (at, station) in numbered() {
        one_way(cx, ((station, 0), (AP, at)), first, behind, name)?;
        one_way(cx, ((AP, at), (station, 0)), first, behind, name)?;
    }
    Ok(())
}

fn bring_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Open)
}

fn each_way(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Open)?;
    every_way(cx, 0, Behind::Nothing, "open")
}

fn sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, Behind::Nothing, "first-key")?;
    for (at, station) in numbered() {
        renew(cx, AP, at, Key::Second)?;
        renew(cx, station, 0, Key::Second)?;
    }
    every_way(cx, FRAMES, Behind::Renewal, "second-key")?;
    every_way(
        cx,
        const { 2 * FRAMES },
        Behind::Nothing,
        "second-key-settled",
    )
}

/// A station sends under the first key while the access point's is renewed to the second and back.
/// A frame opened by the key that is gone never reaches the network. Behind the renewals the frames
/// are whole again, and the other station's were never touched.
fn key_change(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, other] = STATIONS;
    afresh(cx, Protection::Sealed(Key::First))?;
    take(cx, AP)?;
    let mut first = 0_u16;
    let (mut sends, mut parts) = (Vec::new(), Vec::new());
    for _ in 0..STREAMS {
        let posted = cx.device(station)?.post(Send {
            to: 0,
            first,
            frames: FRAMES,
        })?;
        first = first.saturating_add(FRAMES);
        for key in [Key::Second, Key::First]
            .into_iter()
            .cycle()
            .take(usize::from(RENEWALS))
        {
            renew(cx, AP, 0, key)?;
        }
        sends.push(cx.device(station)?.wait(posted, STEP)?);
        parts.push(take(cx, AP)?);
    }
    keep(cx, station, "key-change/sent", &sends);
    keep(cx, AP, "key-change/received", &parts);
    for sent in sends {
        let settled = settled(station, sent)?;
        check(
            by_their_interrupts(&settled),
            format!("key-change: {station} sent {settled:?}"),
        )?;
    }
    let whole = parts
        .iter()
        .filter_map(|part| part.from.first())
        .map(|of| u32::from(of.whole))
        .sum::<u32>();
    check(
        whole > 0
            && parts
                .iter()
                .all(|part| !part.needs_stop && part.from.iter().all(|of| of.mismatched == 0)),
        format!("key-change: {AP} received {parts:?}"),
    )?;
    one_way(
        cx,
        ((other, 0), (AP, 1)),
        0,
        Behind::Nothing,
        "beside-the-renewals",
    )?;
    one_way(
        cx,
        ((station, 0), (AP, 0)),
        first,
        Behind::Nothing,
        "after-the-renewals",
    )
}

/// `from`'s sealed link to an open board ends with a chain on the air: nothing of the sealed frames
/// came in the clear, not the one that was on the air either.
fn leaves(
    cx: &mut Cx<'_>,
    ((from, to_number), (to, _)): Way<'_>,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let left = cx.device(from)?.call(
        Leave {
            at: to_number,
            first: 0,
            frames: LEAVE_UNDER,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/left"), &left);
    keep(cx, to, &format!("{name}/received-from-{from}"), &received);
    let Left::Left {
        settled,
        on_the_air,
    } = left
    else {
        return Err(Failure::Fail(format!("{name}: {from} left: {left:?}")));
    };
    check(
        on_the_air == 1
            // They reached the other board, which cannot open them.
            && settled.acknowledged >= const { LEAVE_UNDER / 4 }
            && received.from.iter().all(|of| *of == FromPeer::default())
            && !received.needs_stop,
        format!("{name}: {from} left with {left:?}, {to} received {received:?}"),
    )
}

/// An interface whose sealed link ended goes on in the open without a start between: its sealed
/// frames stay sealed to the last, and the open ones behind them are whole. A station's, then the
/// access point's, whose reception ends with its last client.
fn open_behind_sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sealed = Protection::Sealed(Key::First);
    boot(cx)?;
    let addresses = meet_as(cx, Protection::Open, sealed)?;
    for (at, station) in numbered() {
        leaves(cx, ((station, 0), (AP, at)), "station")?;
        join(
            cx,
            station,
            Join {
                at: 0,
                peer: addresses.ap,
                protection: Protection::Open,
            },
        )?;
    }
    every_way(cx, 0, Behind::Nothing, "station-open")?;

    boot(cx)?;
    let addresses = meet_as(cx, sealed, Protection::Open)?;
    for (at, station) in numbered() {
        leaves(cx, ((AP, at), (station, 0)), "access-point")?;
    }
    for (at, peer) in (0..).zip(addresses.stations) {
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection: Protection::Open,
            },
        )?;
    }
    every_way(cx, 0, Behind::Nothing, "access-point-open")
}

/// A stop leaves every board as its first start found it, and the second run is as the first: in the
/// open, though keys were there.
fn second_start(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, Behind::Nothing, "first-run")?;
    for role in boards() {
        let stopped = cx.device(role)?.call(Stop {}, STEP)?;
        keep(cx, role, "stopped", &stopped);
        check(
            matches!(
                stopped,
                Stopped::Stopped {
                    home: true,
                    anomaly: false,
                    ..
                }
            ),
            format!("{role}: stop: {stopped:?}"),
        )?;
    }
    meet(cx, Protection::Open)?;
    every_way(cx, 0, Behind::Nothing, "second-run")
}
