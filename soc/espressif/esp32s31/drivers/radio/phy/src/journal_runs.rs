//! What the PHY's tests on the journal of register accesses share. A
//! procedure and its expectation each run on a journal of their own over the
//! same device models, and the two records are compared: the accesses and what
//! each side asks of the run's time. The vendor's steps that several leaves share are written
//! here once.

use oer_portable_machine_model::{
    Answers, Entry, EntryIndex, JournalLog, Unmarked, compare_runs, compare_runs_by,
};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    RadioMemories, with_sensed_hardware,
};

use crate::record::PhyRecord;
use crate::wait::{Polled, Seen, WaitTally, Waited};
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};

/// A run's counter: the journal, which is the run's time, and beside it the
/// waits of a vendor's steps that ran out, which such a run counts.
pub(crate) struct RunCounter<'a, A: Answers> {
    log: &'a JournalLog<A>,
    ran_out: core::cell::Cell<u16>,
}

impl<'a, A: Answers> RunCounter<'a, A> {
    /// The counter of `log`'s run.
    pub(crate) const fn new(log: &'a JournalLog<A>) -> Self {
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

impl<A: Answers> SettleCounter for RunCounter<'_, A> {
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

impl<A: Answers> Clock for RunCounter<'_, A> {
    fn now(&self) -> Instant {
        self.log.now()
    }
}

impl<A: Answers> Timer for RunCounter<'_, A> {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        self.log.wait_until(at)
    }
}

impl<A: Answers> WaitTally for RunCounter<'_, A> {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(&self, _kind: Polled, _reads: u32, _ready: Seen, _taken: crate::wait::PollSpan) {}
}

/// The journal alone counts no wait's kind: what is asked of time is in its
/// record.
impl<A: Answers, M: Copy> WaitTally for JournalLog<A, M> {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(&self, _kind: Polled, _reads: u32, _ready: Seen, _taken: crate::wait::PollSpan) {}
}

/// A settle of `length` on `counter`, as an expectation writes the
/// vendor's delay.
pub(crate) fn settle<K: SettleCounter>(counter: &K, length: oer_portable_time_values::Duration) {
    let limit = oer_portable_time_contracts_settle::SettleLimit::new(length)
        .expect("the settle is within the settle bound");
    oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
        limit, counter,
    ));
}

/// A poll of up to `longest` on `counter`, as an expectation writes the
/// vendor's wait for a device.
pub(crate) fn poll<K: SettleCounter>(
    counter: &K,
    longest: oer_portable_time_values::Duration,
) -> oer_portable_time_contracts_settle::Settle<'_, K> {
    let limit = oer_portable_time_contracts_settle::SettleLimit::new(longest)
        .expect("the poll is within the settle bound");
    oer_portable_time_contracts_settle::Settle::new(limit, counter)
}

/// A timer's wait of `micros` on `counter`, as an expectation writes the
/// vendor's delay that a timer takes.
pub(crate) fn wait<T: Timer>(counter: &T, micros: u64) {
    let at = counter
        .now()
        .checked_add(oer_portable_time_values::Duration::from_micros(micros))
        .expect("a test's time fits");
    let mut wait = core::pin::pin!(counter.wait_until(at));
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(wait.as_mut().poll(&mut context).is_ready());
}

/// The chip's blocks over the models `A`.
pub(crate) type Journalled<'h, 'a, A> =
    oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
        'h,
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<
            'a,
            A,
            Unmarked,
        >,
        oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
    >;

/// `run` over the chip's blocks on `log`, TSENS acquired as the leaves run
/// under it, on the run's counter: its result and the record it left.
pub(crate) fn journalled<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    journalled_over(log, 0, run)
}

/// [`journalled`] over memory whose every word is `fill`.
pub(crate) fn journalled_over<A: Answers, T>(
    log: &mut JournalLog<A>,
    fill: u32,
    run: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, fill);
    let log = &*log;
    let counter = RunCounter::new(log);
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(log, memories, |hardware| {
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// The procedure `run` and the vendor's order `vendor`, each on a journal
/// of its own over the models `make` makes, make the same accesses
/// and ask the same of time in the same order: the procedure's result and its record.
pub(crate) fn same<A: Answers, T>(
    make: impl Fn() -> A,
    run: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>, &mut PhyRecord) -> T,
    vendor: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>),
) -> (T, PhyRecord) {
    let mut ran = None;
    let difference = compare_runs(
        make,
        |log| {
            ran = Some(journalled(log, run));
        },
        |log| {
            let ((), _) = journalled(log, |counter, hardware, _| vendor(counter, hardware));
        },
    );
    assert_eq!(difference, None);
    ran.expect("the procedure ran")
}

/// `operation` and `expected`, which ask nothing of time, make the same accesses over memory of no
/// bits and of every bit set.
pub(crate) fn same_over_fills<A: Answers>(
    make: impl Fn() -> A,
    operation: impl Fn(&mut Journalled<'_, '_, A>),
    expected: impl Fn(&mut Journalled<'_, '_, A>),
) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            &make,
            |log| {
                journalled_over(log, fill, |_, hardware, _| operation(hardware));
            },
            |log| {
                journalled_over(log, fill, |_, hardware, _| expected(hardware));
            },
        );
        assert_eq!(difference, None, "{fill:#x}");
    }
}

/// As [`same`], the two records compared by `view` of each: where a
/// procedure departs from the vendor's order in what the view leaves out.
pub(crate) fn same_by<A: Answers, T, V: Copy + Eq + core::fmt::Debug>(
    make: impl Fn() -> A,
    view: impl Fn(&[Entry<Unmarked>]) -> std::vec::Vec<(EntryIndex, Entry<V>)>,
    run: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>, &mut PhyRecord) -> T,
    vendor: impl FnOnce(&RunCounter<'_, A>, &mut Journalled<'_, '_, A>),
) -> (T, PhyRecord) {
    let mut ran = None;
    let difference = compare_runs_by(
        make,
        view,
        |log| {
            ran = Some(journalled(log, run));
        },
        |log| {
            let ((), _) = journalled(log, |counter, hardware, _| vendor(counter, hardware));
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
    counter: &RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    selector: Selector,
    path: PbusPath,
    value: u16,
) -> Result<(), ()> {
    crate::analog::pbus::force_test(
        hardware,
        ForceTest::new(PbusPoint::new(selector, path), value),
        poll(counter, Duration::from_micros(20)),
    )
    .map_err(|_| counter.ran_out())
}

/// PBUS's work mode, with its pulse when the mode's write asks for it.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_work_mode`).
pub(crate) fn work_mode<A: Answers>(
    counter: &RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) {
    if crate::analog::pbus::leave_debug_mode(hardware)
        == oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Enabled
    {
        settle(counter, Duration::from_micros(1));
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .configure_pbus_work_mode_pulse();
        settle(counter, Duration::from_micros(2));
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .clear_pbus_work_mode_pulse();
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

/// The tone's selector `code`, of ten bits.
pub(crate) fn selector(code: u32) -> oer_ip_espressif_fe_block::tones::Selector {
    oer_ip_espressif_fe_block::tones::Selector::new(
        oer_portable_values_bounded::bits::U32::new(code).expect("ten bits"),
    )
}

/// The tone's attenuation as the byte that the vendor's call takes.
pub(crate) fn attenuation(byte: u8) -> oer_ip_espressif_fe_block::tones::Attenuation {
    oer_ip_espressif_fe_block::tones::Attenuation::from_quarters(byte.cast_signed())
}
