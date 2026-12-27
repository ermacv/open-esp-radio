//! MEASURE (768/2): whether the baseband's CCA counter sees the second channel.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Burst, Bursted, CcaCounted, CcaWindow, Of, Rate, Record, To, Window, Windowed,
    Words, WordsAre,
};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{JAMMER, RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

pub(crate) fn told(table: &mut Table, line: serde_json::Value) {
    println!("measure768 {line}");
    table.push(line);
}

pub(crate) fn words(
    cx: &mut Cx<'_>,
    writes: &[(Of, u16, u32)],
    reads: &[(Of, u16)],
) -> Result<Vec<u32>, Failure> {
    let request = Words {
        writes: writes.iter().copied().collect(),
        reads: reads.iter().copied().collect(),
    };
    match cx.device(SENDER)?.call(request, STEP)? {
        WordsAre::Read(words) => Ok(words.to_vec()),
        other => Err(Failure::Fail(format!("words: {other:?}"))),
    }
}

fn aside(cx: &mut Cx<'_>, power: Option<i8>, channel: Option<u8>) -> Result<(), Failure> {
    match cx
        .device(JAMMER)?
        .call(service::Aside { power, channel }, STEP)?
    {
        service::AsideIs::There => Ok(()),
        other => Err(Failure::Fail(format!("jammer: {other:?}"))),
    }
}

/// How many of the third board's 100 frames the receiver on 13 has, and how loud.
fn heard(cx: &mut Cx<'_>, table: &mut Table, name: String) -> Result<(), Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: 700,
        record: Record::Counts,
    })?;
    std::thread::sleep(std::time::Duration::from_millis(60));
    let _sent: Bursted = cx.device(JAMMER)?.call(
        Burst {
            to: To::Receiver { length: 100 },
            frames: 100,
            gap_micros: 1_000,
            rate: Rate::Ofdm6M,
        },
        STEP,
    )?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
    let Windowed::Counted { counts, signal, .. } = windowed else {
        return Err(Failure::Fail(format!("{name}: {windowed:?}")));
    };
    told(
        table,
        serde_json::json!({ "heard": name, "patterns": counts.patterns, "signal": signal }),
    );
    Ok(())
}

fn counted(cx: &mut Cx<'_>, window: u32, control: u8) -> Result<serde_json::Value, Failure> {
    let request = CcaWindow {
        window,
        control,
        bound_micros: 300_000,
    };
    match cx.device(SENDER)?.call(request, STEP)? {
        CcaCounted::Counted {
            micros,
            begun,
            ended,
        } => Ok(serde_json::json!({
            "micros": micros,
            "begun": begun.map(|word| format!("{word:08x}")),
            "flag": ended[0] >> 27 & 1,
            "results": ended.map(|word| word & 0x07ff_ffff),
        })),
        other @ CcaCounted::Refused(_) => Err(Failure::Fail(format!("window: {other:?}"))),
    }
}

/// The third board up beside the pair, its frames the receiver's.
pub(crate) fn three(cx: &mut Cx<'_>) -> Result<[u8; 6], Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let device = cx.device(JAMMER)?;
    device.reset()?;
    let up = device.call(service::BringUp, crate::BRING_UP)?;
    let service::BroughtUp::Up { station, .. } = up else {
        return Err(Failure::Fail(format!("jammer: {up:?}")));
    };
    match device.call(service::Target { receiver }, STEP)? {
        service::Targeted::Targeted => Ok(station),
        other => Err(Failure::Fail(format!("jammer: {other:?}"))),
    }
}

