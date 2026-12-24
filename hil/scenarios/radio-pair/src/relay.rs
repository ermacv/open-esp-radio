//! MEASURE: case H of `tasks/754`, and the row of `tasks/750`, R1, with a chain that waits. Both
//! boards run the image that sends; the receiver's role is the board A of the notes.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Behind, BringUp, BroughtUp, Echo, FrameAwaits, FrameCipher, FrameSent, HeAsk,
    Lane, QueueRun, Rate, Relay, RelayedBody, SendFrame, Target, Targeted,
};

use crate::trigger::{AID, Kind, Sense, gained, he, state, trigger};
use crate::{BRING_UP, RECEIVER, SENDER, STEP, keep};

const TIMES: u16 = 200;

fn fresh(cx: &mut Cx<'_>, role: &str) -> Result<[u8; 6], Failure> {
    let device = cx.device(role)?;
    device.reset()?;
    match device.call(BringUp, BRING_UP)? {
        BroughtUp::Up { station, .. } => Ok(station),
        other => Err(Failure::Fail(format!("{role}: bring-up: {other:?}"))),
    }
}

fn aim(cx: &mut Cx<'_>, role: &str, receiver: [u8; 6]) -> Result<(), Failure> {
    match cx.device(role)?.call(Target { receiver }, STEP)? {
        Targeted::Targeted => Ok(()),
        other @ Targeted::Refused(_) => Err(Failure::Fail(format!("{role}: target: {other:?}"))),
    }
}

pub(crate) fn both(cx: &mut Cx<'_>) -> Result<([u8; 6], [u8; 6]), Failure> {
    let (a, b) = (fresh(cx, RECEIVER)?, fresh(cx, SENDER)?);
    aim(cx, RECEIVER, b)?;
    aim(cx, SENDER, a)?;
    Ok((a, b))
}

fn same_buffer(cx: &mut Cx<'_>, table: &mut Vec<serde_json::Value>) -> Result<(), Failure> {
    both(cx)?;
    for (name, rate, behind, body, frames) in [
        (
            "H1",
            Rate::Ofdm6M,
            Behind::Zeroed,
            RelayedBody::AsItCame,
            TIMES,
        ),
        (
            "H2",
            Rate::Ofdm54M,
            Behind::Zeroed,
            RelayedBody::AsItCame,
            TIMES,
        ),
        (
            "H3",
            Rate::Ofdm54M,
            Behind::Garbage,
            RelayedBody::AsItCame,
            TIMES,
        ),
        (
            "H4",
            Rate::Ofdm6M,
            Behind::Zeroed,
            RelayedBody::OneOctetChanged,
            20,
        ),
    ] {
        let posted = cx.device(RECEIVER)?.post(Relay {
            frames,
            millis: 12_000,
            rate,
            behind,
            body,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let echoed: service::Echoed = cx.device(SENDER)?.call(Echo { frames, rate }, STEP)?;
        let relayed: service::Relayed = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let line = serde_json::json!({ "row": name, "a": relayed, "b": echoed });
        println!("{line}");
        table.push(line);
    }
    Ok(())
}

fn waiting_chain(cx: &mut Cx<'_>, table: &mut Vec<serde_json::Value>) -> Result<(), Failure> {
    let (a, b) = both(cx)?;
    let words = he(cx, HeAsk::Install { aid: AID, bssid: b })?;
    state(table, "installed", words);
    let rows = [
        ("none", None),
        ("MU-RTS, another's", Some((Kind::MuRts, AID + 1))),
        ("MU-RTS", Some((Kind::MuRts, AID))),
        ("Basic", Some((Kind::Basic, AID))),
    ];
    for (name, kind) in std::iter::repeat_n(rows, 8).flatten() {
        let before = he(cx, HeAsk::Read)?;
        let posted = cx.device(RECEIVER)?.post(QueueRun {
            lane: Lane {
                queue: 1,
                aifsn: 2,
                backoff: 1_023,
            },
            against: None,
            repeats: 100,
        })?;
        let sent = match kind {
            None => None,
            Some((kind, aid)) => Some(
                cx.device(SENDER)?.call(
                    SendFrame {
                        octets: trigger(kind, aid, Sense::No, a, b)
                            .iter()
                            .copied()
                            .collect(),
                        cipher: FrameCipher::AsItIs,
                        awaits: FrameAwaits::Nothing,
                        before: Default::default(),
                        times: TIMES,
                        gap_micros: 2_000,
                    },
                    STEP,
                )?,
            ),
        };
        let sent: Option<FrameSent> = sent;
        let ran: service::QueueRan = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let after = he(cx, HeAsk::Read)?;
        let line = serde_json::json!({
            "waiting": name,
            "sent": format!("{sent:?}"),
            "ran": ran,
            "triggers": gained(before.counts[1], after.counts[1], 0),
            "answers": gained(before.counts[2], after.counts[2], 0),
            "qos_nulls": gained(before.counts[2], after.counts[2], 16),
            "word_39c": after.counts[0].wrapping_sub(before.counts[0]),
            "word_3a8": after.counts[3].wrapping_sub(before.counts[3]),
            "trcts": after.trcts.wrapping_sub(before.trcts),
            "last": after.last.map(|word| format!("{word:08x}")),
        });
        println!("{line}");
        table.push(line);
    }
    Ok(())
}

pub(crate) fn relay(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Vec::new();
    let mut run = || {
        if std::env::var_os("ONLY_WAITING").is_none() {
            for _boot in 0..2 {
                same_buffer(cx, &mut table)?;
            }
        }
        waiting_chain(cx, &mut table)
    };
    let ended = run();
    keep(cx, RECEIVER, "relay", &table);
    ended
}
