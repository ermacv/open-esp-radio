//! Our side: the procedure called by its real signature over the HAL's
//! hardware on the journal, its counter the journal's time, marking what
//! the procedure asks of time.

use core::cell::Cell;

use oer_chips_esp32s31_radio_phy::executor::wait::{Polled, WaitTally, Waited};
use oer_portable_settle::{SettleCounter, SettleLimit};
use oer_tools_test_journal::{Answers, JournalLog};

use oer_tools_analysis_journal_run::planes::Mark;

/// Our run's counter: it samples and advances the journal's time, and
/// marks each settle the code begins and each poll that ends.
///
/// A settle begins with its limit's cycles and then its first sample; a
/// tally's conversion of a poll's time asks for a microsecond's cycles and
/// samples nothing after it. So a settle is marked at the first sample
/// after its cycles, and a conversion leaves no mark.
pub struct Counting<'a, A: Answers> {
    log: &'a JournalLog<A, Mark>,
    /// The limit whose cycles were asked and no sample has followed yet.
    asked: Cell<Option<u32>>,
}

impl<'a, A: Answers> Counting<'a, A> {
    /// The counter of `log`'s time, marking on `log`.
    pub const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self {
            log,
            asked: Cell::new(None),
        }
    }
}

impl<A: Answers> SettleCounter for Counting<'_, A> {
    fn cycles(&self, limit: SettleLimit) -> u32 {
        self.asked.set(Some(limit.micros()));
        limit.micros()
    }

    fn sample(&self) -> u32 {
        if let Some(micros) = self.asked.take() {
            self.log.mark(Mark::Settle(micros));
        }
        self.log.time().sample()
    }
}

impl<A: Answers> WaitTally for Counting<'_, A> {
    /// It counts, so that each poll's end is told.
    const COUNTS: bool = true;

    fn waited(&self, _kind: Waited, asked_micros: u64, _taken_micros: u64) {
        self.log.mark(Mark::Timer(asked_micros));
    }

    fn polled(&self, _kind: Polled, reads: u32, ready: bool, _taken_micros: u64) {
        self.asked.set(None);
        self.log.mark(Mark::Polled { reads, ready });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_time::Duration;
    use oer_tools_test_journal::{AsWritten, Entry};

    fn limit(micros: u64) -> SettleLimit {
        SettleLimit::new(Duration::from_micros(micros)).unwrap()
    }

    #[test]
    fn a_settle_is_marked_at_its_first_sample_and_a_conversion_is_not() {
        let log = JournalLog::marked(AsWritten);
        let counter = Counting::new(&log);
        // A hold: its cycles, then its samples.
        oer_portable_settle::hold(oer_portable_settle::Settle::new(limit(2), &counter));
        // A tally's conversion: a microsecond's cycles, no sample after.
        counter.cycles(limit(1));
        counter.polled(Polled::PbusForceTest, 3, true, 0);
        counter.waited(Waited::Completion, 50, 50);
        assert_eq!(
            log.entries(),
            [
                Entry::Mark(Mark::Settle(2)),
                Entry::Mark(Mark::Polled {
                    reads: 3,
                    ready: true
                }),
                Entry::Mark(Mark::Timer(50)),
            ]
        );
        // The hold's samples moved the time past its limit.
        assert!(log.time().now() >= 2);
    }

    #[test]
    fn a_poll_s_end_forgets_the_conversion_asked_before_it() {
        let log = JournalLog::marked(AsWritten);
        let counter = Counting::new(&log);
        // A tally's conversion, the poll's end, then a sample of another
        // reader: no settle began.
        counter.cycles(limit(1));
        counter.polled(Polled::PbusForceTest, 1, true, 0);
        counter.sample();
        assert_eq!(
            log.entries(),
            [Entry::Mark(Mark::Polled {
                reads: 1,
                ready: true
            })]
        );
    }
}