/// Frames without a gap from the third board while `rows` are taken.
fn jam<T>(
    cx: &mut Cx<'_>,
    rows: impl FnOnce(&mut Cx<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let burst = cx.device(JAMMER)?.post(Burst {
        to: To::ProbeRequest { length: 1_500 },
        frames: 500,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    std::thread::sleep(std::time::Duration::from_millis(50));
    let taken = rows(cx)?;
    let jammed: Bursted = cx.device(JAMMER)?.wait(burst, within(8_000))?;
    if !matches!(jammed, Bursted::Sent { ended: 500, .. }) {
        return Err(Failure::Fail(format!("the jammer: {jammed:?}")));
    }
    Ok(taken)
}

const WORDS: [(Of, u16); 7] = [
    (Of::Mac, 0xc94),
    (Of::Mac, 0xc5c),
    (Of::Bb, 0x018),
    (Of::Bb, 0x01c),
    (Of::Bb, 0xc58),
    (Of::Bb, 0xc5c),
    (Of::Bb, 0xc60),
];

pub(crate) fn counter(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let jammer = three(cx)?;
    let read = words(cx, &[], &WORDS)?;
    told(
        &mut table,
        serde_json::json!({ "words": WORDS.iter().zip(&read).map(|((of, at), word)| format!("{of:?}+{at:03x}={word:08x}")).collect::<Vec<_>>() }),
    );
    for control in 0..4 {
        for window in [0x1000, 0x1_0000, 0x4_0000, 0x10_0000] {
            let is = counted(cx, window, control)?;
            told(
                &mut table,
                serde_json::json!({ "length": window, "control": control, "is": is }),
            );
        }
    }
    match cx
        .device(RECEIVER)?
        .call(service::Expect { sender: jammer }, STEP)?
    {
        service::Expecting::Expecting => {}
        other @ service::Expecting::Refused(_) => {
            return Err(Failure::Fail(format!("receiver: expect: {other:?}")));
        }
    }
    const POWERS: [Option<i8>; 3] = [None, Some(-8), Some(32)];
    aside(cx, None, Some(13))?;
    for power in POWERS {
        aside(cx, power, None)?;
        heard(cx, &mut table, format!("on 13 at {power:?}"))?;
    }
    const WINDOW: u32 = 0x10_0000;
    for turn in 0..3 {
        for power in POWERS {
            for channel in [None, Some(13), None, Some(9)] {
                let take = |cx: &mut Cx<'_>| {
                    (0..5)
                        .map(|_| counted(cx, WINDOW, 3))
                        .collect::<Result<Vec<_>, _>>()
                };
                let taken = match channel {
                    None => take(cx)?,
                    Some(_) => {
                        aside(cx, power, channel)?;
                        jam(cx, take)?
                    }
                };
                told(
                    &mut table,
                    serde_json::json!({
                        "turn": turn, "power": power, "on": channel,
                        "results": taken.iter().map(|one| one["results"].clone()).collect::<Vec<_>>(),
                        "micros": taken.iter().map(|one| one["micros"].clone()).collect::<Vec<_>>(),
                    }),
                );
            }
        }
    }
    told(
        &mut table,
        serde_json::json!({ "words behind": words(cx, &[], &WORDS)?.iter().map(|word| format!("{word:08x}")).collect::<Vec<_>>() }),
    );
    keep(cx, SENDER, "second-channel", &table);
    stop_receiver(cx)
}

/// Each octet of `wifi_bb+0x01c` at -20 and at -90, and the counter under it.
pub(crate) fn threshold(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let jammer = three(cx)?;
    cx.device(RECEIVER)?
        .call(service::Expect { sender: jammer }, STEP)?;
    aside(cx, Some(-8), Some(13))?;
    heard(cx, &mut table, "on 13 at -8".into())?;
    const AT: (Of, u16) = (Of::Bb, 0x01c);
    let found = words(cx, &[], &[AT])?
        .first()
        .copied()
        .ok_or_else(|| Failure::Fail("one word was asked".into()))?;
    let mut settings = vec![("as found".to_owned(), found)];
    for octet in 0..4 {
        for level in [-20_i8, -90] {
            let shift = 8 * octet;
            let value = found & !(0xff << shift) | u32::from(level.cast_unsigned()) << shift;
            settings.push((format!("octet {octet} at {level}"), value));
        }
    }
    settings.push(("as found again".to_owned(), found));
    for (name, value) in settings {
        let mut shares = Vec::new();
        for channel in [None, Some(13), Some(9)] {
            let take = |cx: &mut Cx<'_>| {
                words(cx, &[(AT.0, AT.1, value)], &[AT])?;
                let taken = (0..5)
                    .map(|_| counted(cx, 0x10_0000, 3))
                    .collect::<Result<Vec<_>, _>>()?;
                words(cx, &[(AT.0, AT.1, found)], &[AT])?;
                Ok(taken)
            };
            let taken = match channel {
                None => take(cx)?,
                Some(_) => {
                    aside(cx, Some(-8), channel)?;
                    jam(cx, take)?
                }
            };
            shares.push(
                taken
                    .iter()
                    .map(|one| one["results"][1].clone())
                    .collect::<Vec<_>>(),
            );
        }
        told(
            &mut table,
            serde_json::json!({ "setting": name, "word": format!("{value:08x}"), "silent": shares[0], "on 13": shares[1], "on 9": shares[2] }),
        );
    }
    keep(cx, SENDER, "threshold", &table);
    stop_receiver(cx)
}

/// The states of a turn, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Third {
    Silent,
    On(u8),
    /// At 40 MHz on 13 with 9 below, by its own power.
    Wide,
}

