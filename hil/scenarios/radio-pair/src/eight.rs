//! MEASURE: the session of `tasks/752`, request 8 (T, E, L, R, D and B of its page).

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Agreed, Agreement, AmpduAir, Burst, Bursted, Category, ChannelStays, Disturb,
    Everything, EverythingIs, Guard, HeAir, HeGuard, HtAir, Lane, Loser, PassThreshold, Passes,
    PassesSet, PhySearches, Priorities, QUEUE_REPEATS, QueueRan, QueueRun, Rate, Record,
    RtsThreshold, Searches, SetPasses, SingleAir, Spacing, Stream, StreamBss, StreamCipher,
    StreamPpdu, Streamed, Times, TimesAre, To, UnitTime, Width, Window, Windowed, Words, WordsAre,
};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{JAMMER, RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

fn told(table: &mut Table, line: serde_json::Value) {
    println!("{line}");
    table.push(line);
}

fn words(
    cx: &mut Cx<'_>,
    role: &str,
    writes: &[(u16, u32)],
    reads: &[u16],
) -> Result<Vec<u32>, Failure> {
    let request = Words {
        writes: writes.iter().copied().collect(),
        reads: reads.iter().copied().collect(),
    };
    match cx.device(role)?.call(request, STEP)? {
        WordsAre::Read(words) => Ok(words.to_vec()),
        other => Err(Failure::Fail(format!("{role}: words: {other:?}"))),
    }
}

fn pair(cx: &mut Cx<'_>) -> Result<[u8; 6], Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    Ok(receiver)
}

/// `send` under a window of `millis`: what it answered, the window, and its units' times.
fn under<R>(
    cx: &mut Cx<'_>,
    millis: u32,
    send: impl FnOnce(&mut Cx<'_>) -> Result<R, Failure>,
) -> Result<(R, Windowed, Vec<UnitTime>), Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis,
        record: Record::Counts,
    })?;
    std::thread::sleep(Duration::from_millis(100));
    let sent = send(cx)?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(millis))?;
    let mut times = Vec::new();
    for page in 0.. {
        match cx.device(RECEIVER)?.call(Times { page }, STEP)? {
            TimesAre::Page { units, .. } if units.is_empty() => break,
            TimesAre::Page { units, .. } => times.extend(units),
            other @ TimesAre::Refused(_) => {
                return Err(Failure::Fail(format!("times: {other:?}")));
            }
        }
    }
    Ok((sent, windowed, times))
}

fn burst(
    cx: &mut Cx<'_>,
    role: &str,
    (to, rate): (To, Rate),
    (frames, gap_micros): (u16, u32),
) -> Result<Bursted, Failure> {
    cx.device(role)?.call(
        Burst {
            to,
            frames,
            gap_micros,
            rate,
        },
        Duration::from_secs(40),
    )
}

const RATES_B: [Rate; 4] = [Rate::Dsss1M, Rate::Dsss2M, Rate::Cck5M5, Rate::Cck11M];
const LENGTHS: [u16; 3] = [100, 700, 1_500];

const fn stream(frames: u16, ppdu: StreamPpdu, threshold: RtsThreshold) -> Stream {
    Stream {
        frames,
        length: 1_500,
        start: 0,
        category: Category::BestEffort,
        cipher: StreamCipher::Open,
        ppdu,
        bss: StreamBss {
            color: 0,
            threshold,
        },
        disturb: Disturb::Nothing,
    }
}

const fn aggregates(rate: AmpduAir) -> StreamPpdu {
    StreamPpdu::Aggregates {
        window: 64,
        spacing: Spacing::NoRestriction,
        rate,
    }
}

const fn ht(mcs: u8) -> AmpduAir {
    AmpduAir::Ht(HtAir {
        mcs,
        guard: Guard::Long,
        width: Width::Mhz20,
    })
}

const HE: HeAir = HeAir {
    mcs: 4,
    guard: HeGuard::Ltf2xNs800,
};

fn agreement(cx: &mut Cx<'_>, request: Agreement) -> Result<(), Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        Agreed::Entry(_) => Ok(()),
        other @ Agreed::Refused(_) => Err(Failure::Fail(format!("agreement: {other:?}"))),
    }
}

