//! MEASURE (768/1): the eight transmit queues, each asked the same.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Bank, BankEnds, Clears, Of, Rate, Record, Replay, Replayed, Stamp, Stamped, Stamps, Template,
    TemplateSent, Window, Windowed,
};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::second::{told, words};
use crate::{RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

/// The queue on which the port sent: the one of 0 to 3 whose CONTROL names a descriptor, all four
/// zero before ([`fresh`]).
pub(crate) fn sent_on(cx: &mut Cx<'_>) -> Result<u8, Failure> {
    let at: Vec<u16> = (0..4).map(|queue| control(queue) + 12).collect();
    let now = read(cx, &at)?;
    let sent: Vec<u8> = (0..4_u8)
        .zip(&now)
        .filter(|(_, now)| **now & 0xf_ffff != 0)
        .map(|(queue, _)| queue)
        .collect();
    match sent.as_slice() {
        [one] => Ok(*one),
        other => Err(Failure::Fail(format!(
            "queues {other:?} sent: {:?}",
            hex(&now)
        ))),
    }
}

/// No queue of 0 to 3 names a descriptor: before a template.
fn fresh(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let writes: Vec<_> = (0..4)
        .map(|queue| (Of::Mac, control(queue) + 12, 0))
        .collect();
    words(cx, &writes, &[]).map(drop)
}

fn hex(words: &[u32]) -> Vec<String> {
    words.iter().map(|word| format!("{word:08x}")).collect()
}

fn control(queue: u8) -> u16 {
    0xd64 - 16 * u16::from(queue)
}

fn vector(queue: u8) -> u16 {
    0x14d8 - 124 * u16::from(queue)
}

/// The 35 words of `queue`'s bank, by their offsets in it.
fn bank(queue: u8) -> Vec<u16> {
    (0..4)
        .map(|word| control(queue) + 4 * word)
        .chain((0..31).map(|word| vector(queue) + 4 * word))
        .collect()
}

fn read(cx: &mut Cx<'_>, at: &[u16]) -> Result<Vec<u32>, Failure> {
    let mut read = Vec::new();
    for some in at.chunks(16) {
        let reads: Vec<_> = some.iter().map(|at| (Of::Mac, *at)).collect();
        read.extend(words(cx, &[], &reads)?);
    }
    Ok(read)
}

/// `values` written into `at`, eight at a time, and what each word is then.
fn written(cx: &mut Cx<'_>, at: &[u16], values: &[u32]) -> Result<Vec<u32>, Failure> {
    let mut read = Vec::new();
    for (at, values) in at.chunks(8).zip(values.chunks(8)) {
        let writes: Vec<_> = at
            .iter()
            .zip(values)
            .map(|(at, value)| (Of::Mac, *at, *value))
            .collect();
        let reads: Vec<_> = at.iter().map(|at| (Of::Mac, *at)).collect();
        read.extend(words(cx, &writes, &reads)?);
    }
    Ok(read)
}

/// Every word of every bank: what it holds behind the start, and which bits keep a one and a zero.
fn banks(cx: &mut Cx<'_>, table: &mut Table) -> Result<(), Failure> {
    for queue in 0..8 {
        let at = bank(queue);
        let found = read(cx, &at)?;
        // Never VALID or ENABLE, the fourth word's.
        let ones: Vec<u32> = (0..at.len())
            .map(|word| if word == 3 { 0x3fff_ffff } else { u32::MAX })
            .collect();
        let kept_ones = written(cx, &at, &ones)?;
        let kept_zeros = written(cx, &at, &vec![0; at.len()])?;
        let back = written(cx, &at, &found)?;
        told(
            table,
            serde_json::json!({
                "bank": queue, "found": hex(&found), "ones": hex(&kept_ones),
                "zeros": hex(&kept_zeros), "back": hex(&back),
            }),
        );
    }
    Ok(())
}

pub(crate) fn template(
    cx: &mut Cx<'_>,
    octets: &[u8],
    answered: bool,
    rate: Rate,
) -> Result<String, Failure> {
    fresh(cx)?;
    let request = Template {
        octets: octets.iter().copied().collect(),
        answered,
        rate,
    };
    match cx.device(SENDER)?.call(request, STEP)? {
        TemplateSent::Ended(end) => Ok(format!("{end:?}")),
        other => Err(Failure::Fail(format!("template: {other:?}"))),
    }
}

pub(crate) const PLAIN: Replay = Replay {
    from: 0,
    to: Bank {
        queue: 0,
        aifsn: 2,
        backoff: 3,
    },
    against: None,
    repeats: 100,
    gap_micros: 0,
    lifetime_tu: 40,
    held: false,
    interface: None,
    plcp1: (0, 0),
    power: (0, 0),
    protection: (0, 0),
    clears: Clears::Before,
    keys: false,
    start_tsfs: false,
};

pub(crate) fn on(queue: u8) -> Bank {
    Bank { queue, ..PLAIN.to }
}

pub(crate) fn replay(cx: &mut Cx<'_>, request: Replay) -> Result<(BankEnds, BankEnds), Failure> {
    match cx.device(SENDER)?.call(request, within(10_000))? {
        Replayed::Ran { to, against } => Ok((to, against)),
        other => Err(Failure::Fail(format!("replay: {other:?}"))),
    }
}

/// The ends in one line: what is zero is left out.
pub(crate) fn ends(of: &BankEnds) -> serde_json::Value {
    serde_json::json!({
        "completed": of.completed, "collided": of.collided, "timed out": of.timed_out,
        "silent": of.silent, "causes": of.causes, "statuses": of.statuses,
        "last": hex(&of.last), "micros": of.micros, "first": of.first,
        "others": format!("{:x}", of.others),
    })
}

/// `request` through a window of the receiver's, and what the window kept of the sender's Beacons.
fn stamped(cx: &mut Cx<'_>, request: Replay) -> Result<(BankEnds, u16, Vec<Stamp>), Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: 400,
        record: Record::Counts,
    })?;
    std::thread::sleep(std::time::Duration::from_millis(60));
    let (to, _) = replay(cx, request)?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
    if !matches!(windowed, Windowed::Counted { .. }) {
        return Err(Failure::Fail(format!("window: {windowed:?}")));
    }
    let (mut stamps, mut all) = (Vec::new(), 0);
    for page in 0..2 {
        match cx.device(RECEIVER)?.call(Stamps { page }, STEP)? {
            Stamped::Page { seen, stamps: some } => {
                all = seen;
                stamps.extend(some);
            }
            other @ Stamped::Refused(_) => {
                return Err(Failure::Fail(format!("stamps: {other:?}")));
            }
        }
    }
    Ok((to, all, stamps))
}

