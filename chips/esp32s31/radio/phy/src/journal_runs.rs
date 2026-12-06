//! What the PHY's tests on the journal of register accesses share: the
//! marks a run makes beside its accesses, and the counter that makes them.
//! A procedure and its expectation each run on a journal of their own over
//! the same device models, and the two records are compared, the marks
//! taking part. The vendor's steps that several leaves share are written
//! here once.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{RadioMemories, with_hardware};
use oer_tools_test_journal::{Answers, Entry, JournalLog, compare_runs, compare_runs_by};

use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
use crate::record::PhyRecord;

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
/// each wait it is asked for at its place in the journal. A vendor's run
/// counts on it the waits of its own that ran out.
pub(crate) struct Marking<'a, A: Answers> {
    log: &'a JournalLog<A, Mark>,
    ran_out: core::cell::Cell<u16>,
}

impl<'a, A: Answers> Marking<'a, A> {
    /// The counter of `log`'s time, marking on `log`.
    pub(crate) const fn new(log: &'a JournalLog<A, Mark>) -> Self {
        Self {
            log,
            ran_out: core::cell::Cell::new(0),
        }
    }

    /// A vendor's wait that ran out, counted.
    pub(crate) fn ran_out(&self) {
        self.ran_out.set(self.ran_out.get().saturating_add(1));
    }

    /// The vendor's waits that ran out so far.
    pub(crate) fn waits_run_out(&self) -> u16 {
        self.ran_out.get()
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

/// The chip's blocks over the models `A`, marked.
pub(crate) type Marked<'h, 'a, A> = oer_chips_esp32s31_hal::radio::domain::PhyHardware<
    'h,
    oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<'a, A, Mark>,
>;

/// `run` over the chip's blocks on `log`, TSENS acquired as the leaves run
/// under it, on a marking counter: its result and the record it left.
pub(crate) fn marked<A: Answers, T>(
    log: &mut JournalLog<A, Mark>,
    run: impl FnOnce(&Marking<'_, A>, &mut Marked<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Marking::new(log);
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// The procedure `run` and the vendor's order `vendor`, each on a journal
/// of its own over the models `make` makes, make the same accesses and
/// marks in the same order: the procedure's result and its record.
pub(crate) fn same<A: Answers, T>(
    make: impl Fn() -> A,
    run: impl FnOnce(&Marking<'_, A>, &mut Marked<'_, '_, A>, &mut PhyRecord) -> T,
    vendor: impl FnOnce(&Marking<'_, A>, &mut Marked<'_, '_, A>),
) -> (T, PhyRecord) {
    let mut ran = None;
    let difference = compare_runs(
        make,
        |log| {
            ran = Some(marked(log, run));
        },
        |log| {
            let ((), _) = marked(log, |counter, hardware, _| vendor(counter, hardware));
        },
    );
    assert_eq!(difference, None);
    ran.expect("the procedure ran")
}

/// As [`same`], the two records compared by `view` of each: where a
/// procedure departs from the vendor's order in what the view leaves out.
pub(crate) fn same_by<A: Answers, T, V: Copy + Eq + core::fmt::Debug>(
    make: impl Fn() -> A,
    view: impl Fn(&[Entry<Mark>]) -> std::vec::Vec<(usize, Entry<V>)>,
    run: impl FnOnce(&Marking<'_, A>, &mut Marked<'_, '_, A>, &mut PhyRecord) -> T,
    vendor: impl FnOnce(&Marking<'_, A>, &mut Marked<'_, '_, A>),
) -> (T, PhyRecord) {
    let mut ran = None;
    let difference = compare_runs_by(
        make,
        view,
        |log| {
            ran = Some(marked(log, run));
        },
        |log| {
            let ((), _) = marked(log, |counter, hardware, _| vendor(counter, hardware));
        },
    );
    assert_eq!(difference, None);
    ran.expect("the procedure ran")
}

/// The vendor's force test of `value` at `selector` on `path`, its busy
/// poll in the force test's 20 µs; one that runs out is counted.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_test`).
pub(crate) fn vendor_force<A: Answers>(
    counter: &Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    selector: Selector,
    path: PbusPath,
    value: u16,
) -> Result<(), ()> {
    oer_chips_esp32s31_hal::radio::phy::pbus::force_test(
        hardware,
        ForceTest::new(PbusPoint::new(selector, path), value),
        poll(counter, 20),
    )
    .map_err(|_| counter.ran_out())
}

/// PBUS's work mode, with its pulse when the mode's write asks for it.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_work_mode`).
pub(crate) fn work_mode<A: Answers>(counter: &Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
    use oer_chips_esp32s31_hal::radio::phy::{agc, pbus};
    if oer_chips_family_radio_phy::pbus::configure_work_mode(&mut pbus::port(hardware)) {
        settle(counter, 1);
        agc::configure_pbus_work_mode_pulse(hardware);
        settle(counter, 2);
        agc::clear_pbus_work_mode_pulse(hardware);
    }
}
