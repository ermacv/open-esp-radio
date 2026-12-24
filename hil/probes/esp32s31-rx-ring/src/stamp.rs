//! Where hart 0's cycle counter stood, kept for whoever tells the span to it: the
//! chip's image takes them and the host tests them.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::{Reading, Ticks};

// ORDERING: Relaxed throughout: each word is the probe's diagnostic, written
// and taken on one hart, a preemption apart; it publishes no data with it.

/// A span of hart 0's cycles.
pub(crate) type Cycles = Ticks<HartCycles>;

/// `span` as a cell keeps it: one past the word is the longest a word holds.
pub(crate) fn held(span: Ticks<HartCycles, u64>) -> Cycles {
    span.narrow().unwrap_or(Cycles::MAX)
}

// ORDERING: Relaxed throughout: each word is the probe's diagnostic, written
// and taken on one hart, a preemption apart; it publishes no data with it.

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

/// Where the counter stood whole, or nothing: for a span that may outlast the
/// 13.4 seconds of its low word. Two words, so one context alone may reach it.
pub(crate) struct LongStamp {
    low: Stamp,
    high: AtomicU32,
}

impl LongStamp {
    pub(crate) const fn new() -> Self {
        Self {
            low: Stamp::new(),
            high: AtomicU32::new(0),
        }
    }

    /// Keep `at`, if nothing is kept.
    pub(crate) fn keep(&self, at: Reading<HartCycles, u64>) {
        if self.low.0.load(Relaxed) == 0 {
            self.low.set(at.low());
            self.high.store(high(at), Relaxed);
        }
    }

    /// What is kept, and nothing after it.
    pub(crate) fn take(&self) -> Option<Reading<HartCycles, u64>> {
        let low = self.low.take()?;
        let high = self.high.load(Relaxed);
        Some(Reading::new(
            (u64::from(high) << u32::BITS) | u64::from(low.count()),
        ))
    }
}

/// The counter's high word.
fn high(at: Reading<HartCycles, u64>) -> u32 {
    let [.., a, b, c, d] = (at.count() >> u32::BITS).to_be_bytes();
    u32::from_be_bytes([a, b, c, d])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(count: u64) -> Reading<HartCycles, u64> {
        Reading::new(count)
    }

    #[test]
    fn a_long_stamp_tells_a_span_up_to_the_word_and_one_past_it_as_the_longest() {
        const WORD: u64 = 1 << u32::BITS;
        // An odd count is kept as it is; the high word is not zero.
        const KEPT: u64 = 3 * WORD + 0x1235;
        for (passed, told) in [
            (1, 1),
            (WORD - 1, u32::MAX),
            (WORD, u32::MAX),
            (WORD + 1, u32::MAX),
            (20 * WORD, u32::MAX),
        ] {
            let stamp = LongStamp::new();
            stamp.keep(at(KEPT));
            let kept = stamp.take().expect("the stamp keeps a reading");
            let span = at(KEPT + passed).since(kept);
            assert_eq!(span, Ticks::new(passed));
            assert_eq!(held(span), Cycles::new(told), "{passed}");
            assert!(stamp.take().is_none(), "taken once");
        }
    }

    #[test]
    fn a_long_stamp_keeps_its_first_reading_a_cycle_late_at_most() {
        let stamp = LongStamp::new();
        assert!(stamp.take().is_none());
        stamp.keep(at(0x7_0000_0010));
        stamp.keep(at(0x9_0000_0020));
        assert_eq!(stamp.take(), Some(at(0x7_0000_0011)));
    }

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