fn while_so<T>(
    cx: &mut Cx<'_>,
    third: Third,
    rows: impl FnOnce(&mut Cx<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    match third {
        Third::Silent => rows(cx),
        Third::On(_) => jam(cx, rows),
        Third::Wide => {
            let posted = cx.device(JAMMER)?.post(service::Replay {
                to: crate::eight::on(1),
                repeats: 250,
                ..crate::eight::PLAIN
            })?;
            std::thread::sleep(std::time::Duration::from_millis(20));
            let taken = rows(cx)?;
            let _ran: service::Replayed = cx.device(JAMMER)?.wait(posted, within(8_000))?;
            Ok(taken)
        }
    }
}

const NEAR: Option<i8> = Some(-8);

/// Every unnamed word in `third`, four bursts long.
fn surveyed(
    cx: &mut Cx<'_>,
    third: Third,
    window: bool,
) -> Result<Vec<(Of, u16, service::Seen)>, Failure> {
    if let Third::On(channel) = third {
        aside(cx, NEAR, Some(channel))?;
    }
    let mut all = Vec::new();
    for part in crate::unnamed::UNNAMED.chunks(16) {
        while_so(cx, third, |cx| {
            if window {
                let request = CcaWindow {
                    window: 0x07ff_ffff,
                    control: 3,
                    bound_micros: 0,
                };
                let _begun: CcaCounted = cx.device(SENDER)?.call(request, STEP)?;
            }
            for (of, first, mask) in part {
                let request = service::Survey {
                    of: *of,
                    first: *first,
                    mask: *mask,
                    rounds: 300,
                    pause_micros: 20,
                };
                let service::Surveyed::Read(seen) = cx.device(SENDER)?.call(request, STEP)? else {
                    return Err(Failure::Fail(format!("{of:?}+{first:03x}: no survey")));
                };
                let places = (0..32_u16).filter(|word| mask >> word & 1 != 0);
                all.extend(
                    places
                        .zip(&seen)
                        .map(|(word, seen)| (*of, first + 4 * word, *seen)),
                );
            }
            Ok(())
        })?;
    }
    Ok(all)
}

/// Every unnamed word under the third board on the primary, on the second channel and on neither.
pub(crate) fn unnamed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let jammer = three(cx)?;
    cx.device(RECEIVER)?
        .call(service::Expect { sender: jammer }, STEP)?;
    aside(cx, NEAR, Some(13))?;
    heard(cx, &mut table, "on 13".into())?;
    aside(cx, NEAR, Some(9))?;
    heard(cx, &mut table, "on 9".into())?;
    let mut runs = Vec::new();
    for window in [false, true] {
        for turn in 0..3 {
            for third in [
                Third::Silent,
                Third::On(13),
                Third::Silent,
                Third::On(9),
                Third::On(5),
            ] {
                let seen = surveyed(cx, third, window)?;
                println!("surveyed {window} {turn} {third:?}: {} words", seen.len());
                runs.push((window, turn, third, seen));
            }
        }
    }
    // Only what is not one constant through all of them is kept whole.
    let words = runs.first().map_or(0, |run| run.3.len());
    let mut watched = Vec::new();
    for word in 0..words {
        let rows: Vec<_> = runs.iter().map(|run| (run, run.3[word])).collect();
        let (of, at, first) = rows[0].1;
        if rows
            .iter()
            .all(|(_, (_, _, seen))| seen.changes == 0 && seen.first == first.first)
        {
            continue;
        }
        watched.push((of, at));
        told(
            &mut table,
            serde_json::json!({
                "word": format!("{of:?}+{at:03x}"),
                "rows": rows.iter().map(|((window, turn, third, _), (_, _, seen))| serde_json::json!([
                    window, turn, format!("{third:?}"), format!("{:08x}", seen.first),
                    format!("{:08x}", seen.and), format!("{:08x}", seen.or), seen.changes,
                ])).collect::<Vec<_>>(),
            }),
        );
    }
    told(
        &mut table,
        serde_json::json!({ "surveyed": words, "moved": watched.len() }),
    );
    // Then each that moved, bit by bit, 2 000 times.
    for turn in 0..3 {
        for third in [Third::Silent, Third::On(13), Third::On(9), Third::On(5)] {
            if let Third::On(channel) = third {
                aside(cx, NEAR, Some(channel))?;
            }
            for part in watched.chunks(16) {
                let lines = while_so(cx, third, |cx| {
                    let mut lines = Vec::new();
                    for (of, at) in part {
                        let request = service::Watch {
                            of: *of,
                            at: *at,
                            rounds: 1_000,
                            pause_micros: 20,
                        };
                        let seen: service::Watched = cx.device(SENDER)?.call(request, STEP)?;
                        let service::Watched::Read {
                            ones,
                            min,
                            max,
                            changes,
                        } = seen
                        else {
                            return Err(Failure::Fail(format!("{of:?}+{at:03x}: not watched")));
                        };
                        lines.push(serde_json::json!({
                            "watched": format!("{of:?}+{at:03x}"), "turn": turn,
                            "third": format!("{third:?}"), "ones": ones,
                            "min": format!("{min:08x}"), "max": format!("{max:08x}"),
                            "changes": changes,
                        }));
                    }
                    Ok(lines)
                })?;
                table.extend(lines);
            }
        }
    }
    // The reads changed nothing that a frame needs.
    let sent: Bursted = cx.device(SENDER)?.call(
        Burst {
            to: To::Receiver { length: 100 },
            frames: 100,
            gap_micros: 1_000,
            rate: Rate::Ofdm6M,
        },
        STEP,
    )?;
    told(
        &mut table,
        serde_json::json!({ "behind": format!("{sent:?}") }),
    );
    // The third board at 40 MHz, on both: it never leaves its channel here.
    let jammer = three(cx)?;
    cx.device(RECEIVER)?
        .call(service::Expect { sender: jammer }, STEP)?;
    let sent = wide(cx)?;
    told(&mut table, serde_json::json!({ "wide template": sent }));
    for turn in 0..3 {
        for third in [Third::Silent, Third::Wide] {
            let seen = surveyed(cx, third, false)?;
            for (of, at, seen) in seen {
                if watched.contains(&(of, at)) {
                    table.push(serde_json::json!({
                        "at 40": format!("{of:?}+{at:03x}"), "turn": turn, "third": format!("{third:?}"),
                        "first": format!("{:08x}", seen.first), "and": format!("{:08x}", seen.and),
                        "or": format!("{:08x}", seen.or), "changes": seen.changes,
                    }));
                }
            }
        }
    }
    keep(cx, SENDER, "unnamed-words", &table);
    stop_receiver(cx)
}

