//! MEASURE (768/4): each bit left, tried for one that has the MAC wait for the second channel.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, BankEnds, Burst, Bursted, CcaCounted, CcaWindow, Of, Rate, Record, Replay, To,
    Window, Windowed,
};

use crate::eight::{PLAIN, on, replay};
use crate::first_frame::{fresh_receiver, stop_receiver, target};
use crate::second::{three_behind, told, words};
use crate::{JAMMER, RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

/// One trial: the bits of `mask` in the word are `value`.
#[derive(Clone, Copy)]
struct Trial {
    name: &'static str,
    of: Of,
    at: u16,
    mask: u32,
    /// None: the bits as found, turned over.
    value: Option<u32>,
    /// Whether the third board on the primary channel is asked too.
    primary: bool,
}

const fn turned(name: &'static str, of: Of, at: u16, bit: u32) -> Trial {
    Trial {
        name,
        of,
        at,
        mask: 1 << bit,
        value: None,
        primary: false,
    }
}

fn trials() -> Vec<Trial> {
    let pair = |name, mask, value| Trial {
        name,
        of: Of::Bb,
        at: 0x074,
        mask,
        value: Some(value),
        primary: true,
    };
    let mut all = vec![
        pair("074 low 01", 3 << 19, 1 << 19),
        pair("074 low 11", 3 << 19, 3 << 19),
        pair("074 high 01", 3 << 21, 1 << 21),
        pair("074 high 11", 3 << 21, 3 << 21),
        pair("074 both 01", 0xf << 19, 5 << 19),
        pair("074 both 11", 0xf << 19, 0xf << 19),
    ];
    for field in 0..3 {
        for level in [560, 594, 654, 740] {
            all.push(Trial {
                name: "0cc",
                of: Of::Bb,
                at: 0x0cc,
                mask: 0x3ff << (10 * field),
                value: Some(level << (10 * field)),
                primary: true,
            });
        }
    }
    for bit in [30, 26, 27] {
        all.push(Trial {
            primary: true,
            ..turned("018", Of::Bb, 0x018, bit)
        });
    }
    let more = |name, of, at, bits: &mut dyn Iterator<Item = u32>| {
        bits.map(|bit| turned(name, of, at, bit))
            .collect::<Vec<_>>()
    };
    all.extend(more(
        "syscon 18",
        Of::Syscon,
        0x18,
        &mut [11, 12, 13, 28].into_iter(),
    ));
    all.extend(more("mac c94", Of::Mac, 0xc94, &mut (8..32)));
    all.extend(more("mac c5c", Of::Mac, 0xc5c, &mut (0..16).chain(18..28)));
    all.extend(more("mac c9c", Of::Mac, 0xc9c, &mut (0..32)));
    for at in [0x020, 0x024, 0x028] {
        all.extend(more("bb", Of::Bb, at, &mut (0..32)));
    }
    all
}

/// One aggregate of the sender's: the template of its queue.
fn template(cx: &mut Cx<'_>, width: service::Width) -> Result<(), Failure> {
    use service::{
        AmpduAir, Category, Disturb, Guard, HtAir, RtsThreshold, Spacing, Stream, StreamBss,
        StreamCipher, StreamEnded, StreamPpdu, Streamed,
    };
    let sent: Streamed = cx.device(SENDER)?.call(
        Stream {
            frames: 4,
            length: 300,
            start: 0,
            category: Category::BestEffort,
            cipher: StreamCipher::Open,
            ppdu: StreamPpdu::Aggregates {
                window: 64,
                spacing: Spacing::NoRestriction,
                rate: AmpduAir::Ht(HtAir {
                    mcs: 0,
                    guard: Guard::Long,
                    width,
                }),
            },
            bss: StreamBss {
                color: 0,
                threshold: RtsThreshold::Off,
            },
            disturb: Disturb::Nothing,
        },
        within(2_000),
    )?;
    if sent.ended != StreamEnded::Sent {
        return Err(Failure::Fail(format!("template: {:?}", sent.ended)));
    }
    Ok(())
}

const TIMES: u8 = 20;

/// Twenty chains through a window of the receiver's, which gives its buffers back in one alone: the
/// ends, and what the receiver had of the sender's units.
fn chains(cx: &mut Cx<'_>, from: u8) -> Result<(BankEnds, serde_json::Value), Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: 180,
        record: Record::Counts,
    })?;
    std::thread::sleep(Duration::from_millis(25));
    let ends = replayed(cx, from);
    let heard: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
    let heard = match heard {
        Windowed::Counted { signal, .. } => serde_json::json!(signal),
        other => return Err(Failure::Fail(format!("window: {other:?}"))),
    };
    Ok((ends?, heard))
}

