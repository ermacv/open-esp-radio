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
