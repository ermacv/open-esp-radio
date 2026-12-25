//! The ESP32-S31's Wi-Fi port on two boards of one image, with nothing above it: frames each way,
//! open and sealed, each chain counted by how its end was found, the frames told as an earlier
//! key's, and a second start. See the README.
#![forbid(unsafe_code)]

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Role, Scenario, check};
use oer_hil_services_wifi_port::{
    BringUp, BroughtUp, Key, Listen, Listening, Protection, Received, Request, Send, Sent, Settled,
    Stop, Stopped, Take, Taken,
};
use oer_protocols_hil_protocol::Service as _;

const A: &str = "a";
const B: &str = "b";
const IMAGE: &str = "esp32s31-port";
const ROLES: &[Role] = &[
    Role::new(A, IMAGE, &[Request::KEYS]),
    Role::new(B, IMAGE, &[Request::KEYS]),
];
const SCENARIO: Scenario = Scenario::with_roles("wifi-port", ROLES).using_air_exclusively();

const CASES: [Case; 5] = [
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
    // Last: it ends the first run of both.
    Case {
        name: "second-start",
        run: second_start,
    },
];

/// The frames of one way of a case.
const FRAMES: u16 = 200;
/// The key changes under a stream.
const CHANGES: u16 = 60;
/// A start: the PHY's registration is most of it.
const BRING_UP: Duration = Duration::from_secs(20);
/// Any other command, the longest a [`Send`] whose every frame meets its lifetime.
const STEP: Duration = Duration::from_secs(20);

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[Group::any(&CASES)])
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
            station,
            port_octets,
            lent_micros,
            channel_micros,
        } => {
            keep(cx, role, "lent-micros", &lent_micros);
            keep(cx, role, "channel-micros", &channel_micros);
            keep(cx, role, "port-octets", &port_octets);
            Ok(station)
        }
        other => Err(Failure::Fail(format!("{role}: bring-up: {other:?}"))),
    }
}

/// Start both boards and make each the other's peer, in the open.
fn meet(cx: &mut Cx<'_>) -> Result<[[u8; 6]; 2], Failure> {
    let stations = [start(cx, A)?, start(cx, B)?];
    protect(cx, stations, Protection::Open)?;
    Ok(stations)
}

/// Both boards afresh, met.
fn afresh(cx: &mut Cx<'_>) -> Result<[[u8; 6]; 2], Failure> {
    for role in [A, B] {
        cx.device(role)?.reset()?;
    }
    meet(cx)
}

/// Both boards' frames go under `protection` from now on.
fn protect(cx: &mut Cx<'_>, [a, b]: [[u8; 6]; 2], protection: Protection) -> Result<(), Failure> {
    for (role, peer) in [(A, b), (B, a)] {
        listen(cx, role, Listen { peer, protection })?;
    }
    Ok(())
}

