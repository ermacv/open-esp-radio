//! What the PHY's tests on the journal of register accesses share: the
//! marks a run makes beside its accesses, and the counter that makes them.
//! A procedure and its expectation each run on a journal of their own over
//! the same device models, and the two records are compared, the marks
//! taking part.

use core::cell::Cell;

use oer_tools_test_journal::{Answers, JournalLog};

/// A mark a run makes beside its accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mark {
    /// A settle of these microseconds: a hold, or a poll's bound.
    Settle(u32),
}

/// A counter whose time moves a microsecond at each sample and that marks
/// each settle it is asked for at its place in the journal.
pub(crate) struct Marking<'a, A: Answers> {
    micros: Cell<u32>,
    log: &'a JournalLog<A, Mark>,
}

impl<'a, A: Answers> Marking<'a, A> {
    /// The counter at zero, marking on `log`.
    pub(crate) const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self {
            micros: Cell::new(0),
            log,
        }
    }
}

impl<A: Answers> oer_portable_settle::SettleCounter for Marking<'_, A> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.log.mark(Mark::Settle(limit.micros()));
        limit.micros()
    }

    fn sample(&self) -> u32 {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        micros
    }
}

impl<A: Answers> crate::executor::wait::WaitTally for Marking<'_, A> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// A settle of `micros` on `counter`, as an expectation writes the
/// vendor's delay.
pub(crate) fn settle<A: Answers>(counter: &Marking<'_, A>, micros: u64) {
    let limit =
        oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(micros))
            .expect("the settle is within the settle bound");
    oer_portable_settle::hold(oer_portable_settle::Settle::new(limit, counter));
}

/// A poll of up to `micros` on `counter`, as an expectation writes the
/// vendor's wait for a device.
pub(crate) fn poll<'c, 'l, A: Answers>(
    counter: &'c Marking<'l, A>,
    micros: u64,
) -> oer_portable_settle::Settle<'c, Marking<'l, A>> {
    let limit =
        oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(micros))
            .expect("the poll is within the settle bound");
    oer_portable_settle::Settle::new(limit, counter)
}