const WRITTEN: [u8; 8] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x08];

/// A Beacon or a Probe Response of 100 octets, with a Timestamp of its own.
pub(crate) fn beacon(kind: u8, to: [u8; 6], from: [u8; 6]) -> Vec<u8> {
    let mut frame = vec![kind, 0, 0, 0];
    frame.extend(to);
    frame.extend(from);
    frame.extend(from);
    frame.extend([0x30, 0x12]);
    frame.extend(WRITTEN);
    // 100 TU, an ESS, the SSID "768", one rate and a vendor's element to the end.
    frame.extend([100, 0, 1, 0, 0, 3, b'7', b'6', b'8', 1, 1, 0x8c]);
    frame.extend([221, 54]);
    frame.resize(100, 0x5a);
    frame
}

fn beacons(
    cx: &mut Cx<'_>,
    table: &mut Table,
    (sender, receiver): ([u8; 6], [u8; 6]),
) -> Result<(), Failure> {
    let rows = [
        (
            "beacon at 6M",
            beacon(0x80, [0xff; 6], sender),
            false,
            Rate::Ofdm6M,
            1,
        ),
        (
            "beacon at 1M",
            beacon(0x80, [0xff; 6], sender),
            false,
            Rate::Dsss1M,
            1,
        ),
        (
            "probe response at 6M",
            beacon(0x50, receiver, sender),
            true,
            Rate::Ofdm6M,
            1,
        ),
        (
            "beacon at 6M, station's",
            beacon(0x80, [0xff; 6], sender),
            false,
            Rate::Ofdm6M,
            0,
        ),
    ];
    let mut start = true;
    for (name, frame, answered, rate, interface) in rows {
        let sent = template(cx, &frame, answered, rate)?;
        let from = sent_on(cx)?;
        told(
            table,
            serde_json::json!({ "template": name, "ended": sent, "from": from }),
        );
        for turn in 0..2 {
            for queue in 0..8 {
                let (to, seen, stamps) = stamped(
                    cx,
                    Replay {
                        from,
                        to: on(queue),
                        repeats: 10,
                        gap_micros: 10_000,
                        interface: Some(interface),
                        start_tsfs: core::mem::take(&mut start),
                        ..PLAIN
                    },
                )?;
                let offsets: Vec<i64> = stamps
                    .iter()
                    .map(|one| i64::from((one.timestamp as u32).wrapping_sub(one.local) as i32))
                    .collect();
                let mut sequences: Vec<u16> = stamps.iter().map(|one| one.sequence).collect();
                sequences.dedup();
                told(
                    table,
                    serde_json::json!({
                        "row": name, "turn": turn, "queue": queue, "seen": seen,
                        "as written": stamps.iter().filter(|one| one.timestamp == u64::from_le_bytes(WRITTEN)).count(),
                        "high": stamps.last().map(|one| one.timestamp >> 32),
                        "offsets": offsets, "sequences": sequences, "ends": ends(&to),
                    }),
                );
            }
        }
    }
    Ok(())
}

