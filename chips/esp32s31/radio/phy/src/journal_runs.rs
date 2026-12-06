//! What the PHY's tests on the journal of register accesses share: the
//! marks a run makes beside its accesses, and the counter that makes them.
//! A procedure and its expectation each run on a journal of their own over
//! the same device models, and the two records are compared, the marks
//! taking part.

use oer_tools_test_journal::{Answers, JournalLog};

/// A mark a run makes beside its accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mark {
    /// A settle of these microseconds: a hold, or a poll's bound.
    Settle(u32),
    /// A timer's wait of these microseconds.
    Wait(u64),
}

/// The run's counter: it owns no time of its own, but samples and
/// advances the journal's ([`JournalLog::time`]), and marks each settle and
/// each wait it is asked for at its place in the journal.
pub(crate) struct Marking<'a, A: Answers> {
    log: &'a JournalLog<A, Mark>,
}

impl<'a, A: Answers> Marking<'a, A> {
    /// The counter of `log`'s time, marking on `log`.
    pub(crate) const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self { log }
    }

    /// Name the step of the run that begins at the next entry.
    pub(crate) fn label(&self, label: &'static str) {
        self.log.label(label);
    }
}

impl<A: Answers> oer_portable_settle::SettleCounter for Marking<'_, A> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.log.mark(Mark::Settle(limit.micros()));
        limit.micros()
    }

    fn sample(&self) -> u32 {
        self.log.time().sample()
    }
}

impl<A: Answers> oer_portable_clock::Clock for Marking<'_, A> {
    fn now(&self) -> oer_portable_time::Instant {
        oer_portable_time::Instant::from_micros(u64::from(self.log.time().now()))
    }
}

impl<A: Answers> oer_portable_clock::Timer for Marking<'_, A> {
    /// Marks the wait's length at its place and ends it at once.
    fn wait_until(&self, at: oer_portable_time::Instant) -> impl Future<Output = ()> {
        let now = u64::from(self.log.time().now());
        let length = at.as_micros().saturating_sub(now);
        self.log.mark(Mark::Wait(length));
        self.log
            .time()
            .advance(u32::try_from(length).expect("a test's wait fits the counter"));
        core::future::ready(())
    }
}

impl<A: Answers> oer_portable_cooperate::CooperativeTimer for Marking<'_, A> {
    /// A run on the journal never gives the CPU up.
    fn should_yield(&self) -> bool {
        false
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

/// A timer's wait of `micros` on `counter`, as an expectation writes the
/// vendor's delay that a timer takes.
pub(crate) fn wait<A: Answers>(counter: &Marking<'_, A>, micros: u64) {
    use oer_portable_clock::{Clock, Timer};
    let at = counter
        .now()
        .checked_add(oer_portable_time::Duration::from_micros(micros))
        .expect("a test's time fits");
    let mut wait = core::pin::pin!(counter.wait_until(at));
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(wait.as_mut().poll(&mut context).is_ready());
}
