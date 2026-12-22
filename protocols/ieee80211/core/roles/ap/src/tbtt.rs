//! The access point's TSF as its beacons follow it: its link to the owner's
//! clock and the schedule of the target beacon transmission times.

use core::num::NonZeroU64;

use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TsfDuration, TsfInstant};

/// A TSF on the owner's clock: where it began from zero. The two count the
/// same microseconds from there, since the owner takes the moment anew at
/// each start of the TSF; no drift is carried.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TsfLink {
    zero: Instant,
}

impl TsfLink {
    /// The TSF that restarted from zero at `now`.
    pub const fn started(now: Instant) -> Self {
        Self { zero: now }
    }

    /// The TSF's value at `now`.
    pub const fn tsf(self, now: Instant) -> TsfInstant {
        TsfInstant::from_micros(now.saturating_duration_since(self.zero).as_micros())
    }

    /// When the TSF is at `at`.
    pub const fn owner(self, at: TsfInstant) -> Instant {
        self.zero
            .saturating_add(Duration::from_micros(at.as_micros()))
    }
}

/// Advance the beacon schedule `due + k * interval` (`k >= 1`) to the first
/// target beacon transmission time not before `now`.
///
/// This is the closed-form equivalent of the vendor loop that adds
/// `interval` at least once and then until the next tick is at most one
/// interval ahead of `now`. It performs no catch-up loop. The vendor counts
/// in a wrapping `u32` microsecond tick; on the `u64` axis a cursor ahead of
/// `now` advances by exactly one interval instead of wrapping around.
///
/// Returns `None` past the end of time.
pub fn next_tbtt(due: TsfInstant, interval: BeaconInterval, now: TsfInstant) -> Option<TsfInstant> {
    let late = now.as_micros().saturating_sub(due.as_micros());
    // The vendor's body always adds once, but an exact interval multiple may
    // stop at zero remaining distance.
    let steps = match NonZeroU64::new(late) {
        Some(late) => late.div_ceil(interval.micros()),
        None => NonZeroU64::MIN,
    };
    due.checked_add(TsfDuration::from_micros(
        interval.micros().get().checked_mul(steps.get())?,
    ))
}

#[cfg(test)]
mod tests;