fn listen(cx: &mut Cx<'_>, role: &str, asked: Listen) -> Result<(), Failure> {
    match cx.device(role)?.call(asked, STEP)? {
        Listening::Set => Ok(()),
        other @ Listening::Refused(_) => Err(Failure::Fail(format!("{role}: listen: {other:?}"))),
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

/// How the frames that go under a protection are told at their receiver.
#[derive(Clone, Copy)]
enum Verified {
    None,
    Every,
    /// A key was removed before the first of them: for as long as the longest frame runs, the port
    /// cannot tell whose key opened a frame, and says it was the earlier one's.
    BehindARemoval,
}

/// `FRAMES` frames of `from` to `to`, numbered from `first`: every chain settled at its own
/// interrupt, and every acknowledged frame received whole.
fn one_way(
    cx: &mut Cx<'_>,
    (from, to): (&str, &str),
    first: u16,
    verified: Verified,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let sent = cx.device(from)?.call(
        Send {
            first,
            frames: FRAMES,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/sent"), &sent);
    keep(cx, to, &format!("{name}/received"), &received);
    let settled = settled(from, sent)?;
    let of_them = match verified {
        Verified::None => 0,
        Verified::Every | Verified::BehindARemoval => received.whole,
    };
    let doubted = match verified {
        Verified::None | Verified::Every => received.earlier_key == 0,
        Verified::BehindARemoval => received.whole > 0,
    };
    let heard = received.whole.saturating_add(received.earlier_key);
    check(
        settled.by_interrupt == FRAMES
            && settled.otherwise == 0
            && settled.ended_otherwise == 0
            // A frame whose acknowledgement was lost was received too.
            && (settled.acknowledged..=FRAMES).contains(&heard)
            // The air loses some, a deaf board all.
            && settled.acknowledged >= const { FRAMES / 2 }
            && received.verified == of_them
            && received.mismatched == 0
            && doubted
            && !received.needs_stop,
        format!("{name}: {from} sent {settled:?}, {to} received {received:?}"),
    )
}

/// Both ways, one after the other.
fn both_ways(cx: &mut Cx<'_>, first: u16, verified: Verified, name: &str) -> Result<(), Failure> {
    one_way(cx, (A, B), first, verified, name)?;
    one_way(cx, (B, A), first, verified, name)
}

fn bring_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx).map(drop)
}

fn each_way(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx)?;
    both_ways(cx, 0, Verified::None, "open")
}

fn sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let stations = afresh(cx)?;
    protect(cx, stations, Protection::Sealed(Key::First))?;
    both_ways(cx, 0, Verified::Every, "first-key")?;
    protect(cx, stations, Protection::Sealed(Key::Second))?;
    both_ways(cx, 0, Verified::BehindARemoval, "second-key")?;
    both_ways(cx, FRAMES, Verified::Every, "second-key-settled")?;
    protect(cx, stations, Protection::Open)?;
    both_ways(cx, 0, Verified::None, "open-again")
}

/// `a` sends under the first key while `b`'s key is changed to the second and back. A frame opened
/// by the key that is gone is never told as verified: the port counts it as an earlier key's.
/// Behind the changes the frames are whole again.
fn key_change(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let stations @ [a, _] = afresh(cx)?;
    protect(cx, stations, Protection::Sealed(Key::First))?;
    take(cx, B)?;
    let (mut total, mut first) = (Received::default(), 0_u16);
    let mut sends = Vec::new();
    for _ in 0..const { CHANGES / 10 } {
        let posted = cx.device(A)?.post(Send {
            first,
            frames: FRAMES,
        })?;
        first = first.saturating_add(FRAMES);
        for _ in 0..5 {
            for key in [Key::Second, Key::First] {
                listen(
                    cx,
                    B,
                    Listen {
                        peer: a,
                        protection: Protection::Sealed(key),
                    },
                )?;
            }
        }
        let sent = cx.device(A)?.wait(posted, STEP)?;
        sends.push(sent);
        let part = take(cx, B)?;
        total.whole = total.whole.saturating_add(part.whole);
        total.verified = total.verified.saturating_add(part.verified);
        total.mismatched = total.mismatched.saturating_add(part.mismatched);
        total.earlier_key = total.earlier_key.saturating_add(part.earlier_key);
        total.needs_stop |= part.needs_stop;
    }
    keep(cx, A, "key-change/sent", &sends);
    keep(cx, B, "key-change/received", &total);
    for sent in sends {
        let settled = settled(A, sent)?;
        check(
            settled.by_interrupt == FRAMES && settled.otherwise == 0,
            format!("key-change: a sent {settled:?}"),
        )?;
    }
    check(
        total.whole > 0 && total.verified == total.whole && !total.needs_stop,
        format!("key-change: b received {total:?}"),
    )?;
    one_way(cx, (A, B), first, Verified::Every, "after-the-changes")
}

/// A stop leaves both boards as their first start found them, and the second run is as the first:
/// in the open, though a key was there.
fn second_start(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let stations = afresh(cx)?;
    protect(cx, stations, Protection::Sealed(Key::First))?;
    both_ways(cx, 0, Verified::Every, "first-run")?;
    for role in [A, B] {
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
    meet(cx)?;
    both_ways(cx, 0, Verified::None, "second-run")
}
