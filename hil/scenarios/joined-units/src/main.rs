//! MEASURE (tasks/757/7): units over several buffers, sent by the case-c sender to the port's probe, whose
//! network reads at once or late. Never merged.
#![forbid(unsafe_code)]

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Role, Scenario, check};
use oer_hil_services_radio_pair::{
    self as pair, JoinedKind, JoinedSent, SendJoined, SenderRequest,
};
use oer_hil_services_wifi_port::{self as port, Interface, Key, Protection, Request, Traffic};
use oer_protocols_host_link_wire::Service as _;

const SENDER: &str = "sender";
const DUT: &str = "dut";
const CLIENT: &str = "client";
const ROLES: &[Role] = &[
    Role::new(SENDER, "esp32s31-case-c-sender", &[SenderRequest::KEYS]),
    Role::new(DUT, "esp32s31-port", &[Request::KEYS]),
    Role::new(CLIENT, "esp32s31-port", &[Request::KEYS]),
];
const SCENARIO: Scenario = Scenario::with_roles("joined-units", ROLES).using_air_exclusively();
const STATION: [Case; 1] = [Case {
    name: "short-frames",
    run: short,
}];
#[allow(dead_code)]
const OLD: [Case; 3] = [
    Case {
        name: "open",
        run: open,
    },
    Case {
        name: "sealed",
        run: sealed,
    },
    Case {
        name: "a-long-frame-of-the-controllers",
        run: long_frame,
    },
];
const BOTH: [Case; 1] = [Case {
    name: "beside-another-interface",
    run: beside,
}];
const UP: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_secs(20);
/// The MSDUs of a unit and each one's payload: over two buffers, and over three.
const SHAPES: [(u8, u16); 8] = [
    (2, 1_500),
    (5, 500),
    (10, 240),
    (40, 42),
    (3, 1_254),
    (5, 744),
    (10, 360),
    (40, 72),
];
const LATE: [u32; 4] = [0, 5_000, 15_000, 30_000];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(
        &SCENARIO,
        &[
            Group::for_role(DUT, &[], &STATION),
            Group::for_role(DUT, &["both"], &BOTH),
        ],
    )
}

fn fail<T>(what: String) -> Result<T, Failure> {
    Err(Failure::Fail(what))
}

/// What the sender counts on.
#[derive(Default)]
struct Next {
    sequence: u16,
    packet: u64,
}

fn up(cx: &mut Cx<'_>, role: &str) -> Result<([u8; 6], [u8; 6]), Failure> {
    cx.device(role)?.reset()?;
    match cx.device(role)?.call(port::BringUp {}, UP)? {
        port::BroughtUp::Up {
            station,
            access_point,
            ..
        } => Ok((station, access_point)),
        other => fail(format!("{role}: {other:?}")),
    }
}

fn join(
    cx: &mut Cx<'_>,
    role: &str,
    at: u8,
    peer: [u8; 6],
    protection: Protection,
) -> Result<(), Failure> {
    let asked = port::Join {
        at,
        peer,
        protection,
        traffic: Traffic::Qos,
    };
    match cx.device(role)?.call(asked, STEP)? {
        port::Joined::Joined => Ok(()),
        other => fail(format!("{role}: join: {other:?}")),
    }
}

/// The sender and the board under test, met; the latter's addresses.
fn meet(cx: &mut Cx<'_>, protection: Protection) -> Result<([u8; 6], [u8; 6]), Failure> {
    let own = up(cx, DUT)?;
    cx.device(SENDER)?.reset()?;
    let peer = match cx.device(SENDER)?.call(pair::BringUp, UP)? {
        pair::BroughtUp::Up { station, .. } => station,
        other => return fail(format!("sender: {other:?}")),
    };
    cx.device(SENDER)?
        .call(pair::Target { receiver: own.0 }, STEP)?;
    join(cx, DUT, 0, peer, protection)?;
    Ok(own)
}

fn take(cx: &mut Cx<'_>) -> Result<port::Received, Failure> {
    match cx.device(DUT)?.call(port::Take {}, STEP)? {
        port::Taken::Taken(received) => Ok(received),
        other => fail(format!("take: {other:?}")),
    }
}

fn reads(cx: &mut Cx<'_>, every_micros: u32) -> Result<(), Failure> {
    match cx.device(DUT)?.call(
        port::ReadLate {
            of: Interface::Station,
            every_micros,
        },
        STEP,
    )? {
        port::ReadsLate::So => Ok(()),
        other => fail(format!("{other:?}")),
    }
}