/// Every pair of queues whose waits end in one slot.
fn ties(cx: &mut Cx<'_>, table: &mut Table, from: u8) -> Result<(), Failure> {
    for low in 0..8 {
        for high in low + 1..8 {
            let (to, against) = replay(
                cx,
                Replay {
                    from,
                    to: on(low),
                    against: Some(on(high)),
                    ..PLAIN
                },
            )?;
            told(
                table,
                serde_json::json!({ "tie": [low, high], "low": ends(&to), "high": ends(&against) }),
            );
        }
    }
    Ok(())
}

/// The means' own control: the bank that sent, copied onto itself.
fn itself(cx: &mut Cx<'_>, table: &mut Table, from: u8) -> Result<(), Failure> {
    let (itself, _) = replay(
        cx,
        Replay {
            from,
            to: on(from),
            ..PLAIN
        },
    )?;
    told(
        table,
        serde_json::json!({ "onto itself": ends(&itself), "from": from }),
    );
    if itself.statuses[0] != 100 {
        return Err(Failure::Fail(format!("the means: {itself:?}")));
    }
    Ok(())
}

pub(crate) fn first(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let frame = beacon(0x80, [0xff; 6], sender);
    let sent = template(cx, &frame, false, Rate::Ofdm6M)?;
    told(&mut table, serde_json::json!({ "control": sent }));
    let from = sent_on(cx)?;
    itself(cx, &mut table, from)?;
    beacons(cx, &mut table, (sender, receiver))?;
    template(cx, &frame, false, Rate::Ofdm6M)?;
    let from = sent_on(cx)?;
    ties(cx, &mut table, from)?;
    // Behind them, since the port's first frame behind the words' row was withdrawn by its lifetime.
    banks(cx, &mut table)?;
    keep(cx, SENDER, "eight-first", &table);
    stop_receiver(cx)
}

/// The sender's `single` frame of 200 octets to `to`, whose pattern the receiver knows.
fn pattern(to: [u8; 6], from: [u8; 6]) -> Vec<u8> {
    let mut frame = vec![0x08, 0, 0, 0];
    frame.extend(to);
    frame.extend(from);
    frame.extend(to);
    frame.extend([0x40, 0x12]);
    frame.extend((24..200_u16).map(|offset| offset.to_le_bytes()[0]));
    frame
}

/// `request` on each queue in turns, twice, through a window: the ends, what the receiver had, and
/// its counters of RTS.
fn each(cx: &mut Cx<'_>, table: &mut Table, name: &str, request: Replay) -> Result<(), Failure> {
    for turn in 0..2 {
        for queue in 0..8 {
            let (before, _) = crate::figures::mac(cx)?;
            let posted = cx.device(RECEIVER)?.post(Window {
                millis: 900,
                record: Record::Counts,
            })?;
            std::thread::sleep(std::time::Duration::from_millis(60));
            let (to, _) = replay(
                cx,
                Replay {
                    to: Bank {
                        queue,
                        ..request.to
                    },
                    ..request
                },
            )?;
            let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
            let (after, _) = crate::figures::mac(cx)?;
            let Windowed::Counted {
                counts,
                signal,
                stream,
                ..
            } = windowed
            else {
                return Err(Failure::Fail(format!("window: {windowed:?}")));
            };
            let sealed = match cx.device(RECEIVER)?.call(Stamps { page: 0 }, STEP)? {
                Stamped::Page { seen, stamps } => {
                    let mut bodies: Vec<String> = stamps
                        .iter()
                        .map(|one| format!("{:016x}", one.timestamp))
                        .collect();
                    bodies.sort();
                    bodies.dedup();
                    serde_json::json!({ "seen": seen, "bodies": bodies })
                }
                Stamped::Refused(_) => serde_json::Value::Null,
            };
            // The BlockAck's words of every queue.
            let words: Vec<u16> = (0..8).map(|queue| vector(queue) + 0x54).collect();
            let bitmaps = read(cx, &words)?;
            told(
                table,
                serde_json::json!({
                    "row": name, "turn": turn, "queue": queue, "ends": ends(&to),
                    "patterns": counts.patterns, "signal": signal, "stream": stream,
                    "sealed": sealed, "bitmaps low": hex(&bitmaps),
                    "rts": after.rts_interrupt.wrapping_sub(before.rts_interrupt),
                }),
            );
        }
    }
    Ok(())
}