/// T1 to T4.
pub(crate) fn times(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    let ofdm = [Rate::Ofdm6M];
    for rate in ofdm.iter().chain(&RATES_B) {
        for length in LENGTHS {
            let (sent, _, times) = under(cx, 900, |cx| {
                burst(
                    cx,
                    SENDER,
                    (To::Receiver { length: 100 }, Rate::Ofdm6M),
                    (1, 0),
                )?;
                burst(cx, SENDER, (To::Receiver { length }, *rate), (16, 1_500))
            })?;
            told(
                &mut table,
                serde_json::json!({ "row": "alone", "rate": rate, "length": length,
                    "sent": format!("{sent:?}"), "times": times }),
            );
        }
    }
    for rate in RATES_B {
        let ((), _, times) = under(cx, 1_500, |cx| {
            for _ in 0..12 {
                burst(
                    cx,
                    SENDER,
                    (To::Receiver { length: 300 }, Rate::Ofdm6M),
                    (1, 0),
                )?;
                burst(cx, SENDER, (To::Receiver { length: 900 }, rate), (3, 1_500))?;
            }
            Ok(())
        })?;
        told(
            &mut table,
            serde_json::json!({ "row": "by turns", "rate": rate, "times": times }),
        );
    }
    for (name, frames, rate) in [
        ("MCS 7", 128, ht(7)),
        ("MCS 0", 48, ht(0)),
        ("HE MCS 4", 96, AmpduAir::He(HE)),
    ] {
        agreement(
            cx,
            Agreement::Open {
                entry: 0,
                tid: 0,
                start: 0,
                window: 64,
            },
        )?;
        let (sent, _, times) = under(cx, 900, |cx| {
            let sent: Streamed = cx.device(SENDER)?.call(
                stream(frames, aggregates(rate), RtsThreshold::Off),
                within(2_000),
            )?;
            Ok(sent)
        })?;
        agreement(cx, Agreement::Close { entry: 0 })?;
        told(
            &mut table,
            serde_json::json!({ "row": "aggregates", "rate": name, "tally": sent.tally,
                "times": times }),
        );
    }
    keep(cx, RECEIVER, "times", &table);
    stop_receiver(cx)
}

/// T5: every frame of the channel, for ten windows.
pub(crate) fn crowd(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    match cx.device(RECEIVER)?.call(Everything, STEP)? {
        EverythingIs::Received => {}
        other @ EverythingIs::Refused(_) => return Err(Failure::Fail(format!("{other:?}"))),
    }
    for turn in 0..20 {
        let ((), window, times) = under(cx, 1_000, |_| Ok(()))?;
        let seen = match &window {
            Windowed::Counted { counts, .. } => counts.singles + counts.chains,
            other => return Err(Failure::Fail(format!("{other:?}"))),
        };
        println!("{turn}: {seen} units");
        table.push(serde_json::json!({ "turn": turn, "seen": seen, "times": times }));
    }
    keep(cx, RECEIVER, "crowd", &table);
    stop_receiver(cx)
}

const fn lane(queue: u8, aifsn: u8, backoff: u16) -> Lane {
    Lane {
        queue,
        aifsn,
        backoff,
    }
}

fn ran(cx: &mut Cx<'_>, run: QueueRun) -> Result<QueueRan, Failure> {
    let longest =
        u64::from(run.repeats) * (u64::from(run.lifetime_tu) * 2_048 + 60_000) / 1_000 + 5_000;
    cx.device(SENDER)?.call(run, Duration::from_millis(longest))
}

/// E: two queues whose waits end in one slot.
pub(crate) fn slots(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    for (one, other) in [(1, 0), (3, 0), (4, 3)] {
        for (first, second) in [
            ((2, 0), (2, 0)),
            ((2, 3), (2, 3)),
            ((2, 15), (2, 15)),
            ((2, 3), (3, 2)),
            ((3, 2), (2, 3)),
        ] {
            let run = QueueRun {
                lane: lane(one, first.0, first.1),
                against: Some(lane(other, second.0, second.1)),
                repeats: QUEUE_REPEATS,
                lifetime_tu: 40,
                channel: ChannelStays::Free,
                loser: Loser::Stopped,
                priorities: [Priorities::ONE; 2],
            };
            let ended = ran(cx, run)?;
            told(
                &mut table,
                serde_json::json!({ "run": run, "ended": ended }),
            );
            if !matches!(ended, QueueRan::Ran { hung: None, .. }) {
                fresh_sender(cx, None)?;
            }
        }
    }
    keep(cx, SENDER, "slots", &table);
    stop_receiver(cx)
}

