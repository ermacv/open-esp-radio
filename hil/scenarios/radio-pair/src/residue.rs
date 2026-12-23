//! MEASURE: what a stop's reset leaves, under the sender's frames.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Burst, Rate, ResetWords, ResetWordsRead, To, Turn, TurnKind, Turned,
};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::burst_bound;
use crate::take_down::fresh_receiver;
use crate::{RECEIVER, SENDER, STEP, keep, within};

const TURNS: u32 = 60;
const FRAMES: u16 = 200;

pub(crate) fn residue(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, _) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let mut turns = Vec::new();
    for turn in 0..TURNS {
        let posted = cx.device(SENDER)?.post(Burst {
            to: To::Receiver { length: 1_000 },
            frames: FRAMES,
            gap_micros: 0,
            rate: Rate::Ofdm6M,
        })?;
        let turned = cx.device(RECEIVER)?.call(
            Turn {
                millis: 50,
                kind: TurnKind::Restart,
            },
            within(400),
        )?;
        let sent = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
        if !matches!(turned, Turned::Turned { .. }) {
            return Err(Failure::Fail(format!("turn {turn}: {turned:?}")));
        }
        turns.push(serde_json::json!({ "turned": turned, "sent": sent }));
    }
    let words = cx.device(RECEIVER)?.call(ResetWords, STEP)?;
    keep(cx, RECEIVER, "residue", &words);
    keep(cx, RECEIVER, "residue-turns", &turns);
    match words {
        ResetWordsRead::Read { residue, .. }
            if residue.descriptors[1..] == [residue.descriptors[0]; 3]
                && residue.buffers[1..] == [residue.buffers[0]; 3] =>
        {
            Ok(())
        }
        other => Err(Failure::Fail(format!("{other:?}"))),
    }
}
