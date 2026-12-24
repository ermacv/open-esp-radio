//! The probe's cells of hart 0's cycle counter: where it stood, and the
//! spans between, kept in atomics between the MAC handler, the keeper and the
//! radio task. Every one of them runs on hart 0, so a reading put into a cell
//! there is one of the counter that takes it out.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::{Reading, Ticks};

/// A span of hart 0's cycles.
pub(crate) type Cycles = Ticks<HartCycles>;

/// `span` as a cell keeps it: one past the word is the longest a word holds.
pub(crate) fn held(span: Ticks<HartCycles, u64>) -> Cycles {
    span.narrow().unwrap_or(Cycles::MAX)
}

// ORDERING: Relaxed throughout: each word is the probe's diagnostic, written
// and taken on one hart, a preemption apart; it publishes no data with it.

/// A reading that one task of hart 0 hands another of the same hart: a reading
/// does not leave its hart by its type, and these two ends never do.
#[derive(Clone, Copy)]
pub(crate) struct Handed(u32);

impl Handed {
    pub(crate) const fn of(at: Reading<HartCycles>) -> Self {
        Self(at.count())
    }

    pub(crate) const fn reading(self) -> Reading<HartCycles> {
        Reading::new(self.0)
    }
}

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

/// The longest span since it was last taken, zero for none.
pub(crate) struct Longest(AtomicU32);

impl Longest {
    pub(crate) const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    pub(crate) fn with(&self, span: Cycles) {
        self.0.fetch_max(span.count(), Relaxed);
    }

    pub(crate) fn set(&self, span: Cycles) {
        self.0.store(span.count(), Relaxed);
    }

    pub(crate) fn get(&self) -> Cycles {
        Cycles::new(self.0.load(Relaxed))
    }

    pub(crate) fn take(&self) -> Cycles {
        Cycles::new(self.0.swap(0, Relaxed))
    }
}

/// The sum of spans since it was last taken, held at the word's end.
pub(crate) struct Sum(AtomicU32);

impl Sum {
    pub(crate) const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    pub(crate) fn with(&self, span: Cycles) {
        let _added = self.0.fetch_update(Relaxed, Relaxed, |was| {
            Some(Cycles::new(was).saturating_add(span).count())
        });
    }

    pub(crate) fn take(&self) -> Cycles {
        Cycles::new(self.0.swap(0, Relaxed))
    }
}

/// Spans between two events: how many, the shortest and the longest. A span
/// past the word counts as the longest a word holds.
pub(crate) struct Between {
    count: AtomicU32,
    shortest: AtomicU32,
    longest: Longest,
}

impl Between {
    pub(crate) const fn new() -> Self {
        Self {
            count: AtomicU32::new(0),
            shortest: AtomicU32::new(u32::MAX),
            longest: Longest::new(),
        }
    }

    pub(crate) fn with(&self, span: Cycles) {
        self.count.fetch_add(1, Relaxed);
        self.shortest.fetch_min(span.count(), Relaxed);
        self.longest.with(span);
    }

    /// The spans since the last take, for the record.
    pub(crate) fn take(&self) -> oer_hil_services_radio_pair::Spans {
        let count = self.count.swap(0, Relaxed);
        let shortest = self.shortest.swap(u32::MAX, Relaxed);
        oer_hil_services_radio_pair::Spans {
            count,
            shortest: (count != 0).then_some(shortest),
            longest: self.longest.take().count(),
        }
    }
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
}