fn replayed(cx: &mut Cx<'_>, from: u8) -> Result<BankEnds, Failure> {
    let request = Replay {
        from,
        to: on(from),
        repeats: TIMES,
        gap_micros: 500,
        ..PLAIN
    };
    Ok(replay(cx, request)?.0)
}

/// The queue that a stream of best effort goes on: the only one that names a descriptor.
fn sent_on(cx: &mut Cx<'_>) -> Result<u8, Failure> {
    crate::eight::sent_on(cx)
}

/// What is told of twenty chains: their ends by status, the least and the most time, the width.
fn told_of((ends, heard): &(BankEnds, serde_json::Value)) -> serde_json::Value {
    serde_json::json!({
        "ok": ends.statuses[0], "statuses": ends.statuses, "timed": ends.timed_out,
        "silent": ends.silent, "collided": ends.collided, "micros": ends.micros, "total": ends.total,
        "width": ends.last[0] >> 25 & 3, "heard": heard,
    })
}

fn window(cx: &mut Cx<'_>) -> Result<[u32; 3], Failure> {
    let request = CcaWindow {
        window: 0x10_0000,
        control: 3,
        bound_micros: 60_000,
    };
    match cx.device(SENDER)?.call(request, STEP)? {
        CcaCounted::Counted { ended, .. } => {
            let [_, first, second, last, ..] = ended;
            Ok([first, second, last].map(|word| word & 0x07ff_ffff))
        }
        other @ CcaCounted::Refused(_) => Err(Failure::Fail(format!("window: {other:?}"))),
    }
}