/// Rows A, F, P, R and G of `tasks/768`.
pub(crate) fn second(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_radio_pair::{
        Agreement, AmpduAir, Category, Disturb, Guard, HeAir, HeGuard, HtAir, RtsThreshold,
        SingleAir, Spacing, Stream, StreamBss, StreamCipher, StreamPpdu, Streamed, Width,
    };
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let twenty = Replay {
        repeats: 20,
        gap_micros: 1_000,
        ..PLAIN
    };
    let to_us = pattern(receiver, sender);
    let sent = template(cx, &to_us, true, Rate::Ofdm6M)?;
    let from = sent_on(cx)?;
    told(
        &mut table,
        serde_json::json!({ "template": sent, "from": from }),
    );
    let answered = Replay { from, ..twenty };
    each(cx, &mut table, "answered", answered)?;
    // POWER's first octet, the data's index.
    for (name, code) in [("power 24", 24), ("power 0", 0), ("power -8", 0xf8)] {
        let request = Replay {
            power: (0xff, code),
            ..answered
        };
        each(cx, &mut table, name, request)?;
    }
    // A lifetime of 16 TU under a held channel; then a chain that waits, taken back at 60 ms.
    for (name, lifetime_tu) in [("held, 16 TU", 16), ("held, taken back", 0xfff)] {
        let request = Replay {
            held: true,
            lifetime_tu,
            repeats: 5,
            ..answered
        };
        each(cx, &mut table, name, request)?;
    }
    each(cx, &mut table, "answered again", answered)?;
    for (name, rate) in [
        ("answered at 1M", Rate::Dsss1M),
        ("answered at 54M", Rate::Ofdm54M),
    ] {
        template(cx, &to_us, true, rate)?;
        let from = sent_on(cx)?;
        each(cx, &mut table, name, Replay { from, ..twenty })?;
    }
    let sent = template(
        cx,
        &pattern([2, 0, 0, 0, 0, 0x99], sender),
        true,
        Rate::Ofdm6M,
    )?;
    told(
        &mut table,
        serde_json::json!({ "template to nobody": sent }),
    );
    let from = sent_on(cx)?;
    each(cx, &mut table, "to nobody", Replay { from, ..twenty })?;

    let he = HeAir {
        mcs: 4,
        guard: HeGuard::Ltf2xNs800,
    };
    let singles = |rate| StreamPpdu::Singles { rate };
    let aggregates = |rate| StreamPpdu::Aggregates {
        window: 64,
        spacing: Spacing::NoRestriction,
        rate,
    };
    let ht = AmpduAir::Ht(HtAir {
        mcs: 7,
        guard: Guard::Long,
        width: Width::Mhz20,
    });
    let every = RtsThreshold::Every;
    let off = RtsThreshold::Off;
    let ccmp = StreamCipher::Ccmp128;
    let open = StreamCipher::Open;
    for (name, frames, cipher, threshold, ppdu) in [
        (
            "sealed at 6M",
            1,
            ccmp,
            off,
            singles(SingleAir::Legacy(Rate::Ofdm6M)),
        ),
        ("HE single", 1, open, off, singles(SingleAir::He(he))),
        (
            "HE behind an RTS",
            1,
            open,
            every,
            singles(SingleAir::He(he)),
        ),
        ("HT aggregate", 8, open, off, aggregates(ht)),
        ("HE aggregate", 8, open, off, aggregates(AmpduAir::He(he))),
        (
            "HE aggregate behind an RTS",
            8,
            open,
            every,
            aggregates(AmpduAir::He(he)),
        ),
        ("sealed HT aggregate", 8, ccmp, off, aggregates(ht)),
    ] {
        let agreed = matches!(ppdu, StreamPpdu::Aggregates { .. });
        if agreed {
            cx.device(RECEIVER)?.call(
                Agreement::Open {
                    entry: 0,
                    tid: 0,
                    start: 0,
                    window: 64,
                },
                STEP,
            )?;
        }
        fresh(cx)?;
        let sent: Streamed = cx.device(SENDER)?.call(
            Stream {
                frames,
                length: 200,
                start: 0,
                category: Category::BestEffort,
                cipher,
                ppdu,
                bss: StreamBss {
                    color: 0,
                    threshold,
                },
                disturb: Disturb::Nothing,
            },
            within(1_000),
        )?;
        let from = sent_on(cx)?;
        told(
            &mut table,
            serde_json::json!({ "template": name, "from": from, "ended": sent.ended, "tally": sent.tally }),
        );
        let request = Replay {
            from,
            keys: cipher == ccmp,
            ..twenty
        };
        each(cx, &mut table, name, request)?;
        if name == "sealed at 6M" {
            // The entry of the group's key, zero, in PLCP1 22:17.
            let request = Replay {
                plcp1: (0x3f << 17, 0),
                ..request
            };
            each(cx, &mut table, "sealed by the group's entry", request)?;
        }
        if agreed {
            cx.device(RECEIVER)?
                .call(Agreement::Close { entry: 0 }, STEP)?;
        }
    }
    keep(cx, SENDER, "eight-second", &table);
    stop_receiver(cx)
}