/// `units` of a shape: what the sender says of them.
fn send(
    cx: &mut Cx<'_>,
    next: &mut Next,
    sealed: bool,
    (msdus, payload): (u8, u16),
    (units, first): (u16, u16),
) -> Result<(u16, u16, u16), Failure> {
    let asked = SendJoined {
        kind: JoinedKind::Data,
        units,
        msdus,
        payload,
        first,
        sequence: next.sequence,
        sealed_from: sealed.then_some(next.packet + 1),
    };
    next.sequence = (next.sequence + units) % 4_096;
    next.packet += u64::from(units);
    match cx.device(SENDER)?.call(asked, STEP)? {
        JoinedSent::Sent {
            acknowledged,
            retried,
            octets,
        } => Ok((acknowledged, retried, octets)),
        other => fail(format!("sender: {other:?}")),
    }
}

fn rows(cx: &mut Cx<'_>, protection: Protection) -> Result<(), Failure> {
    let sealed = protection != Protection::Open;
    meet(cx, protection)?;
    let mut next = Next::default();
    let mut bad = Vec::new();
    for every in LATE {
        for (msdus, payload) in SHAPES {
            for (kind, calls, units) in [("alone", 12_u16, 1_u16), ("behind", 1, 12)] {
                reads(cx, every)?;
                let before = take(cx)?.units;
                let (mut acknowledged, mut retried, mut octets) = (0, 0, 0);
                for call in 0..calls {
                    let first = call * units * u16::from(msdus);
                    let sent = send(cx, &mut next, sealed, (msdus, payload), (units, first))?;
                    acknowledged += sent.0;
                    retried += sent.1;
                    octets = sent.2;
                    if calls > 1 {
                        std::thread::sleep(Duration::from_millis(u64::from(every / 1_000) + 25));
                    }
                }
                std::thread::sleep(Duration::from_millis(u64::from(every / 1_000) * 3 + 400));
                let received = take(cx)?;
                let (of, now) = (received.from[0], received.units);
                let lost =
                    u32::from(now.late - before.late) + u32::from(now.no_place - before.no_place);
                let all = u32::from(calls * units) * u32::from(msdus);
                let row = format!(
                    "{msdus:2} x {payload:4} ({octets} octets) {kind:6} read {every:5} us: came {} of {all}, lost {lost}, refused {}, behind {}, wrong {}; units acknowledged {acknowledged}, retried {retried}; lent {} copied {}; joined 2: {} 3: {} lent {}; in parts {} lost of them {}; join {} cycles; gave way {}",
                    of.whole,
                    received.refused,
                    of.behind,
                    of.mismatched,
                    received.lent,
                    received.copied,
                    now.joined_two - before.joined_two,
                    now.joined_three - before.joined_three,
                    now.joined_lent - before.joined_lent,
                    now.in_parts - before.in_parts,
                    now.in_parts_lost - before.in_parts_lost,
                    now.join_cycles,
                    now.gave_way - before.gave_way,
                );
                println!("{row}");
                cx.measure(
                    format!("{msdus}x{payload}-{kind}-{every}"),
                    serde_json::Value::String(row.clone()),
                );
                let whole = u32::from(of.whole) + lost == all;
                if !whole
                    || of.behind != 0
                    || of.mismatched != 0
                    || acknowledged != calls * units
                    || (every == 0 && lost != 0)
                {
                    bad.push(row);
                }
            }
        }
    }
    check(
        bad.is_empty(),
        format!("each MSDU came once and in its order, or was counted: {bad:#?}"),
    )
}

fn open(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(cx, Protection::Open)
}
fn sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(cx, Protection::Sealed(Key::First))
}

fn long_frame(cx: &mut Cx<'_>) -> Result<(), Failure> {
    meet(cx, Protection::Open)?;
    for octets in [1_500_u16, 2_000, 3_000] {
        let _before = take(cx)?;
        let asked = SendJoined {
            kind: JoinedKind::ProbeResponse,
            units: 1,
            msdus: 0,
            payload: octets,
            first: 0,
            sequence: octets,
            sealed_from: None,
        };
        let sent = cx.device(SENDER)?.call(asked, STEP)?;
        std::thread::sleep(Duration::from_millis(50));
        let heard = take(cx)?.units.longest_heard;
        // As the sender writes it.
        let mut sum: u32 = 100
            + 1
            + pair::JOINED_SSID.len() as u32
            + pair::JOINED_SSID.iter().map(|o| u32::from(*o)).sum::<u32>();
        let mut at = 24 + 12 + 2 + pair::JOINED_SSID.len();
        while usize::from(octets) - at > 6 {
            let body = (usize::from(octets) - at - 2).min(255);
            sum += 221 + body as u32 + (0..body as u32).sum::<u32>();
            at += body + 2;
        }
        println!("probe response of {at}: {sent:?}, heard {heard:?}, expected sum {sum}");
        cx.measure(
            format!("probe-response-{octets}"),
            serde_json::Value::String(format!("{sent:?} {heard:?} {at} {sum}")),
        );
        check(
            usize::from(heard.0) == at && heard.1 == sum,
            format!("read whole: {heard:?}, sent {at} {sum}"),
        )?;
    }
    Ok(())
}