/// `rows` while the third board fills the channel it stands on.
fn filled<T>(
    cx: &mut Cx<'_>,
    rows: impl FnOnce(&mut Cx<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let burst = cx.device(JAMMER)?.post(Burst {
        to: To::ProbeRequest { length: 1_500 },
        frames: 260,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    std::thread::sleep(Duration::from_millis(30));
    let taken = rows(cx)?;
    let _jammed: Bursted = cx.device(JAMMER)?.wait(burst, within(4_000))?;
    Ok(taken)
}

fn stand(cx: &mut Cx<'_>, channel: u8) -> Result<(), Failure> {
    match cx.device(JAMMER)?.call(
        service::Aside {
            power: Some(-8),
            channel: Some(channel),
        },
        STEP,
    )? {
        service::AsideIs::There => Ok(()),
        other => Err(Failure::Fail(format!("jammer: {other:?}"))),
    }
}

/// `trial` written over the words as found; what the word reads then, and what it was.
fn written(cx: &mut Cx<'_>, trial: Option<Trial>) -> Result<Option<(u32, u32)>, Failure> {
    let Some(Trial {
        of,
        at,
        mask,
        value,
        ..
    }) = trial
    else {
        return Ok(None);
    };
    let found = words(cx, &[], &[(of, at)])?[0];
    let wanted = match value {
        Some(value) => found & !mask | value,
        None => found ^ mask,
    };
    let is = words(cx, &[(of, at, wanted)], &[(of, at)])?[0];
    Ok(Some((found, is)))
}

/// The word as it was found, read back.
fn back(cx: &mut Cx<'_>, trial: Option<Trial>, was: Option<(u32, u32)>) -> Result<(), Failure> {
    if let (Some(Trial { of, at, mask, .. }), Some((found, _))) = (trial, was) {
        let is = words(cx, &[(of, at, found)], &[(of, at)])?[0];
        if (is ^ found) & mask != 0 {
            return Err(Failure::Fail(format!(
                "{of:?}+{at:#x} was {found:08x} and is {is:08x}"
            )));
        }
    }
    Ok(())
}

/// A row: both widths, on a quiet channel and beside the third board on 9, the bits of `trial` in
/// place meanwhile; the counter; the sender's level at the receiver.
fn row(
    cx: &mut Cx<'_>,
    table: &mut Table,
    name: &str,
    trial: Option<Trial>,
    turn: u32,
) -> Result<serde_json::Value, Failure> {
    let mut line = serde_json::json!({ "row": name, "turn": turn });
    if let Some(trial) = trial {
        line["at"] = format!("{:?}+{:#05x}", trial.of, trial.at).into();
        line["mask"] = format!("{:08x}", trial.mask).into();
        line["value"] = trial.value.map(|value| format!("{value:08x}")).into();
    }
    for (width, key) in [(service::Width::Mhz40, "40"), (service::Width::Mhz20, "20")] {
        template(cx, width)?;
        let from = sent_on(cx)?;
        let was = written(cx, trial)?;
        if let Some((found, is)) = was {
            line["found"] = format!("{found:08x}").into();
            line["is"] = format!("{is:08x}").into();
        }
        let quiet = chains(cx, from)?;
        line[format!("quiet {key}")] = told_of(&quiet);
        if key == "40" {
            line["counter quiet"] = serde_json::json!(window(cx)?);
        }
        let (counter, beside) = filled(cx, |cx| Ok((window(cx)?, chains(cx, from)?)))?;
        line[format!("counter 9, {key}")] = serde_json::json!(counter);
        line[format!("beside 9, {key}")] = told_of(&beside);
        if again().is_some() {
            stand(cx, 5)?;
            let (counter, beside) = filled(cx, |cx| Ok((window(cx)?, chains(cx, from)?)))?;
            line[format!("counter 5, {key}")] = serde_json::json!(counter);
            line[format!("beside 5, {key}")] = told_of(&beside);
            stand(cx, 9)?;
        } else if trial.is_none_or(|trial| trial.primary) {
            stand(cx, 13)?;
            let (counter, beside) = filled(cx, |cx| Ok((window(cx)?, chains(cx, from)?)))?;
            line[format!("counter 13, {key}")] = serde_json::json!(counter);
            line[format!("beside 13, {key}")] = told_of(&beside);
            stand(cx, 9)?;
        }
        back(cx, trial, was)?;
    }
    told(table, line.clone());
    Ok(line)
}

/// The three boards up, the sender alone on 13 with 9 below at 40 MHz.
fn up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = crate::first_frame::fresh_sender(cx, None)?;
    let _jammer = three_behind(cx, sender)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    cx.device(JAMMER)?
        .call(service::Target { receiver }, STEP)?;
    cx.device(RECEIVER)?.call(
        service::Agreement::Open {
            entry: 0,
            tid: 0,
            start: 0,
            window: 64,
        },
        STEP,
    )?;
    stand(cx, 9)
}

/// Both widths went, all answered, on a quiet channel.
fn sound(line: &serde_json::Value) -> bool {
    ["quiet 40", "quiet 20"]
        .iter()
        .all(|key| line[*key]["ok"].as_u64() >= Some(u64::from(TIMES) - 3))
}

/// The loudest of the sender's units at the receiver, of both widths.
fn loudest(line: &serde_json::Value) -> Option<i64> {
    ["quiet 40", "quiet 20"]
        .iter()
        .filter_map(|key| line[*key]["heard"]["Seen"]["greatest"].as_i64())
        .max()
}

/// The rows looked at again, by their numbers: the control is then the third board on 5.
fn again() -> Option<Vec<usize>> {
    let list = std::env::var("OER_ONLY").ok()?;
    Some(
        list.split(',')
            .filter_map(|number| number.parse().ok())
            .collect(),
    )
}

pub(crate) fn bits(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    // A session takes a part of the list, `from..to`, by its numbers.
    let of = |name: &str, or: usize| {
        std::env::var(name)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(or)
    };
    let all = trials();
    let (from, to) = (of("OER_FROM", 0), of("OER_TO", all.len()).min(all.len()));
    let turns = of("OER_TURNS", 1);
    let only = again();
    up(cx)?;
    for turn in 0..turns as u32 {
        let first = row(cx, &mut table, "reference", None, turn)?;
        for (number, trial) in all.iter().enumerate().take(to).skip(from) {
            if only.as_ref().is_some_and(|only| !only.contains(&number)) {
                continue;
            }
            let name = format!("{number} {}", trial.name);
            let line = row(cx, &mut table, &name, Some(*trial), turn);
            let line = match line {
                Ok(line) => line,
                Err(failure) => {
                    // The bits may stand still: the reset of the board alone takes them back.
                    told(
                        &mut table,
                        serde_json::json!({ "row": name, "turn": turn, "failed": format!("{failure:?}") }),
                    );
                    up(cx)?;
                    row(cx, &mut table, "reference", None, turn)?;
                    continue;
                }
            };
            if let (Some(is), Some(usual)) = (loudest(&line), loudest(&first))
                && is >= usual + 3
            {
                told(
                    &mut table,
                    serde_json::json!({ "ended by the level": name }),
                );
                keep(cx, SENDER, "bits", &table);
                return Err(Failure::Fail(format!(
                    "{name}: {is} dBm where {usual} is usual"
                )));
            }
            let whole = sound(&line);
            if !whole || only.is_some() || number % 5 == 4 {
                let reference = row(cx, &mut table, "reference", None, turn);
                if !reference.is_ok_and(|line| sound(&line)) {
                    told(&mut table, serde_json::json!({ "anew behind": name }));
                    up(cx)?;
                    row(cx, &mut table, "reference", None, turn)?;
                }
            }
        }
    }
    keep(cx, SENDER, "bits", &table);
    stop_receiver(cx)
}