/// What the first two sessions left: the first chain of a bank, the seal opened, an RTS by the
/// queue's own bit; and at 40 MHz an aggregate.
pub(crate) fn third(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_radio_pair::{
        Category, Disturb, HoldKey, KeyHeld, RtsThreshold, SingleAir, Stream, StreamBss,
        StreamCipher, StreamPpdu, Streamed,
    };
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let to_us = pattern(receiver, sender);
    let sent = template(cx, &to_us, true, Rate::Ofdm6M)?;
    let from = sent_on(cx)?;
    told(
        &mut table,
        serde_json::json!({ "template": sent, "from": from }),
    );
    // Each bank's first chain behind the MAC's start, once a boot.
    for (queue, clears) in [
        (1, Clears::Before),
        (2, Clears::Behind),
        (3, Clears::Later),
        (4, Clears::Before),
        (5, Clears::Behind),
        (6, Clears::Later),
        (7, Clears::Before),
    ] {
        for turn in 0..2 {
            let (to, _) = replay(
                cx,
                Replay {
                    from,
                    to: on(queue),
                    repeats: 1,
                    clears,
                    ..PLAIN
                },
            )?;
            told(
                &mut table,
                serde_json::json!({ "first chain": queue, "clears": format!("{clears:?}"), "turn": turn, "ends": ends(&to) }),
            );
        }
    }
    let twenty = Replay {
        from,
        repeats: 20,
        gap_micros: 1_000,
        ..PLAIN
    };
    each(
        cx,
        &mut table,
        "software RTS",
        Replay {
            protection: (1 << 31, 1 << 31),
            ..twenty
        },
    )?;
    fresh(cx)?;
    let sent: Streamed = cx.device(SENDER)?.call(
        Stream {
            frames: 1,
            length: 200,
            start: 0,
            category: Category::BestEffort,
            cipher: StreamCipher::Ccmp128,
            ppdu: StreamPpdu::Singles {
                rate: SingleAir::Legacy(Rate::Ofdm6M),
            },
            bss: StreamBss {
                color: 0,
                threshold: RtsThreshold::Off,
            },
            disturb: Disturb::Nothing,
        },
        within(1_000),
    )?;
    let from = sent_on(cx)?;
    told(
        &mut table,
        serde_json::json!({ "template": "sealed", "ended": sent.ended }),
    );
    for key in [HoldKey::Pairwise, HoldKey::Group] {
        match cx.device(RECEIVER)?.call(key, STEP)? {
            KeyHeld::Held => {}
            other @ KeyHeld::Refused(_) => return Err(Failure::Fail(format!("key: {other:?}"))),
        }
        for (name, plcp1) in [("its entry", (0, 0)), ("the group's", (0x3f << 17, 0))] {
            each(
                cx,
                &mut table,
                &format!("sealed by {name}, opened by {key:?}"),
                Replay {
                    from,
                    keys: true,
                    plcp1,
                    ..twenty
                },
            )?;
        }
    }
    keep(cx, SENDER, "eight-third", &table);
    stop_receiver(cx)
}

