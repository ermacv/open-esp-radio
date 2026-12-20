//! `linked-chain` (tasks/701, the trial of 94fd658e): the sender built with
//! `linked-chain` sends its frames to the receiver as chains of linked
//! buffers through the HAL's queue device. Each boot: one chain of one
//! frame, then one chain of three, each burst inside its own receive
//! window; the receiver counts the frames with their pattern.

use oer_hil_services_radio_pair::{Burst, Bursted, Rate, Record, To, Window, Windowed};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, keep, within};

/// The boots.
const BOOTS: usize = 5;
/// Each burst's window.
const WINDOW_MS: u32 = 200;
/// A frame's octets.
const LENGTH: u16 = 100;

/// One burst of `frames` inside a window: its verdict and its record.
fn chain(cx: &mut Cx<'_>, frames: u16) -> Result<(Result<(), String>, serde_json::Value), Failure> {
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::Receiver { length: LENGTH },
        frames,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    let windowed = cx.device(RECEIVER)?.call(
        Window {
            millis: WINDOW_MS,
            record: Record::Counts,
        },
        within(WINDOW_MS),
    )?;
    let sent: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(frames))?;
    let verdict = match (&windowed, &sent) {
        (
            Windowed::Counted { counts, .. },
            Bursted::Sent {
                ended,
                acknowledged,
                reclaimed,
                ..
            },
        ) => {
            if *ended == frames
                && *acknowledged == frames
                && *reclaimed == 0
                && counts.patterns == u32::from(frames)
                && counts.indications == 0
            {
                Ok(())
            } else {
                Err(format!(
                    "chain of {frames}: sent {sent:?}, patterns {}, indications {}",
                    counts.patterns, counts.indications
                ))
            }
        }
        (windowed, sent) => Err(format!("chain of {frames}: {windowed:?}, {sent:?}")),
    };
    let record = serde_json::json!({
        "frames": frames,
        "sent": sent,
        "window": windowed,
    });
    Ok((verdict, record))
}

pub(crate) fn linked_chain(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut samples = Vec::new();
    let mut refuted = Vec::new();
    for _ in 0..BOOTS {
        let sender = fresh_sender(cx, None)?;
        let station = fresh_receiver(cx, sender)?;
        target(cx, station)?;
        for frames in [1, 3] {
            let (verdict, record) = chain(cx, frames)?;
            samples.push(record);
            if let Err(reason) = verdict {
                refuted.push(reason);
            }
        }
        stop_receiver(cx)?;
        let stopped = cx
            .device(SENDER)?
            .call(oer_hil_services_radio_pair::Stop, crate::STEP)?;
        samples.push(serde_json::json!({ "sender_stop": stopped }));
        if !matches!(
            stopped,
            oer_hil_services_radio_pair::Stopped::Stopped { .. }
        ) {
            refuted.push(format!("the sender's stop: {stopped:?}"));
        }
    }
    keep(cx, SENDER, "linked-chain", &samples);
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}
