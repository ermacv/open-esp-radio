//! How many times the MAC sends a single that no station acknowledges
//! (`tasks/712`): a burst of the sender's singles to an address no board
//! holds, the receiver's MAC counting the unicast frames of other stations
//! meanwhile. Two parts of the same length stand beside it: the sender
//! quiet, which gives the air's own count, and the same burst to the
//! receiver itself, which shows that the pair hears each other.

use oer_hil_services_radio_pair::{Burst, Bursted, MacCounters, Rate, To};
use oer_tools_hil_harness::{Cx, Failure};

use crate::figures::{mac, window};
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, keep};

/// The singles of a burst, and their length.
const FRAMES: u16 = 200;
const LENGTH: u16 = 1_000;
/// Every part's window. It outlasts the burst: a single of
/// [`LENGTH`] octets takes about 1.6 ms at 6 Mb/s with its wait.
const WINDOW_MS: u32 = 1_500;
/// An individual, locally administered address no board holds.
const NOBODY: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x01];

/// One part: what the sender's burst ended with, and what the receiver's
/// MAC counted over the window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
struct Part {
    ended: u16,
    acknowledged: u16,
    /// Given back by the queue's timeout.
    reclaimed: u16,
    /// The unicast frames of other stations.
    other_unicast: u16,
}

/// The case.
pub(crate) fn silent(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    let mut counters = Vec::new();
    let quiet = part(cx, None, &mut counters)?;
    let answered = part(cx, Some(station), &mut counters)?;
    let silent = part(cx, Some(NOBODY), &mut counters)?;
    stop_receiver(cx)?;
    let failed = verdict(quiet, answered, silent);
    keep(
        cx,
        RECEIVER,
        "silent",
        &serde_json::json!({
            "frames": FRAMES,
            "quiet": quiet,
            "answered": answered,
            "silent": silent,
            "counters": counters,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// One window: [`FRAMES`] singles to `to`, or the sender quiet. The MAC's
/// counters before and after go to `counters`.
fn part(
    cx: &mut Cx<'_>,
    to: Option<[u8; 6]>,
    counters: &mut Vec<(MacCounters, MacCounters)>,
) -> Result<Part, Failure> {
    if let Some(to) = to {
        target(cx, to)?;
    }
    let (before, _) = mac(cx)?;
    let posted = match to {
        Some(_) => Some(cx.device(SENDER)?.post(Burst {
            to: To::Receiver { length: LENGTH },
            frames: FRAMES,
            gap_micros: 0,
            rate: Rate::Ofdm6M,
        })?),
        None => None,
    };
    window(cx, WINDOW_MS)?;
    let mut part = Part::default();
    if let Some(posted) = posted {
        match cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))? {
            Bursted::Sent {
                ended,
                acknowledged,
                reclaimed,
                ..
            } => {
                part.ended = ended;
                part.acknowledged = acknowledged;
                part.reclaimed = reclaimed;
            }
            other => return Err(Failure::Fail(format!("sender: burst: {other:?}"))),
        }
    }
    let (after, _) = mac(cx)?;
    // The hardware's counter wraps.
    part.other_unicast = after.other_unicast.wrapping_sub(before.other_unicast);
    counters.push((before, after));
    Ok(part)
}

/// The verdict: every single to nobody ended, none acknowledged and none
/// given back by the queue's timeout; the receiver acknowledged nine tenths
/// of its own; and it counted one frame a single beyond the air's own. A
/// second sending of each single adds [`FRAMES`]; half of that is left for
/// what the receiver misses and for the air's change between the parts.
fn verdict(quiet: Part, answered: Part, silent: Part) -> Vec<String> {
    let mut failed = Vec::new();
    if (silent.ended, silent.acknowledged, silent.reclaimed) != (FRAMES, 0, 0) {
        failed.push(format!("singles to nobody: {silent:?}"));
    }
    if answered.acknowledged < FRAMES - FRAMES / 10 {
        failed.push(format!(
            "singles to the receiver: {answered:?}, nine tenths of {FRAMES} acknowledged"
        ));
    }
    let own = quiet.other_unicast;
    let once = own.saturating_add(FRAMES);
    if silent.other_unicast.abs_diff(once) > FRAMES / 2 {
        failed.push(format!(
            "{} frames of other stations for {FRAMES} singles, {own} the air's own",
            silent.other_unicast
        ));
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sender quiet, `other_unicast` the air's own.
    fn quiet(other_unicast: u16) -> Part {
        Part {
            other_unicast,
            ..Part::default()
        }
    }

    /// The singles to the receiver, `acknowledged` of them.
    fn answered(acknowledged: u16) -> Part {
        Part {
            ended: FRAMES,
            acknowledged,
            ..Part::default()
        }
    }

    /// The singles to nobody with `other_unicast` counted.
    fn silent(other_unicast: u16) -> Part {
        Part {
            ended: FRAMES,
            other_unicast,
            ..Part::default()
        }
    }

    #[test]
    fn one_frame_a_single_beyond_the_airs_own_passes() {
        assert_eq!(
            verdict(quiet(30), answered(FRAMES), silent(FRAMES + 30)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_single_repeated_by_the_mac_fails() {
        let failed = verdict(quiet(0), answered(FRAMES), silent(2 * FRAMES));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].starts_with("400 frames of other stations"),
            "{failed:?}"
        );
    }

    #[test]
    fn frames_the_receiver_did_not_count_fail() {
        let failed = verdict(quiet(0), answered(FRAMES), silent(0));
        assert_eq!(failed.len(), 1, "{failed:?}");
    }

    #[test]
    fn a_receiver_that_does_not_hear_the_sender_fails() {
        let failed = verdict(quiet(0), answered(FRAMES / 2), silent(FRAMES));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].starts_with("singles to the receiver"),
            "{failed:?}"
        );
    }

    #[test]
    fn a_single_to_nobody_acknowledged_fails() {
        let mut part = silent(FRAMES);
        part.acknowledged = 1;
        let failed = verdict(quiet(0), answered(FRAMES), part);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("singles to nobody"), "{failed:?}");
    }
}