/// E, once more: the queue that lost its slot is not stopped.
pub(crate) fn left(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    for loser in [Loser::Left, Loser::Acknowledged, Loser::Stopped] {
        for (one, other) in [(1, 0), (3, 0), (3, 2), (4, 3)] {
            for (lifetime_tu, repeats) in [(16, 100), (100, 30)] {
                let run = QueueRun {
                    lane: lane(one, 2, 3),
                    against: Some(lane(other, 2, 3)),
                    repeats,
                    lifetime_tu,
                    channel: ChannelStays::Free,
                    loser,
                    priorities: [Priorities::ONE; 2],
                };
                // What the receiver has of either queue: whether the loser went on the air later.
                let posted = cx.device(RECEIVER)?.post(Window {
                    millis: 12_000,
                    record: Record::Counts,
                })?;
                std::thread::sleep(Duration::from_millis(200));
                let ended = ran(cx, run)?;
                let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(12_000))?;
                let group = match &windowed {
                    Windowed::Counted { counts, .. } => counts.group,
                    _ => 0,
                };
                told(
                    &mut table,
                    serde_json::json!({ "run": run, "ended": ended, "heard": group }),
                );
                if !matches!(ended, QueueRan::Ran { hung: None, .. }) {
                    fresh_sender(cx, None)?;
                }
            }
        }
    }
    keep(cx, SENDER, "left", &table);
    stop_receiver(cx)
}

/// E, once more: two queues in one slot whose priorities differ. Is it the number that decides?
pub(crate) fn priorities(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    let of = |scheduler, packet| Priorities { scheduler, packet };
    for (one, other) in [(1, 0), (3, 0), (4, 3)] {
        for priorities in [
            [of(1, 1), of(1, 1)],
            [of(9, 9), of(1, 1)],
            [of(9, 1), of(1, 1)],
            [of(1, 9), of(1, 1)],
            [of(1, 1), of(9, 9)],
        ] {
            let run = QueueRun {
                lane: lane(one, 2, 3),
                against: Some(lane(other, 2, 3)),
                repeats: QUEUE_REPEATS,
                lifetime_tu: 40,
                channel: ChannelStays::Free,
                loser: Loser::Stopped,
                priorities,
            };
            let ended = ran(cx, run)?;
            told(
                &mut table,
                serde_json::json!({ "run": run, "ended": ended }),
            );
            if !matches!(ended, QueueRan::Ran { hung: None, .. }) {
                fresh_sender(cx, None)?;
            }
        }
    }
    keep(cx, SENDER, "priorities", &table);
    stop_receiver(cx)
}

const LIFETIMES: [(u16, u8); 3] = [(16, 60), (100, 30), (500, 10)];

/// L1: a chain on a channel that stays held.
pub(crate) fn held(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    for queue in [0, 3] {
        for (lifetime_tu, repeats) in LIFETIMES {
            let run = QueueRun {
                lane: lane(queue, 2, 3),
                against: None,
                repeats,
                lifetime_tu,
                channel: ChannelStays::Held,
                loser: Loser::Stopped,
                priorities: [Priorities::ONE; 2],
            };
            let ended = ran(cx, run)?;
            told(
                &mut table,
                serde_json::json!({ "run": run, "ended": ended }),
            );
        }
    }
    keep(cx, SENDER, "held", &table);
    stop_receiver(cx)
}

