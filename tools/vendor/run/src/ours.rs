//! Our side: the procedure called by its real signature over the HAL's
//! hardware on the journal, its counter the journal's time, marking what
//! the procedure asks of time.

use core::cell::{Cell, RefCell};

use oer_chips_esp32s31_radio_phy::executor::wait::{
    Departure, Edge, Kinds, Polled, Span, WaitTally, Waited,
};
use oer_portable_settle::{SettleCounter, SettleLimit};
use oer_tools_test_journal::{Answers, JournalLog};

use oer_tools_analysis_journal_run::planes::{self, Mark};

use crate::{registration::Models, span::Analog};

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
    /// The models' analog registers at each span's edge, in the edges'
    /// order.
    edges: RefCell<Vec<Analog>>,
}

impl<'a, A: Answers> Counting<'a, A> {
    /// The counter of `log`'s time, marking on `log`.
    pub const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self {
            log,
            asked: Cell::new(None),
            edges: RefCell::new(Vec::new()),
        }
    }

    /// The models' analog registers at each span's edge marked so far.
    pub fn edges(&self) -> Vec<Analog> {
        self.edges.borrow().clone()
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

impl<A: Answers + Models> WaitTally for Counting<'_, A> {
    /// It counts, so that each poll's end is told.
    const COUNTS: bool = true;

    /// A wait on the timer is marked; a spun settle is not, its settle
    /// already marked at its first sample.
    fn waited(&self, kind: Waited, asked_micros: u64, _taken_micros: u64) {
        match kind {
            Waited::SettleSpun => {}
            Waited::SettleTimed | Waited::Completion | Waited::BusBusy => {
                self.log.mark(Mark::Timer(asked_micros));
            }
        }
    }

    fn poll_began(&self) {
        self.log.mark(Mark::PollBegan);
    }

    fn polled(&self, _kind: Polled, reads: u32, ready: bool, _taken_micros: u64) {
        self.asked.set(None);
        self.log.mark(Mark::Polled { reads, ready });
    }

    /// Each edge of a procedure of the kind "same result" is marked, and
    /// the models' analog registers are taken there; the one span the PHY
    /// names is the one the machine's run marks.
    fn span(&self, span: Span, edge: Edge) {
        match (span, edge) {
            (Span::TxDcPowerDetector, Edge::Began) => self.log.mark(Mark::SpanBegan),
            (Span::TxDcPowerDetector, Edge::Ended) => self.log.mark(Mark::SpanEnded),
        }
        self.edges.borrow_mut().push(self.log.answers().analog());
    }

    /// The place of a departure is marked with what a comparison admits
    /// there.
    fn departed(&self, departure: Departure) {
        let admits = departure.accesses();
        self.log.mark(Mark::Departed(planes::Departure {
            name: name(departure),
            vendor_function: admits.vendor_function,
            vendor_kinds: match admits.vendor_kinds {
                Kinds::Reads => planes::Kinds::Reads,
                Kinds::ReadsAndWrites => planes::Kinds::ReadsAndWrites,
            },
            vendor_at_most: usize::from(admits.vendor_at_most),
            ours_at_most: usize::from(admits.ours_at_most),
            ours_before: usize::from(admits.ours_before),
        }));
    }
}

/// A departure's name, as a derivation that follows it names it
/// ([`crate::derived`]).
const fn name(departure: Departure) -> &'static str {
    match departure {
        Departure::RxDcoControlSavedByRxGainTable => "RxDcoControlSavedByRxGainTable",
        Departure::RxDcoControlSavedByDcoStep => "RxDcoControlSavedByDcoStep",
        Departure::RxDcoControlSavedByCrystalDuty => "RxDcoControlSavedByCrystalDuty",
        Departure::BbI2cTieReleasedBeforeOpen => "BbI2cTieReleasedBeforeOpen",
        Departure::BbI2cTieReadBeforeSet => "BbI2cTieReadBeforeSet",
        Departure::TsensDacPrimedAtReset => "TsensDacPrimedAtReset",
        Departure::TsensDacSelectedAfterPrime => "TsensDacSelectedAfterPrime",
    }
}

impl<A: Answers> oer_portable_clock::Clock for Counting<'_, A> {
    fn now(&self) -> oer_portable_time::Instant {
        oer_portable_time::Instant::from_micros(u64::from(self.log.time().now()))
    }
}

