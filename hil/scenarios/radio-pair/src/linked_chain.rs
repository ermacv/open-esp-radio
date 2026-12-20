//! `linked-chain` (tasks/701, the singles' run of bdb4b86e): the sender
//! built with `linked-chain` sends its frames to the receiver through the
//! engine's book over the HAL's queue device, each as a single. Each boot:
//! one burst of [`FRAMES`] MSDUs, more than the sender's three buffers,
//! inside one receive window. The sender keeps one frame once and sends it
//! again with Retry, and withdraws one from its first set of waiting
//! frames.
//!
//! The expectation, written before the run: the sender answers one
//! withdrawn, one retried, none without room, every send ended and
//! acknowledged, `FRAMES` sends (one withdrawn, one twice); the receiver counts as many
//! patterns as sends, one with Retry. A receiver that counts one fewer
//! with no Retry drops the duplicate in its MAC: a fact, recorded, not a
//! refutation of the form.

use oer_hil_services_radio_pair::{Burst, Bursted, Rate, Record, To, Window, Windowed};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, keep, within};

/// The boots.
const BOOTS: usize = 5;
/// Each burst's window.
const WINDOW_MS: u32 = 500;
/// A frame's octets.
const LENGTH: u16 = 100;
/// The MSDUs of a burst: more than the sender's buffers, so that each
/// descriptor is used again with its buffer's word written once.
const FRAMES: u16 = 64;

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
            Windowed::Counted {
                counts,
                patterns_retried,
                ..
            },
            Bursted::Sent {
                ended,
                acknowledged,
                reclaimed,
                retried,
                withdrawn,
                no_room,
                ..
            },
        ) => {
            // One MSDU withdrawn, one sent twice.
            let sends = frames;
            let duplicate_dropped =
                counts.patterns.checked_add(1) == Some(u32::from(sends)) && *patterns_retried == 0;
            let all_seen = counts.patterns == u32::from(sends) && *patterns_retried == 1;
            if *ended == sends
                && *acknowledged == sends
                && *reclaimed == 0
                && *retried == 1
                && *withdrawn == 1
                && *no_room == 0
                && (all_seen || duplicate_dropped)
                && counts.indications == 0
            {
                Ok(())
            } else {
                Err(format!(
                    "burst of {frames}: sent {sent:?}, patterns {} ({} retried), indications {}",
                    counts.patterns, *patterns_retried, counts.indications
                ))
            }
        }
        (windowed, sent) => Err(format!("burst of {frames}: {windowed:?}, {sent:?}")),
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
        let (verdict, record) = chain(cx, FRAMES)?;
        samples.push(record);
        if let Err(reason) = verdict {
            refuted.push(reason);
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
