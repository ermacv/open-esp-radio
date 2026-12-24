//! How many times the MAC sends a single that no station acknowledges:
//! a burst of the sender's singles to an address no board
//! holds, the receiver's MAC counting the unicast frames of other stations
//! meanwhile. The same burst to the receiver itself stands beside it: it shows
//! that the pair hears each other, and it gives the air's own count, as many
//! of others' frames as the receiver hears while the pair's burst holds the
//! air.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{Burst, Bursted, MacCounters, Rate, To};

use crate::figures::{mac, stopped, window};
use crate::first_frame::{fresh_receiver, fresh_sender, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, keep, kept};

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
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
struct Part {
    ended: u16,
    acknowledged: u16,
    /// Given back by the queue's timeout.
    reclaimed: u16,
    /// The unicast frames of other stations.
    other_unicast: u16,
    /// The rounds in which the ring's keeper told an anomaly.
    indications: u32,
    /// The sender's units in the window.
    given: u32,
}

/// The case.
pub(crate) fn silent(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    let mut counters = Vec::new();
    let answered = part(cx, station, &mut counters)?;
    let silent = part(cx, NOBODY, &mut counters)?;
    let keeper = stopped(cx)?;
    let mut failed = verdict(answered, silent);
    failed.extend(kept(&keeper).err());
    keep(
        cx,
        RECEIVER,
        "silent",
        &serde_json::json!({
            "frames": FRAMES,
            "answered": answered,
            "silent": silent,
            "counters": counters,
            "keeper": keeper,
            "failed": failed,
        }),
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// One window: [`FRAMES`] singles to `to`. The MAC's counters before and
/// after go to `counters`.
fn part(
    cx: &mut Cx<'_>,
    to: [u8; 6],
    counters: &mut Vec<(MacCounters, MacCounters)>,
) -> Result<Part, Failure> {
    target(cx, to)?;
    let (before, _) = mac(cx)?;
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::Receiver { length: LENGTH },
        frames: FRAMES,
        gap_micros: 0,
        rate: Rate::Ofdm6M,
    })?;
    let (counts, _, _) = window(cx, WINDOW_MS)?;
    let (ended, acknowledged, reclaimed) =
        match cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))? {
            Bursted::Sent {
                ended,
                acknowledged,
                reclaimed,
                ..
            } => (ended, acknowledged, reclaimed),
            other => return Err(Failure::Fail(format!("sender: burst: {other:?}"))),
        };
    let (after, _) = mac(cx)?;
    counters.push((before, after));
    Ok(Part {
        ended,
        acknowledged,
        reclaimed,
        // The hardware's counter wraps.
        other_unicast: after.other_unicast.wrapping_sub(before.other_unicast),
        indications: counts.indications,
        given: counts.patterns,
    })
}

/// The verdict: every single to nobody ended, none acknowledged and none
/// given back by the queue's timeout; the receiver acknowledged nine tenths
/// of its own, which its ring gave, and a frame to nobody not once; no
/// window told an anomaly of the ring; and it counted one frame a single beyond the air's own, which
/// the burst to the receiver gave: a frame to the receiver is none of
/// another station's. A second sending of each single adds [`FRAMES`]; half of
/// that is left for what the receiver misses and for the air's change between
/// the parts.
fn verdict(answered: Part, silent: Part) -> Vec<String> {
    let mut failed = Vec::new();
    if (silent.ended, silent.acknowledged, silent.reclaimed) != (FRAMES, 0, 0) {
        failed.push(format!("singles to nobody: {silent:?}"));
    }
    if answered.acknowledged < FRAMES - FRAMES / 10 {
        failed.push(format!(
            "singles to the receiver: {answered:?}, nine tenths of {FRAMES} acknowledged"
        ));
    }
    // An ACK the sender missed leaves a unit more than it saw acknowledged.
    let of_its_own = u32::from(answered.acknowledged)..=u32::from(answered.ended);
    if !of_its_own.contains(&answered.given) || silent.given != 0 {
        failed.push(format!(
            "{} units given of {} acknowledged, {} of the frames to nobody",
            answered.given, answered.acknowledged, silent.given
        ));
    }
    if (answered.indications, silent.indications) != (0, 0) {
        failed.push(format!(
            "an anomaly of the ring told in {} and {} rounds",
            answered.indications, silent.indications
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

    /// The singles to the receiver, `acknowledged` of them, `other_unicast`
    /// the air's own.
    fn answered(acknowledged: u16, other_unicast: u16) -> Part {
        Part {
            ended: FRAMES,
            acknowledged,
            reclaimed: 0,
            other_unicast,
            indications: 0,
            given: u32::from(acknowledged),
        }
    }

    /// The singles to nobody with `other_unicast` counted.
    fn silent(other_unicast: u16) -> Part {
        Part {
            ended: FRAMES,
            acknowledged: 0,
            reclaimed: 0,
            other_unicast,
            indications: 0,
            given: 0,
        }
    }

    #[test]
    fn one_frame_a_single_beyond_the_airs_own_passes() {
        assert_eq!(
            verdict(answered(FRAMES, 30), silent(FRAMES + 30)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_single_repeated_by_the_mac_fails() {
        let failed = verdict(answered(FRAMES, 0), silent(2 * FRAMES));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].starts_with("400 frames of other stations"),
            "{failed:?}"
        );
    }

    /// The least and the most the receiver counted of 200 on the boards, over
    /// the air's own of their burst.
    #[test]
    fn what_the_boards_counted_passes() {
        for (own, counted) in [(111, 249), (46, 243)] {
            assert_eq!(
                verdict(answered(FRAMES, own), silent(counted)),
                Vec::<String>::new()
            );
        }
    }

    #[test]
    fn frames_the_receiver_did_not_count_fail() {
        let failed = verdict(answered(FRAMES, 0), silent(0));
        assert_eq!(failed.len(), 1, "{failed:?}");
    }

    #[test]
    fn a_ring_s_anomaly_and_a_unit_too_many_fail() {
        let mut part = silent(FRAMES);
        part.indications = 1;
        let failed = verdict(answered(FRAMES, 0), part);
        assert_eq!(failed, ["an anomaly of the ring told in 0 and 1 rounds"]);
        let mut part = silent(FRAMES);
        part.given = 1;
        assert_eq!(verdict(answered(FRAMES, 0), part).len(), 1);
    }

    #[test]
    fn a_receiver_that_does_not_hear_the_sender_fails() {
        let failed = verdict(answered(FRAMES / 2, 0), silent(FRAMES));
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
        let failed = verdict(answered(FRAMES, 0), part);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("singles to nobody"), "{failed:?}");
    }
}