impl<A: Answers> oer_portable_clock::Timer for Counting<'_, A> {
    /// Moves the journal's time to `at` and ends the wait at once.
    fn wait_until(&self, at: oer_portable_time::Instant) -> impl Future<Output = ()> {
        let now = u64::from(self.log.time().now());
        let length = at.as_micros().saturating_sub(now);
        self.log
            .time()
            .advance(u32::try_from(length).unwrap_or(u32::MAX));
        core::future::ready(())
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
    use oer_chips_esp32s31_hal::radio::phy::{devices::AnalogSpace, i2c::analog_i2c};
    use oer_portable_time::Duration;
    use oer_tools_test_journal::Entry;

    fn limit(micros: u64) -> SettleLimit {
        SettleLimit::new(Duration::from_micros(micros)).unwrap()
    }

    #[test]
    fn a_settle_is_marked_at_its_first_sample_and_a_conversion_is_not() {
        let log = JournalLog::marked(crate::registration::devices(
            crate::registration::Detector::Quiet,
        ));
        let counter = Counting::new(&log);
        // A hold: its cycles, then its samples.
        oer_portable_settle::hold(oer_portable_settle::Settle::new(limit(2), &counter));
        // A tally's conversion: a microsecond's cycles, no sample after.
        counter.cycles(limit(1));
        counter.polled(Polled::PbusForceTest, 3, true, 0);
        counter.waited(Waited::Completion, 50, 50);
        counter.poll_began();
        // A spun settle leaves no second mark.
        counter.waited(Waited::SettleSpun, 2, 2);
        assert_eq!(
            log.entries(),
            [
                Entry::Mark(Mark::Settle(2)),
                Entry::Mark(Mark::Polled {
                    reads: 3,
                    ready: true
                }),
                Entry::Mark(Mark::Timer(50)),
                Entry::Mark(Mark::PollBegan),
            ]
        );
        // The hold's samples moved the time past its limit.
        assert!(log.time().now() >= 2);
    }

    #[test]
    fn each_edge_of_the_span_is_marked_in_its_order_with_the_analog_registers_there() {
        let log = JournalLog::marked(crate::registration::devices(
            crate::registration::Detector::Quiet,
        ));
        let counter = Counting::new(&log);
        counter.span(Span::TxDcPowerDetector, Edge::Began);
        counter.poll_began();
        // An analog register written inside the span.
        let address = analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS;
        log.answers().analog.space().written(address, 0x2a, 0);
        counter.span(Span::TxDcPowerDetector, Edge::Ended);
        assert_eq!(counter.edges(), [vec![], vec![(address, 0x2a)]]);
        assert_eq!(
            log.entries(),
            [
                Entry::Mark(Mark::SpanBegan),
                Entry::Mark(Mark::PollBegan),
                Entry::Mark(Mark::SpanEnded),
            ]
        );
    }

    #[test]
    fn a_poll_s_end_forgets_the_conversion_asked_before_it() {
        let log = JournalLog::marked(crate::registration::devices(
            crate::registration::Detector::Quiet,
        ));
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

    #[test]
    fn a_timer_s_wait_moves_the_time_to_its_instant_and_marks_nothing() {
        use oer_portable_clock::{Clock, Timer};
        let log = JournalLog::marked(crate::registration::devices(
            crate::registration::Detector::Quiet,
        ));
        let counter = Counting::new(&log);
        log.time().advance(3);
        assert_eq!(
            to_end(
                counter.wait_until(oer_portable_time::Instant::from_micros(10)),
                1
            ),
            Some(())
        );
        assert_eq!(counter.now(), oer_portable_time::Instant::from_micros(10));
        // An instant passed moves nothing.
        assert_eq!(
            to_end(
                counter.wait_until(oer_portable_time::Instant::from_micros(4)),
                1
            ),
            Some(())
        );
        assert_eq!(log.time().now(), 10);
        assert_eq!(log.entries(), []);
    }

    #[test]
    fn a_future_that_never_ends_is_none_within_its_polls() {
        assert_eq!(to_end(core::future::pending::<()>(), 3), None);
        assert_eq!(to_end(core::future::ready(7), 1), Some(7));
    }
}