/// L2 and L3: a chain on a channel that a third board fills.
pub(crate) fn jammed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let receiver = pair(cx)?;
    let device = cx.device(JAMMER)?;
    device.reset()?;
    let up = device.call(service::BringUp, crate::BRING_UP)?;
    let service::BroughtUp::Up { .. } = up else {
        return Err(Failure::Fail(format!("jammer: {up:?}")));
    };
    let aimed = device.call(service::Target { receiver }, STEP)?;
    if aimed != service::Targeted::Targeted {
        return Err(Failure::Fail(format!("jammer: {aimed:?}")));
    }
    for (rate, frame_micros) in [(Rate::Ofdm6M, 2_100_u32), (Rate::Dsss1M, 12_400)] {
        for (name, contends) in [("voice", (2, 3)), ("background", (7, 15))] {
            for (lifetime_tu, repeats) in LIFETIMES {
                let run = QueueRun {
                    lane: lane(0, contends.0, contends.1),
                    against: None,
                    repeats,
                    lifetime_tu,
                    channel: ChannelStays::Free,
                    loser: Loser::Stopped,
                    priorities: [Priorities::ONE; 2],
                };
                // As long as the run takes if no chain goes.
                let micros = u32::from(repeats) * (u32::from(lifetime_tu) * 1_024 + 45_000);
                let frames = u16::try_from(micros / frame_micros).unwrap_or(u16::MAX);
                let posted = cx.device(JAMMER)?.post(Burst {
                    to: To::ProbeRequest { length: 1_500 },
                    frames,
                    gap_micros: 0,
                    rate,
                })?;
                std::thread::sleep(Duration::from_millis(50));
                let began = std::time::Instant::now();
                let ended = ran(cx, run)?;
                let took = began.elapsed().as_millis();
                let jam: Bursted = cx.device(JAMMER)?.wait(
                    posted,
                    Duration::from_micros(u64::from(micros) * 2 + 9_000_000),
                )?;
                told(
                    &mut table,
                    serde_json::json!({ "jam": rate, "contends": name, "run": run,
                        "ended": ended, "took_ms": took,
                        "jammer": format!("{jam:?}").chars().take(90).collect::<String>() }),
                );
                if !matches!(ended, QueueRan::Ran { hung: None, .. }) {
                    fresh_sender(cx, None)?;
                }
            }
        }
    }
    keep(cx, SENDER, "jammed", &table);
    stop_receiver(cx)
}

const TX_RTS: u16 = 0xe08;
const TX_CTS: u16 = 0xe0c;

/// R: the RTS of a chain that nobody answers, and of one that the receiver does.
pub(crate) fn asked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let receiver = pair(cx)?;
    let nobody = [0x02, 0, 0, 0, 0, 0x77];
    for (name, to) in [("receiver", receiver), ("nobody", nobody)] {
        target(cx, to)?;
        for (kind, ppdu) in [
            (
                "singles",
                StreamPpdu::Singles {
                    rate: SingleAir::He(HE),
                },
            ),
            ("aggregates", aggregates(AmpduAir::He(HE))),
        ] {
            for threshold in [RtsThreshold::Every, RtsThreshold::Off] {
                let before = words(cx, SENDER, &[], &[TX_RTS, TX_CTS])?;
                agreement(
                    cx,
                    Agreement::Open {
                        entry: 0,
                        tid: 0,
                        start: 0,
                        window: 64,
                    },
                )?;
                let (sent, _, _) = under(cx, 1_500, |cx| {
                    let sent: Streamed = cx
                        .device(SENDER)?
                        .call(stream(40, ppdu, threshold), Duration::from_secs(30))?;
                    Ok(sent)
                })?;
                agreement(cx, Agreement::Close { entry: 0 })?;
                let after = words(cx, SENDER, &[], &[TX_RTS, TX_CTS])?;
                told(
                    &mut table,
                    serde_json::json!({ "to": name, "kind": kind,
                        "threshold": format!("{threshold:?}"), "ended": sent.ended,
                        "tally": sent.tally,
                        "rts": after[0].wrapping_sub(before[0]),
                        "cts": after[1].wrapping_sub(before[1]) }),
                );
            }
        }
    }
    keep(cx, SENDER, "asked", &table);
    stop_receiver(cx)
}

