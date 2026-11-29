//! The chain over the whole ring, on the receiver built with `small-ring`
//! (six descriptors, 960 bytes above the floors). The sender's broadcast
//! Probe Request of 1 350 octets is stored over all six, its last the tail,
//! and the walker stands at the zero link: receive stops until the order
//! publishes the list anew (`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`). Each
//! time, a window by the order and the keeper as the product serves: the
//! chain given once, no anomaly; then addressed frames, each the sender
//! acknowledged given. On the ring of sixteen these cases are not in the
//! run (their group is for `receiver=small-ring`).

use oer_hil_services_radio_pair::{self as service, Burst, Bursted, Record, To, Window, Windowed};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, keep, within};

/// The broadcast over the whole ring of six.
const WHOLE: u16 = 1_350;
/// The addressed frames after each way out, and their octets.
const AFTER: u16 = 3;
const LENGTH: u16 = 100;
/// The frames the sender sends without a pause through a way out.
const THROUGH: u16 = 60;
/// A window by the order and the keeper.
const WINDOW_MS: u32 = 100;
const THROUGH_MS: u32 = 400;

/// One window's counts, or the window's failure as a verdict.
fn counted(windowed: &Windowed) -> Result<&service::Counts, String> {
    match windowed {
        Windowed::Counted { counts, .. } => Ok(counts),
        other => Err(format!("the window: {other:?}")),
    }
}

/// The way out of one window: the chain over the whole ring given, no
/// anomaly.
fn left(counts: &service::Counts) -> Result<(), String> {
    if counts.chains == 0 {
        return Err(format!("the whole-ring chain was not given: {counts:?}"));
    }
    if counts.length_anomalies != 0 || counts.doorbell_anomalies != 0 {
        return Err(format!("anomalies: {counts:?}"));
    }
    Ok(())
}

/// Every frame the sender acknowledged given, whole, no anomaly.
fn received(counts: &service::Counts, acknowledged: u16) -> Result<(), String> {
    if counts.patterns != u32::from(acknowledged) || counts.mismatched != 0 || counts.lengths != 0 {
        return Err(format!(
            "{} of the sender's frames given, {acknowledged} acknowledged: {counts:?}",
            counts.patterns
        ));
    }
    if counts.length_anomalies != 0 || counts.doorbell_anomalies != 0 {
        return Err(format!("anomalies: {counts:?}"));
    }
    Ok(())
}

fn window(cx: &mut Cx<'_>, millis: u32) -> Result<Windowed, Failure> {
    cx.device(RECEIVER)?.call(
        Window {
            millis,
            record: Record::Counts,
        },
        within(millis),
    )
}

fn broadcast(cx: &mut Cx<'_>) -> Result<Bursted, Failure> {
    cx.device(SENDER)?.call(
        Burst {
            to: To::ProbeRequest { length: WHOLE },
            frames: 1,
            gap_micros: 0,
        },
        burst_bound(1),
    )
}

/// How the addressed frames go after the state is made.
#[derive(Clone, Copy)]
enum Frames {
    /// Three after the way out.
    After,
    /// Sent without a pause through the way out.
    Through,
}

/// `times` states made and left in one life of the ring, each followed by
/// addressed frames as `frames` says; the samples kept under `name`.
fn ways(cx: &mut Cx<'_>, name: &str, times: usize, frames: Frames) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    stop_receiver(cx)?;
    target(cx, station)?;
    fresh_receiver(cx, sender)?;
    let mut refuted = Vec::new();
    for time in 0..times {
        let mut record = serde_json::Map::new();
        let stepped = once(cx, frames, &mut record);
        // Kept as soon as it is made, a failed step's included.
        keep(cx, RECEIVER, &format!("{name}/{time}"), &record);
        if let Err(reason) = stepped? {
            refuted.push(format!("time {time}: {reason}"));
        }
    }
    stop_receiver(cx)?;
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}

