//! `linked-chain` (tasks/701, the singles' run of bdb4b86e): the sender
//! built with `linked-chain` sends its frames to the receiver through the
//! engine's book over the HAL's queue device, each as a single. Each boot:
//! one burst of [`FRAMES`] MSDUs, more than the sender's three buffers,
//! inside one receive window. The sender keeps one frame once and sends it
//! again with Retry, and withdraws one from its first set of waiting
//! frames.
//!
//! The expectation, written before the run: the sender answers one
//! withdrawn, one retried, every send ended and
//! acknowledged, `FRAMES` sends (one withdrawn, one twice); the receiver counts as many
//! patterns as sends, one with Retry. A receiver that counts one fewer
//! with no Retry drops the duplicate in its MAC: a fact, recorded, not a
//! refutation of the form.
//!
//! `linked-aggregate` (tasks/701, the aggregate's note): one boot of the
//! singles' burst, then [`AGGREGATE_BOOTS`] boots of the same burst sent
//! as HT A-MPDUs of all the frames that wait ([`To::Aggregated`]), with
//! no Block Ack agreement. The expectation, written before the run: the
//! sender answers [`AGGREGATES`] chains for `FRAMES` frames, one withdrawn
//! and one retried, none reclaimed; the receiver counts at least as many
//! patterns as frames sent. The completions' status, the patterns past
//! the frames and those with Retry are recorded for the note.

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

/// The boots of aggregates after the singles' boot.
const AGGREGATE_BOOTS: usize = 4;
/// The chains of an aggregated burst of `FRAMES`: after the withdrawal two
/// frames wait, then the kept one and two new; every chain after the
/// first takes the three buffers, the last what is left: 2 + 20 × 3 + 2.
const AGGREGATES: u16 = 22;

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

/// One aggregated burst of `frames` inside a window: its verdict and its
/// record.
fn aggregated(
    cx: &mut Cx<'_>,
    frames: u16,
) -> Result<(Result<(), String>, serde_json::Value), Failure> {
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::Aggregated { length: LENGTH },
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
                chains,
                reclaimed,
                retried,
                withdrawn,
                ..
            },
        ) => {
            if *ended == frames
                && *chains == AGGREGATES
                && *reclaimed == 0
                && *retried == 1
                && *withdrawn == 1
                && counts.patterns >= u32::from(frames)
                && counts.indications == 0
            {
                Ok(())
            } else {
                Err(format!(
                    "aggregated burst of {frames}: sent {sent:?}, patterns {}, indications {}",
                    counts.patterns, counts.indications
                ))
            }
        }
        (windowed, sent) => Err(format!(
            "aggregated burst of {frames}: {windowed:?}, {sent:?}"
        )),
    };
    let record = serde_json::json!({
        "frames": frames,
        "aggregated": true,
        "sent": sent,
        "window": windowed,
    });
    Ok((verdict, record))
}

/// How a boot's burst goes.
#[derive(Clone, Copy)]
enum Sends {
    Singles,
    Aggregated,
}

/// One boot: a fresh pair, one burst as `sends` says, the sender's stop.
fn boot(
    cx: &mut Cx<'_>,
    sends: Sends,
    samples: &mut Vec<serde_json::Value>,
    refuted: &mut Vec<String>,
) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let (verdict, record) = match sends {
        Sends::Singles => chain(cx, FRAMES)?,
        Sends::Aggregated => aggregated(cx, FRAMES)?,
    };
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
    Ok(())
}

pub(crate) fn linked_aggregate(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut samples = Vec::new();
    let mut refuted = Vec::new();
    boot(cx, Sends::Singles, &mut samples, &mut refuted)?;
    for _ in 0..AGGREGATE_BOOTS {
        boot(cx, Sends::Aggregated, &mut samples, &mut refuted)?;
    }
    keep(cx, SENDER, "linked-aggregate", &samples);
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}

pub(crate) fn linked_chain(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut samples = Vec::new();
    let mut refuted = Vec::new();
    for _ in 0..BOOTS {
        boot(cx, Sends::Singles, &mut samples, &mut refuted)?;
    }
    keep(cx, SENDER, "linked-chain", &samples);
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}