/// D: forced recalibrations, the searches read after each short window, quiet and under frames.
pub(crate) fn searched(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    let set =
        |cx: &mut Cx<'_>, passes| match cx.device(RECEIVER)?.call(SetPasses { passes }, STEP)? {
            PassesSet::Set(tally) => Ok(tally),
            other @ PassesSet::Refused(_) => Err(Failure::Fail(format!("passes: {other:?}"))),
        };
    let read = |cx: &mut Cx<'_>| -> Result<Searches, Failure> {
        cx.device(RECEIVER)?.call(PhySearches, STEP)
    };
    told(&mut table, serde_json::json!({ "registration": read(cx)? }));
    for sends in [false, true, false, true] {
        for turn in 0..15 {
            set(
                cx,
                Passes::Every {
                    millis: 100,
                    threshold: PassThreshold::Zero,
                },
            )?;
            let (sent, _, _) = under(cx, 260, |cx| {
                if sends {
                    burst(
                        cx,
                        SENDER,
                        (To::Receiver { length: 100 }, Rate::Ofdm6M),
                        (1_200, 0),
                    )
                    .map(Some)
                } else {
                    Ok(None)
                }
            })?;
            let tally = set(cx, Passes::Vendor)?;
            told(
                &mut table,
                serde_json::json!({ "sends": sends, "turn": turn, "passes": tally.passes,
                    "searches": read(cx)?,
                    "sent": format!("{sent:?}").chars().take(60).collect::<String>() }),
            );
        }
    }
    keep(cx, RECEIVER, "searched", &table);
    stop_receiver(cx)
}

const RX_CONTROL: u16 = 0x080;
const RX_BASE: u16 = 0x084;
const RX_NEXT: u16 = 0x088;
const RX_LAST: u16 = 0x08c;
const UPPER: u16 = 0xc68;
const LOWER: u16 = 0xc6c;
/// A receive descriptor's octets, and the ring's descriptors.
const DESCRIPTOR: u32 = 12;
const RING: u32 = 16;

/// B: the walker's two limits drawn round a part of the ring.
pub(crate) fn limits(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    let reads = [RX_CONTROL, RX_BASE, RX_NEXT, RX_LAST, UPPER, LOWER];
    let first = words(cx, RECEIVER, &[], &reads)?;
    told(&mut table, serde_json::json!({ "at rest": first }));
    let low = first[1] & 0xf_ffff;
    let (upper, lower) = (first[4], first[5]);
    // The buffers lie behind the descriptors, thirty-two of 256 octets (`.dma.bss` of the image).
    let buffers = low + DESCRIPTOR * RING;
    let end = buffers + 32 * 256;
    for (name, last, begins) in [
        ("as started", upper, lower),
        ("the image's DMA memory alone", end - 1, low),
        ("as started 2", upper, lower),
        ("without the last buffer", end - 257, low),
        ("as started 3", upper, lower),
        ("without its last octet", end - 2, low),
        ("as started 4", upper, lower),
        (
            "without the first descriptor's first octet",
            end - 1,
            low + 1,
        ),
        ("as started 5", upper, lower),
        ("the buffers without the descriptors", end - 1, buffers),
        ("as started 6", upper, lower),
        ("half of the buffers", buffers + 16 * 256 - 1, low),
        ("as started at the end", upper, lower),
    ] {
        let mut lines = Vec::new();
        // The limits written, and the doorbell for a walker that stands.
        let control = words(cx, RECEIVER, &[], &[RX_CONTROL])?[0];
        words(
            cx,
            RECEIVER,
            &[(UPPER, last), (LOWER, begins), (RX_CONTROL, control | 1)],
            &[],
        )?;
        for _ in 0..3 {
            let (sent, window, times) = under(cx, 700, |cx| {
                burst(
                    cx,
                    SENDER,
                    (To::Receiver { length: 100 }, Rate::Ofdm6M),
                    (40, 2_000),
                )
            })?;
            let counts = match &window {
                Windowed::Counted { counts, .. } => {
                    serde_json::json!({ "patterns": counts.patterns, "singles": counts.singles,
                        "indications": counts.indications })
                }
                other => serde_json::json!(format!("{other:?}")),
            };
            lines.push(serde_json::json!({
                "sent": format!("{sent:?}").chars().take(90).collect::<String>(),
                "window": counts, "times": times.len(),
                "words": words(cx, RECEIVER, &[], &reads)?,
            }));
        }
        told(
            &mut table,
            serde_json::json!({ "row": name, "upper": last, "lower": begins, "turns": lines }),
        );
    }
    keep(cx, RECEIVER, "limits", &table);
    stop_receiver(cx)
}