/// One aggregate of the third board at 40 MHz: the template of its queue.
fn wide(cx: &mut Cx<'_>) -> Result<String, Failure> {
    use service::{
        Agreement, AmpduAir, Category, Disturb, Guard, HtAir, RtsThreshold, Spacing, Stream,
        StreamBss, StreamCipher, StreamPpdu, Streamed, Width,
    };
    cx.device(RECEIVER)?.call(
        Agreement::Open {
            entry: 0,
            tid: 0,
            start: 0,
            window: 64,
        },
        STEP,
    )?;
    let sent: Streamed = cx.device(JAMMER)?.call(
        Stream {
            frames: 4,
            length: 1_500,
            start: 0,
            category: Category::BestEffort,
            cipher: StreamCipher::Open,
            ppdu: StreamPpdu::Aggregates {
                window: 64,
                spacing: Spacing::NoRestriction,
                rate: AmpduAir::Ht(HtAir {
                    mcs: 0,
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
    Ok(format!("{:?}", sent.ended))
}

/// One window at a time, the counter's four words and four of the MAC at its start and its end.
pub(crate) fn both(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let sender = fresh_sender(cx, None)?;
    let jammer = three_behind(cx, sender)?;
    let receiver = crate::first_frame::fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    cx.device(JAMMER)?
        .call(service::Target { receiver }, STEP)?;
    let windows = |cx: &mut Cx<'_>| {
        (0..5)
            .map(|_| {
                let request = CcaWindow {
                    window: 0x10_0000,
                    control: 3,
                    bound_micros: 300_000,
                };
                match cx.device(SENDER)?.call(request, STEP)? {
                    CcaCounted::Counted {
                        micros,
                        begun,
                        ended,
                    } => Ok(serde_json::json!([micros, begun, ended])),
                    other @ CcaCounted::Refused(_) => {
                        Err(Failure::Fail(format!("window: {other:?}")))
                    }
                }
            })
            .collect::<Result<Vec<_>, Failure>>()
    };
    // The sender's own frames, heard and acknowledged: before all of it and behind.
    let alive = |cx: &mut Cx<'_>, table: &mut Table, when: &str| {
        let posted = cx.device(RECEIVER)?.post(Window {
            millis: 700,
            record: Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let sent: Bursted = cx.device(SENDER)?.call(
            Burst {
                to: To::Receiver { length: 100 },
                frames: 100,
                gap_micros: 1_000,
                rate: Rate::Ofdm6M,
            },
            STEP,
        )?;
        let _windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let said = match sent {
            Bursted::Sent {
                ended,
                acknowledged,
                ..
            } => format!("{acknowledged} of {ended}"),
            other => format!("{other:?}"),
        };
        told(
            table,
            serde_json::json!({ "alive": when, "acknowledged": said }),
        );
        Ok::<_, Failure>(())
    };
    alive(cx, &mut table, "before")?;
    if cfg_wide(cx)? {
        let sent = wide(cx)?;
        told(&mut table, serde_json::json!({ "wide template": sent }));
        for turn in 0..3 {
            for third in [Third::Silent, Third::Wide] {
                let taken = while_so(cx, third, windows)?;
                table.push(serde_json::json!({ "turn": turn, "power": "own", "third": format!("{third:?}"), "windows": taken }));
            }
        }
    }
    cx.device(RECEIVER)?
        .call(service::Expect { sender: jammer }, STEP)?;
    const POWERS: [Option<i8>; 4] = [None, Some(-8), Some(32), Some(56)];
    aside(cx, None, Some(13))?;
    for power in POWERS {
        aside(cx, power, None)?;
        heard(cx, &mut table, format!("on 13 at {power:?}"))?;
    }
    for turn in 0..3 {
        for power in POWERS {
            for third in [Third::Silent, Third::On(13), Third::On(9), Third::On(5)] {
                if let Third::On(channel) = third {
                    aside(cx, power, Some(channel))?;
                }
                let taken = while_so(cx, third, windows)?;
                table.push(serde_json::json!({ "turn": turn, "power": power, "third": format!("{third:?}"), "windows": taken }));
            }
        }
    }
    cx.device(RECEIVER)?
        .call(service::Expect { sender }, STEP)?;
    alive(cx, &mut table, "behind")?;
    keep(cx, SENDER, "both-channels", &table);
    stop_receiver(cx)
}

/// Whether the boards are built for 40 MHz: the sender refuses a stream at that width otherwise.
fn cfg_wide(_: &mut Cx<'_>) -> Result<bool, Failure> {
    Ok(std::env::var_os("OER_WIDE").is_some())
}

/// The third board up.
pub(crate) fn three_behind(cx: &mut Cx<'_>, _sender: [u8; 6]) -> Result<[u8; 6], Failure> {
    let device = cx.device(JAMMER)?;
    device.reset()?;
    match device.call(service::BringUp, crate::BRING_UP)? {
        service::BroughtUp::Up { station, .. } => Ok(station),
        up => Err(Failure::Fail(format!("jammer: {up:?}"))),
    }
}