/// One state made and left, its steps into `record` as they are made: the
/// verdict, or the step that failed.
fn once(
    cx: &mut Cx<'_>,
    frames: Frames,
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<Result<(), String>, Failure> {
    let mut put = |key: &str, value: serde_json::Value| {
        record.insert(key.to_owned(), value);
    };
    let long = broadcast(cx)?;
    put("long", serde_json::to_value(long).unwrap_or_default());
    let (out, sent, given) = match frames {
        Frames::After => {
            let out = window(cx, WINDOW_MS)?;
            put("out", serde_json::to_value(&out).unwrap_or_default());
            let sent: Bursted = cx.device(SENDER)?.call(
                Burst {
                    to: To::Receiver { length: LENGTH },
                    frames: AFTER,
                    gap_micros: 0,
                },
                burst_bound(AFTER),
            )?;
            put("sent", serde_json::to_value(sent).unwrap_or_default());
            (Some(out), sent, window(cx, WINDOW_MS)?)
        }
        Frames::Through => {
            let posted = cx.device(SENDER)?.post(Burst {
                to: To::Receiver { length: LENGTH },
                frames: THROUGH,
                gap_micros: 0,
            })?;
            let given = window(cx, THROUGH_MS)?;
            put("given", serde_json::to_value(&given).unwrap_or_default());
            let sent: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(THROUGH))?;
            put("sent", serde_json::to_value(sent).unwrap_or_default());
            (None, sent, given)
        }
    };
    put("given", serde_json::to_value(&given).unwrap_or_default());
    let verdict = (|| -> Result<(), String> {
        let Bursted::Sent { acknowledged, .. } = sent else {
            return Err(format!("the sender: {sent:?}"));
        };
        match &out {
            Some(out) => {
                left(counted(out)?)?;
                if acknowledged != AFTER {
                    return Err(format!("{acknowledged} of {AFTER} acknowledged"));
                }
                received(counted(&given)?, acknowledged)
            }
            None => {
                let counts = counted(&given)?;
                left(counts)?;
                received(counts, acknowledged)
            }
        }
    })();
    put(
        "verdict",
        serde_json::to_value(verdict.as_ref().err()).unwrap_or_default(),
    );
    Ok(verdict)
}

/// The standing case: three times in one life of the ring.
pub(crate) fn whole_list(cx: &mut Cx<'_>) -> Result<(), Failure> {
    ways(cx, "whole-list", 3, Frames::After)
}

/// Thirty times in one life of the ring.
pub(crate) fn whole_list_thirty(cx: &mut Cx<'_>) -> Result<(), Failure> {
    ways(cx, "whole-list-thirty", 30, Frames::After)
}

/// Ten times with the sender sending without a pause through the way out.
pub(crate) fn whole_list_through(cx: &mut Cx<'_>) -> Result<(), Failure> {
    ways(cx, "whole-list-through", 10, Frames::Through)
}

/// The diagnosis of a republication that does not restart receive (this
/// branch is not merged): lives of the ring, each after a fresh boot of the
/// receiver, of turns each read raw after its windows; at a life's first
/// turn whose frames are not acknowledged, the doorbell alone between reads.
const LIVES: usize = 5;
const TURNS: usize = 40;

/// Whether a life of the ring has had a turn whose frames were not all
/// acknowledged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Life {
    Whole,
    Failed,
}

fn look(cx: &mut Cx<'_>) -> Result<serde_json::Value, Failure> {
    let looked: service::Looked = cx
        .device(RECEIVER)?
        .call(service::Look { floor_of: 0 }, crate::STEP)?;
    Ok(serde_json::to_value(looked).unwrap_or_default())
}