/// B, once more: where in a buffer the upper limit is asked, and longer frames under the limits of
/// the image's DMA memory.
pub(crate) fn edges(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const BUFFER: u32 = 256;
    let mut table = Table::new();
    pair(cx)?;
    let first = words(cx, RECEIVER, &[], &[RX_BASE, UPPER, LOWER])?;
    let low = first[0] & 0xf_ffff;
    let buffers = low + DESCRIPTOR * RING;
    let end = buffers + 32 * BUFFER;
    let set = |cx: &mut Cx<'_>, last: u32, begins: u32| -> Result<(), Failure> {
        let control = words(cx, RECEIVER, &[], &[RX_CONTROL])?[0];
        words(
            cx,
            RECEIVER,
            &[(UPPER, last), (LOWER, begins), (RX_CONTROL, control | 1)],
            &[],
        )?;
        Ok(())
    };
    // The frames of eighty that come with this last offset.
    let come = |cx: &mut Cx<'_>, last: u32, length: u16| -> Result<u16, Failure> {
        set(cx, last, low)?;
        let (sent, _, _) = under(cx, 500, |cx| {
            burst(
                cx,
                SENDER,
                (To::Receiver { length }, Rate::Ofdm6M),
                (80, 1_500),
            )
        })?;
        set(cx, first[1], first[2])?;
        let (_, _, _) = under(cx, 200, |_| Ok(()))?;
        match sent {
            Bursted::Sent { acknowledged, .. } => Ok(acknowledged),
            other => Err(Failure::Fail(format!("{other:?}"))),
        }
    };
    let mut highest = None;
    for whole in (1..=32).rev() {
        let came = come(cx, buffers + whole * BUFFER - 1, 100)?;
        told(
            &mut table,
            serde_json::json!({ "whole buffers": whole, "acknowledged": came }),
        );
        // A frame or two are the air's; past the limit the ring stands and nothing more comes.
        if came < 60 {
            highest = Some(whole);
            break;
        }
    }
    if let Some(whole) = highest {
        // The buffer behind `whole` others is one of the ring's.
        let begins = buffers + whole * BUFFER;
        for length in [100, 180] {
            for within in [
                0, 1, 63, 64, 160, 164, 168, 172, 240, 244, 248, 252, 254, 255,
            ] {
                let came = come(cx, begins + within, length)?;
                told(
                    &mut table,
                    serde_json::json!({ "octets": length, "last offset in the buffer": within,
                        "acknowledged": came }),
                );
            }
        }
    }
    set(cx, end - 1, low)?;
    for length in [300, 1_500] {
        let (sent, window, _) = under(cx, 1_000, |cx| {
            burst(
                cx,
                SENDER,
                (To::Receiver { length }, Rate::Ofdm24M),
                (200, 1_000),
            )
        })?;
        let patterns = match &window {
            Windowed::Counted { counts, .. } => counts.patterns,
            _ => 0,
        };
        told(
            &mut table,
            serde_json::json!({ "tight, octets": length, "patterns": patterns,
                "sent": format!("{sent:?}").chars().take(70).collect::<String>() }),
        );
    }
    agreement(
        cx,
        Agreement::Open {
            entry: 0,
            tid: 0,
            start: 0,
            window: 64,
        },
    )?;
    let (sent, window, _) = under(cx, 1_500, |cx| {
        let sent: Streamed = cx.device(SENDER)?.call(
            stream(400, aggregates(ht(7)), RtsThreshold::Off),
            within(4_000),
        )?;
        Ok(sent)
    })?;
    agreement(cx, Agreement::Close { entry: 0 })?;
    let came = match &window {
        Windowed::Counted { stream, .. } => Some(*stream),
        _ => None,
    };
    told(
        &mut table,
        serde_json::json!({ "tight, A-MPDUs": sent.tally, "came": came,
            "words": words(cx, RECEIVER, &[], &[UPPER, LOWER])? }),
    );
    set(cx, first[1], first[2])?;
    keep(cx, RECEIVER, "edges", &table);
    stop_receiver(cx)
}