/// An HT aggregate at 40 MHz.
pub(crate) fn wide(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_radio_pair::{
        Agreement, AmpduAir, Category, Disturb, Guard, HtAir, RtsThreshold, Spacing, Stream,
        StreamBss, StreamCipher, StreamPpdu, Streamed, Width,
    };
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    cx.device(RECEIVER)?.call(
        Agreement::Open {
            entry: 0,
            tid: 0,
            start: 0,
            window: 64,
        },
        STEP,
    )?;
    fresh(cx)?;
    let sent: Streamed = cx.device(SENDER)?.call(
        Stream {
            frames: 8,
            length: 200,
            start: 0,
            category: Category::BestEffort,
            cipher: StreamCipher::Open,
            ppdu: StreamPpdu::Aggregates {
                window: 64,
                spacing: Spacing::NoRestriction,
                rate: AmpduAir::Ht(HtAir {
                    mcs: 7,
                    guard: Guard::Long,
                    width: Width::Mhz40,
                }),
            },
            bss: StreamBss {
                color: 0,
                threshold: RtsThreshold::Off,
            },
            disturb: Disturb::Nothing,
        },
        within(1_000),
    )?;
    let from = sent_on(cx)?;
    told(
        &mut table,
        serde_json::json!({ "template": "HT40", "ended": sent.ended, "tally": sent.tally }),
    );
    each(
        cx,
        &mut table,
        "HT aggregate at 40 MHz",
        Replay {
            from,
            repeats: 20,
            gap_micros: 1_000,
            ..PLAIN
        },
    )?;
    keep(cx, SENDER, "eight-wide", &table);
    stop_receiver(cx)
}

/// Which sealed frames a receiver opens whose one entry is written, written over and cleared.
pub(crate) fn seals(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_radio_pair::{
        Category, Disturb, HoldKey, KeyHeld, RtsThreshold, SingleAir, Stream, StreamBss,
        StreamCipher, StreamPpdu, Streamed,
    };
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    fresh(cx)?;
    let _sent: Streamed = cx.device(SENDER)?.call(
        Stream {
            frames: 1,
            length: 200,
            start: 0,
            category: Category::BestEffort,
            cipher: StreamCipher::Ccmp128,
            ppdu: StreamPpdu::Singles {
                rate: SingleAir::Legacy(Rate::Ofdm6M),
            },
            bss: StreamBss {
                color: 0,
                threshold: RtsThreshold::Off,
            },
            disturb: Disturb::Nothing,
        },
        within(1_000),
    )?;
    let from = sent_on(cx)?;
    for (step, key) in [
        HoldKey::Group,
        HoldKey::None,
        HoldKey::Pairwise,
        HoldKey::Group,
        HoldKey::None,
        HoldKey::Group,
    ]
    .into_iter()
    .enumerate()
    {
        match cx.device(RECEIVER)?.call(key, STEP)? {
            KeyHeld::Held => {}
            other @ KeyHeld::Refused(_) => return Err(Failure::Fail(format!("key: {other:?}"))),
        }
        for (name, plcp1) in [("pairwise", (0, 0)), ("group", (0x3f << 17, 0))] {
            let (to, seen, stamps) = stamped(
                cx,
                Replay {
                    from,
                    to: on(0),
                    repeats: 10,
                    gap_micros: 1_000,
                    keys: true,
                    plcp1,
                    ..PLAIN
                },
            )?;
            let mut bodies: Vec<String> = stamps
                .iter()
                .map(|one| format!("{:016x}", one.timestamp))
                .collect();
            bodies.sort();
            bodies.dedup();
            told(
                &mut table,
                serde_json::json!({ "step": step, "receiver holds": format!("{key:?}"), "sealed by": name, "completed": to.completed, "opened": seen, "bodies": bodies }),
            );
        }
    }
    keep(cx, SENDER, "seals", &table);
    stop_receiver(cx)
}
