//! How many times the MAC sends a single that no station acknowledges
//! (`tasks/712`): the sender's singles to an address no board holds, each
//! awaited to its ACK timeout, the receiver's MAC counting the unicast
//! frames of other stations meanwhile. The same number of singles to the
//! receiver itself, which that counter does not count, shows the air's own.

use oer_hil_services_radio_pair::{FrameEnd, Record, SentOne, Single, Window, Windowed};
use oer_tools_hil_harness::{Cx, Failure};

use crate::figures::mac;
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// The singles of each part, and their length.
const FRAMES: u16 = 200;
const LENGTH: u16 = 1_000;
/// The window that outlasts a part's singles: without one the receiver
/// gives no buffer back and stops receiving. Both parts take the same, so
/// the air's own is counted over the same time.
const WINDOW_MS: u32 = 4_000;
/// An individual, locally administered address no board holds.
const NOBODY: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x01];

/// One part's ends and what the receiver counted over it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
struct Part {
    acknowledged: u16,
    ack_timeouts: u16,
    other: u16,
    /// The unicast frames of other stations the receiver's MAC counted.
    other_unicast: u16,
}

/// The case.
pub(crate) fn silent(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    let answered = part(cx, station)?;
    let silent = part(cx, NOBODY)?;
    stop_receiver(cx)?;
    let failed = verdict(silent, answered);
    keep(
        cx,
        RECEIVER,
        "silent",
        &serde_json::json!({
            "frames": FRAMES,
            "silent": silent,
            "answered": answered,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// [`FRAMES`] singles to `to`, each awaited, inside one receive window.
fn part(cx: &mut Cx<'_>, to: [u8; 6]) -> Result<Part, Failure> {
    target(cx, to)?;
    let mut part = Part::default();
    let (before, _) = mac(cx)?;
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: WINDOW_MS,
        record: Record::Counts,
    })?;
    for _ in 0..FRAMES {
        let cell = match cx.device(SENDER)?.call(Single { length: LENGTH }, STEP)? {
            SentOne::Ended { end } => match end {
                FrameEnd::Acknowledged => &mut part.acknowledged,
                FrameEnd::AckTimeout => &mut part.ack_timeouts,
                _ => &mut part.other,
            },
            other => return Err(Failure::Fail(format!("sender: single: {other:?}"))),
        };
        *cell = cell.saturating_add(1);
    }
    match cx.device(RECEIVER)?.wait(posted, within(WINDOW_MS))? {
        Windowed::Counted { .. } => {}
        other => return Err(Failure::Fail(format!("receiver: window: {other:?}"))),
    }
    let (after, _) = mac(cx)?;
    // The hardware's counter wraps.
    part.other_unicast = after.other_unicast.wrapping_sub(before.other_unicast);
    Ok(part)
}

/// The verdict: every single to nobody ended with an ACK timeout, the
/// receiver received (it acknowledged nine tenths of its own singles), and
/// it counted one frame a single beyond the air's own. A second sending of
/// each single adds [`FRAMES`]; half of that is left for what the receiver
/// misses and for the air's change between the parts.
fn verdict(silent: Part, answered: Part) -> Vec<String> {
    let mut failed = Vec::new();
    if silent.ack_timeouts != FRAMES {
        failed.push(format!(
            "singles to nobody: {silent:?}, {FRAMES} ACK timeouts"
        ));
    }
    if answered.acknowledged < FRAMES - FRAMES / 10 {
        failed.push(format!(
            "singles to the receiver: {answered:?}, nine tenths of {FRAMES} acknowledged"
        ));
    }
    let own = answered.other_unicast;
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

    /// The singles to nobody with `other_unicast` counted.
    fn silent(other_unicast: u16) -> Part {
        Part {
            ack_timeouts: FRAMES,
            other_unicast,
            ..Part::default()
        }
    }

    /// The singles to the receiver, `other_unicast` the air's own.
    fn answered(other_unicast: u16) -> Part {
        Part {
            acknowledged: FRAMES,
            other_unicast,
            ..Part::default()
        }
    }

    #[test]
    fn one_frame_a_single_beyond_the_airs_own_passes() {
        assert_eq!(
            verdict(silent(FRAMES + 30), answered(30)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_single_repeated_by_the_mac_fails() {
        let failed = verdict(silent(2 * FRAMES), answered(0));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].starts_with("400 frames of other stations"),
            "{failed:?}"
        );
    }

    #[test]
    fn frames_the_receiver_did_not_count_fail() {
        let failed = verdict(silent(0), answered(0));
        assert_eq!(failed.len(), 1, "{failed:?}");
    }

    #[test]
    fn a_single_to_nobody_acknowledged_fails() {
        let mut part = silent(FRAMES);
        part.ack_timeouts -= 1;
        part.acknowledged = 1;
        let failed = verdict(part, answered(0));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("singles to nobody"), "{failed:?}");
    }
}
