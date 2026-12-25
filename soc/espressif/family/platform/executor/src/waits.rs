//! One executor's deadlines, a cell a task, and what its comparator holds of them.
//!
//! The cells lie in the frame of the program that runs the executor: its tasks write them
//! while they are polled ([`Timer`](crate::Timer)), and the executor reads them between its
//! polls, so nobody else reaches them and nothing guards them.

use core::cell::Cell;

use oer_soc_espressif_family_drivers_system_timer::{
    AlarmTarget, Count, CounterLatch, Loaded, arm, silence,
};

use crate::task::MAX_TASKS;

/// The word of a task without a deadline: no reading of the counter, which has 52 bits.
const NO_DEADLINE: Count = Count::new(u64::MAX);

/// One executor's deadlines: a place in the frame of who runs it.
///
/// It is not `Sync`, so it never leaves the executor's hart while a timer borrows it:
///
/// ```compile_fail,E0277
/// fn elsewhere<T: Sync>(_: T) {}
/// elsewhere(oer_soc_espressif_family_platform_executor::Waits::new());
/// ```
pub struct Waits([Cell<Count>; MAX_TASKS as usize]);

impl Waits {
    /// No task waits.
    pub const fn new() -> Self {
        Self([const { Cell::new(NO_DEADLINE) }; MAX_TASKS as usize])
    }

    /// Wake task `index` at `at`, or at its earlier deadline.
    pub(crate) fn wake_at(&self, index: u8, at: Count) {
        // A task's index lies below the most tasks an executor has.
        if let Some(deadline) = self.0.get(usize::from(index))
            && at.count() < deadline.get().count()
        {
            deadline.set(at);
        }
    }

    /// No task waits, as in the new place.
    pub(crate) fn clear(&self) {
        for deadline in &self.0 {
            deadline.set(NO_DEADLINE);
        }
    }

    /// Give each task whose deadline has come by `now` to `wake`, its deadline gone.
    pub(crate) fn take_due(&self, now: Count, mut wake: impl FnMut(u8)) {
        for (index, deadline) in (0..MAX_TASKS).zip(&self.0) {
            if deadline.get().count() <= now.count() {
                deadline.set(NO_DEADLINE);
                wake(index);
            }
        }
    }

    /// The earliest deadline there is.
    pub(crate) fn earliest(&self) -> Option<Count> {
        self.0
            .iter()
            .map(Cell::get)
            .filter(|deadline| deadline.count() != NO_DEADLINE.count())
            .min_by_key(|deadline| deadline.count())
    }
}

/// What an executor's comparator holds.
#[derive(Clone, Copy)]
pub(crate) enum Held {
    /// A target that stands for none.
    Far,
    /// This deadline, whose alarm is still to come.
    Coming(Count),
    /// Nothing to rely on: its alarm came, or may not come.
    Spent,
}

impl Held {
    /// After the comparator's alarm: whatever was loaded is loaded again.
    ///
    /// The deadline it was for may stand still. An alarm may come while a read of the
    /// counter that ended unverified gives a floor below the deadline: then nothing is due,
    /// the earliest deadline is the one loaded, and without this nobody would load it again.
    pub(crate) const fn came(&mut self) {
        *self = Self::Spent;
    }

    /// Have `target` hold the earliest of `waits`, at the end of a round. Where it says
    /// [`Loaded::Due`] the executor goes round again before it sleeps, and loads again.
    pub(crate) fn settle(
        &mut self,
        waits: &Waits,
        target: &mut impl AlarmTarget,
        latch: &impl CounterLatch,
    ) -> Settled {
        match (waits.earliest(), *self) {
            (None, Self::Far) => Settled::Kept,
            (Some(at), Self::Coming(held)) if at.count() == held.count() => Settled::Kept,
            (None, _) => {
                silence(target, latch);
                *self = Self::Far;
                Settled::Silenced
            }
            (Some(at), _) => {
                let loaded = arm(target, latch, at);
                *self = match loaded {
                    Loaded::Ahead => Self::Coming(at),
                    Loaded::Due => Self::Spent,
                };
                Settled::Loaded(at, loaded)
            }
        }
    }
}

/// What the end of a round did with the comparator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Settled {
    /// Nothing: it holds the earliest deadline already.
    Kept,
    /// It holds none.
    Silenced,
    /// It was given the earliest deadline.
    Loaded(Count, Loaded),
}

impl Settled {
    /// Whether the executor may sleep: whatever its tasks wait for, its alarm comes.
    pub(crate) const fn sleeps(self) -> bool {
        !matches!(self, Self::Loaded(_, Loaded::Due))
    }
}

impl Default for Waits {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
