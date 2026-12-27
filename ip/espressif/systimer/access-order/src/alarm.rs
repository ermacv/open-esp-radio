//! An alarm of the system timer: a comparator that stays enabled from the timer's start on,
//! and whose user loads one target after another. Its enables lie in words that the
//! comparators share, so they are written once, by the start; the target and its load are
//! the comparator's own.
//!
//! What the hardware does with a target loaded so (SOURCE(esp32s31):
//! `HW33_S31_SYSTIMER_LOAD_20261123`): an alarm is an edge of the comparison, so a target
//! that the counter has passed raises nothing where the one before it was reached; the load
//! takes effect 6 to 8 counts after its strobe; and while the two words of a target change,
//! a mixture of the old and the new may raise at the strobe. So [`arm`] reads the counter
//! after the load and says itself what the alarm may not, and an alarm that finds nothing
//! due is nobody's fault. Two harts that load a comparator each at one instant do not disturb one
//! another (`HW_S31_SYSTIMER_OWN_ALARMS_20261225`: a million waits a hart, none lost).

use crate::{Count, CounterLatch, Counts, count};

/// A comparator's own words: its target and its load.
pub trait AlarmTarget {
    /// Write the target, then strobe its load. The comparator stays enabled.
    fn load(&mut self, at: Count);
}

/// A comparator's interrupt, which its handler holds.
pub trait AlarmPart {
    /// The target of the same comparator.
    type Target: AlarmTarget;
    /// Strobe the comparator's acknowledgement bit alone.
    fn acknowledge(&mut self);
}

/// How a target stands once it is loaded.
#[must_use = "a target that is due raises no alarm for certain"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Loaded {
    /// Ahead: its alarm comes.
    Ahead,
    /// Passed, or too near for its alarm to be certain: it is due now.
    Due,
}

/// A target nearer than this is due: twice the longest that a load takes to take effect.
///
/// SOURCE(esp32s31): `HW33_S31_SYSTIMER_LOAD_20261123`: 6 to 8 counts.
pub const NEAR: Counts = Counts::new(16);

/// How far ahead a target lies that stands for none: two years at 16 MHz. A comparator takes
/// one up to 2^51 + 2^40 counts ahead for a coming one (the same record), and its alarm finds
/// nothing due.
const FAR: Counts = Counts::new(1 << 50);

/// Load `at` in `target`, and say whether its alarm is still to come.
pub fn arm(target: &mut impl AlarmTarget, latch: &impl CounterLatch, at: Count) -> Loaded {
    target.load(at);
    let now = count(latch);
    if at.count() < now.after(NEAR).count() {
        Loaded::Due
    } else {
        Loaded::Ahead
    }
}

/// Load a target that stands for none.
pub fn silence(target: &mut impl AlarmTarget, latch: &impl CounterLatch) {
    target.load(count(latch).after(FAR));
}

#[cfg(test)]
mod tests;