/// Three addressed frames of 100 octets, each awaited alone: their ends, and
/// how many were acknowledged.
fn three(cx: &mut Cx<'_>) -> Result<(serde_json::Value, u16), Failure> {
    let mut ends = Vec::new();
    let mut acknowledged = 0_u16;
    for _ in 0..AFTER {
        let sent: service::SentOne = cx
            .device(SENDER)?
            .call(service::Single { length: LENGTH }, crate::STEP)?;
        if let service::SentOne::Ended { status: 0 } = sent {
            acknowledged = acknowledged.saturating_add(1);
        }
        ends.push(serde_json::to_value(sent).unwrap_or_default());
    }
    Ok((serde_json::Value::Array(ends), acknowledged))
}

/// One turn into `record`; whether its frames were all acknowledged.
fn diagnosed(
    cx: &mut Cx<'_>,
    life: Life,
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<bool, Failure> {
    let long = broadcast(cx)?;
    record.insert(
        "long".to_owned(),
        serde_json::to_value(long).unwrap_or_default(),
    );
    let out = window(cx, WINDOW_MS)?;
    record.insert(
        "out".to_owned(),
        serde_json::to_value(&out).unwrap_or_default(),
    );
    record.insert("look-out".to_owned(), look(cx)?);
    let (ends, acknowledged) = three(cx)?;
    record.insert("sent".to_owned(), ends);
    let given = window(cx, WINDOW_MS)?;
    record.insert(
        "given".to_owned(),
        serde_json::to_value(&given).unwrap_or_default(),
    );
    record.insert("look-given".to_owned(), look(cx)?);
    let whole = acknowledged == AFTER;
    if !whole && life == Life::Whole {
        record.insert("failure-look".to_owned(), look(cx)?);
        let rung: service::Acted = cx.device(RECEIVER)?.call(
            service::Act {
                act: service::Acting::Ring,
                floor_of: 0,
            },
            crate::STEP,
        )?;
        record.insert(
            "ring".to_owned(),
            serde_json::to_value(&rung).unwrap_or_default(),
        );
        record.insert("ring-look".to_owned(), look(cx)?);
        let (ends, _) = three(cx)?;
        record.insert("ring-sent".to_owned(), ends);
        record.insert("ring-sent-look".to_owned(), look(cx)?);
    }
    Ok(whole)
}

/// `whole-list-diagnosis`: the lives and their turns, every turn kept as it
/// is made; it decides nothing, and fails only when a step does.
pub(crate) fn whole_list_diagnosis(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    stop_receiver(cx)?;
    target(cx, station)?;
    for life in 0..LIVES {
        fresh_receiver(cx, sender)?;
        let mut state = Life::Whole;
        for turn in 0..TURNS {
            let mut record = serde_json::Map::new();
            let stepped = diagnosed(cx, state, &mut record);
            keep(
                cx,
                RECEIVER,
                &format!("whole-list-diagnosis/{life}/{turn}"),
                &record,
            );
            if !stepped? {
                state = Life::Failed;
            }
        }
        stop_receiver(cx)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(chains: u32, patterns: u32) -> service::Counts {
        service::Counts {
            chains,
            patterns,
            ..service::Counts::default()
        }
    }

    #[test]
    fn the_way_out_is_the_chain_given_with_no_anomaly() {
        assert_eq!(left(&counts(1, 0)), Ok(()));
        assert!(left(&counts(0, 0)).is_err(), "the chain not given");
        let anomaly = service::Counts {
            doorbell_anomalies: 1,
            ..counts(1, 0)
        };
        assert!(left(&anomaly).is_err());
    }

    #[test]
    fn receive_is_every_acknowledged_frame_given_whole() {
        assert_eq!(received(&counts(0, 3), 3), Ok(()));
        assert!(received(&counts(0, 2), 3).is_err(), "a frame lost");
        let broken = service::Counts {
            mismatched: 1,
            ..counts(0, 3)
        };
        assert!(received(&broken, 3).is_err());
    }

    #[test]
    fn the_whole_ring_broadcast_spans_the_six_descriptors() {
        let bytes = (64 + usize::from(WHOLE)).div_ceil(4) * 4;
        assert_eq!(bytes.div_ceil(256), 6);
    }
}
