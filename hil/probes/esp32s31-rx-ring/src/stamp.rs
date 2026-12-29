//! Where hart 0's cycle counter stood, kept for whoever tells the span to it: the
//! chip's image takes them and the host tests them.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::{Reading, Ticks};

// ORDERING: Relaxed throughout: each word is the probe's diagnostic, written
// and taken on one hart, a preemption apart; it publishes no data with it.

/// A span of hart 0's cycles.
pub(crate) type Cycles = Ticks<HartCycles>;

/// Where the counter stood, or nothing. The lowest bit is set in a kept word,
/// so that zero is nothing: a kept reading is a cycle late at most.
pub(crate) struct Stamp(AtomicU32);

impl Stamp {
    pub(crate) const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// Keep `at`, over what is kept.
    pub(crate) fn set(&self, at: Reading<HartCycles>) {
        self.0.store(at.count() | 1, Relaxed);
    }

    /// Keep `at`, if nothing is kept.
    pub(crate) fn keep(&self, at: Reading<HartCycles>) {
        let _kept = self.0.compare_exchange(0, at.count() | 1, Relaxed, Relaxed);
    }

    /// What is kept, and nothing after it.
    pub(crate) fn take(&self) -> Option<Reading<HartCycles>> {
        match self.0.swap(0, Relaxed) {
            0 => None,
            word => Some(Reading::new(word)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_keeps_the_first_reading_or_the_last_as_it_is_asked() {
        let low = |count: u32| Reading::<HartCycles>::new(count);
        let stamp = Stamp::new();
        stamp.keep(low(0x11));
        stamp.keep(low(0x21));
        assert_eq!(stamp.take(), Some(low(0x11)), "kept over nothing alone");
        stamp.set(low(0x31));
        stamp.set(low(0x41));
        assert_eq!(stamp.take(), Some(low(0x41)), "set over what is kept");
        assert_eq!(stamp.take(), None);
    }
}
