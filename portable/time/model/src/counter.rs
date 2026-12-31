//! A settle counter that jumps, as a preemption makes it, and the
//! observation settle over it: what a wait's own start is checked with.

use core::cell::Cell;

use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;

/// The observation settle's limit, 20 µs.
pub const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
    Some(limit) => limit,
    None => panic!("the observation settle limit is within the settle bound"),
};

/// A counter a cycle a microsecond that moves a microsecond at each sample
/// and 100 µs at its `at`th sample (from one), as a preemption there would
/// make it; `at` zero never jumps.
#[derive(Default)]
pub struct Jumping {
    at: u32,
    samples: Cell<u32>,
    now: Cell<u32>,
}

impl Jumping {
    /// A counter that jumps at its `at`th sample.
    #[must_use]
    pub const fn at(at: u32) -> Self {
        Self {
            at,
            samples: Cell::new(0),
            now: Cell::new(0),
        }
    }

    /// The samples taken so far.
    pub fn samples(&self) -> u32 {
        self.samples.get()
    }

    /// The observation settle on this counter.
    pub const fn settle(&self) -> Settle<'_, Self> {
        Settle::new(LIMIT, self)
    }
}

impl SettleCounter for Jumping {
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        let sample = self.samples.get().wrapping_add(1);
        self.samples.set(sample);
        let step = if sample == self.at { 100 } else { 1 };
        self.now.set(self.now.get().wrapping_add(step));
        oer_portable_values_counter::Reading::new(self.now.get())
    }
}
