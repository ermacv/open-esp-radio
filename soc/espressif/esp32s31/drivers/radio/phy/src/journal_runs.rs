//! What the PHY's tests on the journal of register accesses share: the
//! marks a run makes beside its accesses, and the counter that makes them.
//! A procedure and its expectation each run on a journal of their own over
//! the same device models, and the two records are compared, the marks
//! taking part. The vendor's steps that several leaves share are written
//! here once.

use oer_portable_machine_model::{
    Answers, Entry, EntryIndex, JournalLog, compare_runs, compare_runs_by,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    RadioMemories, with_sensed_hardware,
};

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

impl<A: Answers> oer_portable_time_contracts_settle::SettleCounter for Marking<'_, A> {
    fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
        self.log.mark(Mark::Settle(limit.micros()));
        limit.micros()
    }

    fn sample(&self) -> u32 {
        self.log.time().sample()
    }
}

impl<A: Answers> oer_portable_time_contracts_clock::Clock for Marking<'_, A> {
    fn now(&self) -> oer_portable_time_values::Instant {
        oer_portable_time_values::Instant::from_micros(u64::from(self.log.time().now()))
    }
}

impl<A: Answers> oer_portable_time_contracts_clock::Timer for Marking<'_, A> {
    /// Marks the wait's length at its place and ends it at once.
    fn wait_until(&self, at: oer_portable_time_values::Instant) -> impl Future<Output = ()> {
        let now = u64::from(self.log.time().now());
        let length = at.as_micros().saturating_sub(now);
        self.log.mark(Mark::Wait(length));
        self.log
            .time()
            .advance(u32::try_from(length).expect("a test's wait fits the counter"));
        core::future::ready(())
    }
}

impl<A: Answers> crate::wait::WaitTally for Marking<'_, A> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: u64,
    ) {
    }
}

/// A settle of `micros` on `counter`, as an expectation writes the
/// vendor's delay.
pub(crate) fn settle<A: Answers>(counter: &Marking<'_, A>, micros: u64) {
    let limit = oer_portable_time_contracts_settle::SettleLimit::new(
        oer_portable_time_values::Duration::from_micros(micros),
    )
    .expect("the settle is within the settle bound");
    oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
        limit, counter,
    ));
}

/// A poll of up to `micros` on `counter`, as an expectation writes the
/// vendor's wait for a device.
pub(crate) fn poll<'c, 'l, A: Answers>(
    counter: &'c Marking<'l, A>,
    micros: u64,
) -> oer_portable_time_contracts_settle::Settle<'c, Marking<'l, A>> {
    let limit = oer_portable_time_contracts_settle::SettleLimit::new(
        oer_portable_time_values::Duration::from_micros(micros),
    )
    .expect("the poll is within the settle bound");
    oer_portable_time_contracts_settle::Settle::new(limit, counter)
}

/// A timer's wait of `micros` on `counter`, as an expectation writes the
/// vendor's delay that a timer takes.
pub(crate) fn wait<A: Answers>(counter: &Marking<'_, A>, micros: u64) {
    use oer_portable_time_contracts_clock::{Clock, Timer};
    let at = counter
        .now()
        .checked_add(oer_portable_time_values::Duration::from_micros(micros))
        .expect("a test's time fits");
    let mut wait = core::pin::pin!(counter.wait_until(at));
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(wait.as_mut().poll(&mut context).is_ready());
}

/// The chip's blocks over the models `A`, marked.
pub(crate) type Marked<'h, 'a, A> = oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
    'h,
    oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<'a, A, Mark>,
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
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(log, memories, |hardware| {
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
    view: impl Fn(&[Entry<Mark>]) -> std::vec::Vec<(EntryIndex, Entry<V>)>,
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
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus::force_test(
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, pbus};
    if oer_soc_espressif_family_radio_phy::pbus::configure_work_mode(&mut pbus::port(hardware)) {
        settle(counter, 1);
        agc::configure_pbus_work_mode_pulse(hardware);
        settle(counter, 2);
        agc::clear_pbus_work_mode_pulse(hardware);
    }
}

/// How a test's step ends: well, or with its fault.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ends {
    Well,
    Fails,
}

/// A call of a `phy_force_txrx_off_new` pair: the first, which enters, or
/// the second, which leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PairCall {
    Enter,
    Leave,
}

/// The vendor's count of the pairs around one at `depth`, as it stands in
/// `phy_param` before the pair's first call.
pub(crate) const fn vendor_count(depth: crate::analog::pbus::ForceTxRxDepth) -> u8 {
    match depth {
        crate::analog::pbus::ForceTxRxDepth::Outermost => 0,
        crate::analog::pbus::ForceTxRxDepth::Nested => 1,
        crate::analog::pbus::ForceTxRxDepth::Deeper => 2,
    }
}

/// Archive `phy_force_txrx_off_new` over its count in `phy_param`: an
/// entering call raises the count, a leaving call lowers it; a call that
/// leaves it at one runs the force sequence, one that leaves it at zero
/// the release, any other nothing.
///
/// SOURCE: archive `phy_force_txrx_off_new` over complete rev0 ROM
/// `phy_force_txrx_off`.
pub(crate) fn vendor_force_txrx_off<K, R>(
    counter: &K,
    registers: &mut R,
    count: &mut u8,
    call: PairCall,
) where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
{
    use crate::analog::pbus::{ForceTxRx, force_txrx};
    *count = match call {
        PairCall::Enter => *count + 1,
        PairCall::Leave => *count - 1,
    };
    match *count {
        1 => force_txrx(counter, registers, ForceTxRx::Hold),
        0 => force_txrx(counter, registers, ForceTxRx::Release),
        _ => {}
    }
}
