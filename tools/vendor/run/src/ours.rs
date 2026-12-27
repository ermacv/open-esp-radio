//! Our side: the procedure called by its real signature over the HAL's
//! hardware on the journal, its counter the journal's time, marking what
//! the procedure asks of time.

use oer_portable_machine_model::{Answers, JournalLog};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{
    PollSpan, Polled, Seen, WaitTally, Waited,
};

use oer_analysis_journal_run::planes::Mark;

/// Our run's counter: the journal, which is the run's time and records what
/// is asked of it, with the tally that marks where each poll ends.
pub struct Counting<'a, A: Answers> {
    log: &'a JournalLog<A, Mark>,
}

impl<'a, A: Answers> Counting<'a, A> {
    /// The counter of `log`'s time, marking on `log`.
    pub const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self { log }
    }
}

impl<A: Answers> SettleCounter for Counting<'_, A> {
    type Counter = oer_portable_machine_model::RunSteps;
    fn begin(&self, ask: Ask) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.log.begin(ask)
    }

    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.log.cycles(limit)
    }

    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.log.sample()
    }
}

impl<A: Answers> WaitTally for Counting<'_, A> {
    /// It counts, so that each poll's end is told.
    const COUNTS: bool = true;

    /// What was asked stands in the journal already.
    fn waited(&self, _kind: Waited, _asked: Duration, _taken: Duration) {}

    fn polled(&self, _kind: Polled, reads: u32, ready: Seen, _taken: PollSpan) {
        // The journal's mark keeps a word of the record: ready or not.
        self.log.mark(Mark::Polled {
            reads,
            ready: ready == Seen::Ready,
        });
    }
}

impl<A: Answers> Clock for Counting<'_, A> {
    fn now(&self) -> Instant {
        self.log.now()
    }
}

impl<A: Answers> Timer for Counting<'_, A> {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        self.log.wait_until(at)
    }
}

/// `future` polled to its end; none if it does not end within `polls`.
pub fn to_end<F: Future>(future: F, polls: u32) -> Option<F::Output> {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    (0..polls).find_map(|_| match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => Some(output),
        core::task::Poll::Pending => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_machine_model::Entry;

    fn limit(micros: u64) -> SettleLimit {
        SettleLimit::new(Duration::from_micros(micros)).unwrap()
    }

    #[test]
    fn what_is_asked_stands_once_beside_the_ends_the_tally_tells() {
        use oer_portable_machine_model::{Asked, RunDuration};
        let log = JournalLog::marked(crate::registration::devices(
            crate::registration::Detector::Quiet,
        ));
        let counter = Counting::new(&log);
        oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
            limit(2),
            &counter,
        ));
        // A tally's conversion, then the poll's end.
        counter.cycles(limit(1));
        counter.polled(
            Polled::PbusForceTest,
            3,
            Seen::Ready,
            PollSpan::from_micros(0),
        );
        // The tally's own words of a wait leave no second entry.
        counter.waited(
            Waited::SettleSpun,
            Duration::from_micros(2),
            Duration::from_micros(2),
        );
        counter.waited(
            Waited::Completion,
            Duration::from_micros(50),
            Duration::from_micros(50),
        );
        let at = Instant::from_micros(10);
        assert_eq!(to_end(counter.wait_until(at), 1), Some(()));
        assert_eq!(counter.now(), at);
        assert_eq!(
            log.entries(),
            [
                Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
                Entry::Mark(Mark::Polled {
                    reads: 3,
                    ready: true
                }),
                // The hold's three samples stood before it.
                Entry::Asked(Asked::Wait(RunDuration::from_micros(7))),
            ]
        );
    }

    #[test]
    fn a_future_that_never_ends_is_none_within_its_polls() {
        assert_eq!(to_end(core::future::pending::<()>(), 3), None);
        assert_eq!(to_end(core::future::ready(7), 1), Some(7));
    }
}