fn beside(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let own = meet(cx, Protection::Open)?;
    let client = up(cx, CLIENT)?;
    join(cx, DUT, 1, client.0, Protection::Open)?;
    join(cx, CLIENT, 0, own.1, Protection::Open)?;
    let mut next = Next::default();
    let mut bad = Vec::new();
    for every in [15_000; 30].into_iter().chain([0; 30]) {
        reads(cx, every)?;
        let began = std::time::Instant::now();
        let mut calls = Vec::new();
        let before = take(cx)?.units;
        let posted = cx.device(CLIENT)?.post(port::Send {
            to: 0,
            first: 0,
            frames: 200,
            pace: port::Pace::Every { micros: 2_000 },
            category: port::Category::BestEffort,
        })?;
        let mut acknowledged = 0;
        for call in 0..6 {
            let sent = send(cx, &mut next, false, (10, 360), (6, call * 60))?;
            acknowledged += sent.0;
            calls.push((sent.1, began.elapsed().as_millis()));
        }
        let sent = cx.device(CLIENT)?.wait(posted, STEP)?;
        let client_ms = began.elapsed().as_millis();
        std::thread::sleep(Duration::from_millis(150));
        let received = take(cx)?;
        let now = received.units;
        let lost = now.late - before.late + now.no_place - before.no_place;
        let row = format!(
            "read {every}: calls (retried, by ms) {calls:?}, client done by {client_ms} ms: units acknowledged {acknowledged}, came {:?}, lost {lost}, in parts {}, gave way {}; the client sent {sent:?}, came {:?}",
            received.from[0],
            now.in_parts - before.in_parts,
            now.gave_way - before.gave_way,
            received.from[1]
        );
        println!("{row}");
        cx.measure(
            format!("beside-{every}"),
            serde_json::Value::String(row.clone()),
        );
        let whole = matches!(&sent, port::Sent::Sent(settled) if settled.unanswered <= 2 && received.from[1].whole >= 198 && received.from[1].whole >= settled.acknowledged);
        if !(whole
            && received.from[1].behind == 0
            && received.from[1].mismatched == 0
            && received.from[0].whole + lost == 360)
        {
            bad.push(row);
        }
    }
    check(bad.is_empty(), format!("{bad:#?}"))
}

/// How the busy counter of a station that is silent grows, with short frames on the air and without.
fn short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    meet(cx, Protection::Open)?;
    for row in 0..18 {
        // Octets without the FCS at 24 Mb/s: 28 us, 68 us; none.
        let payload = [16_u16, 0, 134][row % 3];
        let posted = if payload == 0 {
            None
        } else {
            let asked = SendJoined {
                kind: JoinedKind::Rts,
                units: 3_000,
                msdus: 0,
                payload,
                first: 0,
                sequence: 0,
                sealed_from: None,
            };
            Some(cx.device(SENDER)?.post(asked)?)
        };
        std::thread::sleep(Duration::from_millis(30));
        let began = std::time::Instant::now();
        let port::ChannelWatched::Watched(windows) = cx
            .device(DUT)?
            .call(port::WatchChannel { micros: 200_000 }, STEP)?
        else {
            return fail("not watched".into());
        };
        let watched = began.elapsed().as_millis();
        let sent = match posted {
            Some(posted) => Some(cx.device(SENDER)?.wait(posted, STEP)?),
            None => None,
        };
        let bursts: Vec<(usize, u32, u32)> = windows
            .iter()
            .enumerate()
            .filter(|(_, window)| window.lasted != 0)
            .map(|(at, window)| (at * 8, window.lasted, window.busy / window.lasted))
            .collect();
        println!(
            "short {payload}: (from us, bursts, mean us) {bursts:?}, watched {watched} ms, all sent by {} ms: {sent:?}",
            began.elapsed().as_millis()
        );
    }
    Ok(())
}
