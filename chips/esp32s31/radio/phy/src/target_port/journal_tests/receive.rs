//! The receive leaves' procedures on the journal of register accesses: the
//! DC/IQ estimate, the RX DC offset, the RX saturation, the signal power,
//! the crystal duty and the RX gain. Each test reads what a procedure did
//! from the journal (its force tests, its estimator's control writes and
//! reads, its analog commands) and its result and record, against what the
//! vendor's procedure does, written out here.

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::registers::journal::{
        ActiveFrom, BbResults, DcByLevel, EstimatorAnswers, EstimatorControl, EstimatorReads,
        EstimatorReady, HostIdle, JournalPlacement, PbusAnswers, PbusCommand, PbusEnd, PbusOver,
        RadioMemories, SignalWords, with_hardware,
    },
};
use oer_portable_time::Instant;
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Answers, AsWritten, JournalLog, compare_runs};

use oer_chips_esp32s31_hal::radio::phy::{
    devices::{
        Accumulators, Activity, Estimator, EstimatorScript, PbusScript, PhyDevices, Readiness,
        Signal, WifiBaseband,
    },
    pbus::model::Pbus,
};

use crate::journal_runs::{self as runs, poll, settle};
use crate::{
    RomShortDelay,
    analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector},
    calibration::estimator::PhyDcIqEstimateRequest,
    fault::PhyFault,
    record::{ExhaustedWait, PhyRecord, Transaction, WaitSite},
};

/// A counter over a run's time: each sample moves it a microsecond.
struct Ticking<'t>(&'t VirtualCounter);

impl oer_portable_settle::SettleCounter for Ticking<'_> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        self.0.sample()
    }
}

impl oer_portable_clock::Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.now()))
    }
}

impl crate::executor::wait::WaitTally for Ticking<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

type Hardware<'a, 'b, A> =
    PhyHardware<'a, JournalPlacement<'b, A, oer_tools_test_journal::Unmarked>>;

/// A settle or a poll's bound as a [`Marking`] counter was asked for it:
/// how many accesses the journal held then, and its limit in microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Mark {
    at: usize,
    micros: u32,
}

/// A [`Ticking`] counter that marks each limit it is asked for at its
/// place in the journal: every hold, settle and poll of a procedure asks
/// its counter for its limit before its first sample.
struct Marking<'a> {
    ticking: Ticking<'a>,
    length: &'a dyn Fn() -> usize,
    marks: core::cell::RefCell<std::vec::Vec<Mark>>,
}

impl oer_portable_settle::SettleCounter for Marking<'_> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.marks.borrow_mut().push(Mark {
            at: (self.length)(),
            micros: limit.micros(),
        });
        self.ticking.cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.ticking.sample()
    }
}

impl oer_portable_clock::Clock for Marking<'_> {
    fn now(&self) -> Instant {
        self.ticking.now()
    }
}

impl crate::executor::wait::WaitTally for Marking<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// [`on`] with a [`Marking`] counter: the marks beside the result and the
/// record.
fn on_marked<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord, std::vec::Vec<Mark>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let length = || log.accesses().len();
    let counter = Marking {
        ticking: Ticking(log.time()),
        length: &length,
        marks: core::cell::RefCell::new(std::vec::Vec::new()),
    };
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record, counter.marks.into_inner())
}

/// The record of a run without marks, from its accesses.
fn entries(
    accesses: &[oer_tools_test_journal::Access],
) -> std::vec::Vec<oer_tools_test_journal::Entry<oer_tools_test_journal::Unmarked>> {
    accesses
        .iter()
        .copied()
        .map(oer_tools_test_journal::Entry::Access)
        .collect()
}

/// One step of a run as [`timeline`] reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A force test.
    Force(PbusCommand),
    /// A write of the estimator's control: its start's and its
    /// measurement's enable.
    Control(bool, bool),
    /// A read of the estimator's ready status.
    Ready,
    /// A read of the estimator's activity indication.
    Activity,
    /// An analog command.
    Analog(oer_chips_esp32s31_hal::radio::phy::registers::journal::AnalogCommand),
    /// A settle, a hold or a poll's bound, of these microseconds.
    Settle(u32),
}

/// The force tests, the estimator's control writes, its ready and activity
/// reads, the analog commands and the marks of a run, in their order.
fn timeline(accesses: &[oer_tools_test_journal::Access], marks: &[Mark]) -> std::vec::Vec<Step> {
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::AnalogCommand;
    let mut steps = std::vec::Vec::new();
    let mut marks = marks.iter().peekable();
    for (index, access) in accesses.iter().enumerate() {
        while let Some(mark) = marks.next_if(|mark| mark.at <= index) {
            steps.push(Step::Settle(mark.micros));
        }
        let one = core::slice::from_ref(access);
        steps.extend(PbusCommand::of(one).into_iter().map(Step::Force));
        steps.extend(
            EstimatorControl::of(one)
                .into_iter()
                .map(|write| Step::Control(write.start, write.measurement)),
        );
        let reads = EstimatorReads::of(one);
        if reads.ready != 0 {
            steps.push(Step::Ready);
        }
        if reads.activity != 0 {
            steps.push(Step::Activity);
        }
        steps.extend(AnalogCommand::of(one).into_iter().map(Step::Analog));
    }
    steps.extend(marks.map(|mark| Step::Settle(mark.micros)));
    steps
}

/// `run` over the chip's blocks on `log`, TSENS acquired; the record it
/// left beside its result.
fn on<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Ticking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Ticking(log.time());
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        // TSENS is held from the cold RF-init's acquisition on, as the
        // leaves run under it.
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// A level's body: its fault when it `fails`, else nothing.
fn body(fails: bool) -> Result<(), PhyFault> {
    if fails { Err(PhyFault::Pbus) } else { Ok(()) }
}

/// The answers of the estimator over PBUS: ready as `ready` says, active
/// for `active` reads, with these accumulators.
fn estimator(ready: EstimatorReady, active: u32) -> EstimatorAnswers<PbusAnswers> {
    EstimatorAnswers {
        ready,
        active,
        dc: [0x1234, -0x0567, 0x0089_abcd],
        signal: SignalWords::Constant([0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567]),
        rest: PbusAnswers::Idle(HostIdle::AtFirstRead),
    }
}

/// The force tests `accesses` published.
fn forces(accesses: &[oer_tools_test_journal::Access]) -> std::vec::Vec<PbusCommand> {
    PbusCommand::of(accesses)
}

/// The command word's fields a force test of `value` at `selector` on
/// `path` publishes.
fn at(selector: Selector, path: PbusPath, value: u16) -> PbusCommand {
    PbusCommand::from(ForceTest::new(PbusPoint::new(selector, path), value))
}

/// The selector field of `selector`.
fn selector(selector: Selector) -> u8 {
    at(selector, PbusPath::First, 0).selector
}

/// The device models of the receive leaves' runs.
type Devices = PhyDevices<AsWritten>;

/// The chip's blocks over the models, marked.
type Marked<'h, 'a, A = Devices> = PhyHardware<'h, JournalPlacement<'a, A, runs::Mark>>;

/// The accumulators and the signal words the runs read.
const DC: [i32; 3] = [0x1234, -0x0567, 0x0089_abcd];
const WORDS: [i32; 4] = [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567];

/// The estimator ready as `ready` says, active for its first `active`
/// reads, with [`DC`] and [`WORDS`].
fn script(ready: Readiness, active: u32) -> EstimatorScript {
    EstimatorScript {
        ready,
        activity: Activity::First(active),
        accumulators: Accumulators::Constant(DC),
        signal: Signal::Constant(WORDS),
    }
}

/// The models: PBUS as `pbus` says, the estimator as `estimator` says,
/// the analog hosts idle at once, every other word as written.
fn devices_with(pbus: Pbus, estimator: EstimatorScript) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.pbus = pbus;
    devices.estimator = Estimator::new(estimator);
    devices
}

/// The models with PBUS idle at once and the estimator as `estimator`
/// says.
fn devices(estimator: EstimatorScript) -> Devices {
    devices_with(
        Pbus::new(PbusScript::Idle(HostIdle::AtFirstRead)),
        estimator,
    )
}

/// `run` over the chip's blocks on `log`, TSENS acquired as the leaves run
/// under it, on a marking counter: its result and the record it left.
fn marked<A: Answers, T>(
    log: &mut JournalLog<A, runs::Mark>,
    run: impl FnOnce(&runs::Marking<'_, A>, &mut Marked<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = runs::Marking::new(log);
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
fn same<A: Answers, T>(
    make: impl Fn() -> A,
    run: impl FnOnce(&runs::Marking<'_, A>, &mut Marked<'_, '_, A>, &mut PhyRecord) -> T,
    vendor: impl FnOnce(&runs::Marking<'_, A>, &mut Marked<'_, '_, A>),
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

/// The vendor's force test of `value` at `selector` on `path`, its busy
/// poll in the force test's 20 µs.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_test`).
fn vendor_force<A: Answers>(
    counter: &runs::Marking<'_, A>,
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
    .map_err(|_| ())
}

/// The vendor's `phy_iq_est_enable` at `control`: the configuration and
/// the start's enable, 1 µs, the measurement's enable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable`).
fn vendor_enable<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    control: u16,
) {
    use oer_chips_esp32s31_hal::{
        radio::phy::iq_estimator as estimator,
        types::{PhyEstimatorMeasurement, PhyEstimatorStart},
    };
    estimator::configure(hardware, control);
    estimator::set_start_enabled(hardware, PhyEstimatorStart::Enabled);
    settle(counter, 1);
    estimator::set_measurement_enabled(hardware, PhyEstimatorMeasurement::Enabled);
}

/// The vendor's wait for the estimator: here `not_ready` samples not
/// ready, each with the poll's hold of 1 µs, then the ready one when
/// `ready`. The hold and the count are ours (`READINESS_SAMPLES`).
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable` spins on the
/// ready bit).
fn vendor_poll<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    not_ready: u32,
    ready: bool,
) {
    use oer_chips_esp32s31_hal::radio::phy::iq_estimator as estimator;
    for _ in 0..not_ready {
        let _ = estimator::sample_readiness(hardware);
        settle(counter, 1);
    }
    if ready {
        let _ = estimator::sample_readiness(hardware);
    }
}

/// The vendor's `phy_iq_est_disable`: the measurement's disable, 1 µs, the
/// start's disable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_disable`).
fn vendor_disable<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
    use oer_chips_esp32s31_hal::{
        radio::phy::iq_estimator as estimator,
        types::{PhyEstimatorMeasurement, PhyEstimatorStart},
    };
    estimator::set_measurement_enabled(hardware, PhyEstimatorMeasurement::Disabled);
    settle(counter, 1);
    estimator::set_start_enabled(hardware, PhyEstimatorStart::Disabled);
}

/// The vendor's `phy_dc_iq_est` at `control`: the enable, the poll (here
/// `not_ready` samples not ready, then the ready one and the three
/// accumulators when `ready`), the disable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_dc_iq_est`).
fn vendor_estimate<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    control: u16,
    not_ready: u32,
    ready: bool,
) {
    vendor_enable(counter, hardware, control);
    vendor_poll(counter, hardware, not_ready, ready);
    if ready {
        let _ = oer_chips_esp32s31_hal::radio::phy::iq_estimator::read_dc_iq_accumulators(hardware);
    }
    vendor_disable(counter, hardware);
}

/// The vendor's force tests of `forces` in order, the one counted `stuck`
/// (from 0) running out and ending them: whether all ended.
fn vendor_forces<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
    stuck: Option<usize>,
) -> bool {
    for (index, &(selector, path, value)) in forces.iter().enumerate() {
        let failed = vendor_force(counter, hardware, selector, path, value).is_err();
        assert_eq!(failed, stuck == Some(index), "force {index}");
        if failed {
            return false;
        }
    }
    true
}

/// When the estimator reads ready, and the samples of its poll then not
/// ready: at once, after a few reads, at the poll's last read; one read
/// after it, and never, both of which the poll runs out at.
fn readiness() -> [(Readiness, u32, bool); 5] {
    [
        (Readiness::After(0), 0, true),
        (Readiness::After(3), 3, true),
        (Readiness::After(9_999), 9_999, true),
        (Readiness::After(10_000), 10_000, false),
        (Readiness::Never, 10_000, false),
    ]
}

const DC_IQ_REQUEST: PhyDcIqEstimateRequest = PhyDcIqEstimateRequest {
    iteration: 2,
    chain: 1,
    control: 0x0fa0,
    mode: 0,
};

/// The vendor's `phy_dc_iq_est`, whole, over each readiness and activity:
/// the estimate's outcome when ready, the activity the poll saw counted;
/// a poll that runs out is the estimate's fault, at its site.
#[test]
fn the_dc_iq_estimate_is_the_vendor_s() {
    use crate::calibration::estimator::{PhyDcIqAccumulatorSnapshot, calculate_dc_iq_estimate};
    for (ready, not_ready, readies) in readiness() {
        for active in [0, 1, 7] {
            let (result, record) = same(
                || devices(script(ready, active)),
                |counter, hardware, record| {
                    crate::calibration::estimator::dc_iq::<RomShortDelay, _>(
                        counter,
                        hardware,
                        DC_IQ_REQUEST,
                        record,
                        WaitSite::RxDcOffset,
                    )
                },
                |counter, hardware| {
                    vendor_estimate(counter, hardware, 0x0fa0, not_ready, readies);
                },
            );
            if readies {
                let outcome = result.expect("the estimate ends");
                assert_eq!(outcome.request, DC_IQ_REQUEST);
                assert_eq!(
                    outcome.estimate,
                    calculate_dc_iq_estimate(
                        DC_IQ_REQUEST,
                        PhyDcIqAccumulatorSnapshot {
                            i: 0x1234,
                            q: -0x0567,
                            power: 0x0089_abcd,
                        }
                    )
                );
                assert_eq!(
                    u32::from(outcome.readiness_activity_edges),
                    active.min(not_ready)
                );
                assert_eq!(record, PhyRecord::Clean);
            } else {
                assert_eq!(result, Err(PhyFault::EstimatorReady));
                assert_eq!(record.count(), 1);
                assert_eq!(
                    record.last(),
                    Some(ExhaustedWait {
                        site: WaitSite::RxDcOffset,
                        transaction: Transaction::EstimatorReady,
                    })
                );
            }
        }
    }
}

/// The vendor's `phy_pbus_rx_dco_cal` under `phy_xtal_duty_cal`: the
/// control cleared, the BB group's second result read, the set-up's four
/// force tests (the initial I and Q at the first paths, both second paths
/// 0x100), then each round's two codes, its 10 µs and its estimate at
/// control 0x0fa0; the control left. The run ends at the force test
/// `stuck` (counted from 0) that runs out, or at the first estimate when
/// `never` ready.
///
/// SOURCE: ROM_REV0_PHY_RX_DCO_CAL, BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
fn vendor_rx_dco<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    initial: [u16; 2],
    rounds: &[[u16; 2]],
    stuck: Option<usize>,
    never: bool,
    not_ready: u32,
) {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB};
    use oer_chips_esp32s31_hal::radio::phy::{pbus::read_result, rx_dco};
    rx_dco::clear_control(hardware);
    let _ = read_result(hardware, PbusPoint::new(Bb, Second));
    let mut forces = 0_usize;
    let mut force = |counter, hardware: &mut Marked<'_, '_, A>, selector, path, value| {
        let failed = vendor_force(counter, hardware, selector, path, value).is_err();
        assert_eq!(failed, stuck == Some(forces), "force {forces}");
        forces += 1;
        !failed
    };
    let [i, q] = initial;
    let set_up = [
        (DcoA, First, i),
        (DcoB, First, q),
        (DcoA, Second, 0x100),
        (DcoB, Second, 0x100),
    ];
    let completed = 'run: {
        for (selector, path, value) in set_up {
            if !force(counter, hardware, selector, path, value) {
                break 'run false;
            }
        }
        for [i, q] in rounds {
            if !force(counter, hardware, DcoA, First, *i)
                || !force(counter, hardware, DcoB, First, *q)
            {
                break 'run false;
            }
            settle(counter, 10);
            if never {
                vendor_estimate(counter, hardware, 0x0fa0, 10_000, false);
                break 'run false;
            }
            vendor_estimate(counter, hardware, 0x0fa0, not_ready, true);
        }
        true
    };
    let _ = completed;
    rx_dco::leave_control(hardware);
}

mod rx_dc_offset {
    use super::*;

    const CONFIGURATIONS: [[u32; 2]; 2] = [[0x0100_0100; 2], [0xfff0_0010, 0x55aa_aa55]];
    /// Each configuration's initial I and Q: its first word's halves.
    const INITIAL: [[u16; 2]; 2] = [[0x0100, 0x0100], [0x0010, 0xfff0]];

    /// Accumulators of an offset far outside every threshold: an estimate
    /// of I 4 192 and Q -4 192 at control 0x0fa0.
    const FAR: [i32; 3] = [0x3fff_0000, -0x3fff_0000, 0x7fff_ffff];

    /// The calibration on `devices` against the vendor's rounds: its result
    /// and record.
    fn run(
        devices: impl Fn() -> Devices,
        configuration: [u32; 2],
        initial: [u16; 2],
        rounds: &[[u16; 2]],
        stuck: Option<usize>,
        never: bool,
    ) -> (
        Result<crate::rx::dc_offset::PhyRxDcoOutcome, PhyFault>,
        PhyRecord,
    ) {
        let (result, record) = same(
            devices,
            |counter, hardware, record| {
                crate::rx::dc_offset::rx_dco::<RomShortDelay, _>(
                    counter,
                    hardware,
                    configuration,
                    record,
                    WaitSite::RxDcOffset,
                )
            },
            |counter, hardware| vendor_rx_dco(counter, hardware, initial, rounds, stuck, never, 0),
        );
        (result, record)
    }

    /// The estimator ready at once with `dc`.
    fn constant(dc: [i32; 3]) -> EstimatorScript {
        EstimatorScript {
            accumulators: Accumulators::Constant(dc),
            ..script(Readiness::After(0), 0)
        }
    }

    /// Twelve rounds from `initial`, each moving I by `step_i` and Q by
    /// `step_q` less, as the codes' sixteen bits wrap.
    fn moving(initial: [u16; 2], step: impl Fn(u16) -> (u16, u16)) -> std::vec::Vec<[u16; 2]> {
        let [mut i, mut q] = initial;
        (0..12)
            .map(|round| {
                let codes = [i, q];
                let (step_i, step_q) = step(round);
                i = i.wrapping_sub(step_i);
                q = q.wrapping_sub(step_q);
                codes
            })
            .collect()
    }

    /// An offset within the threshold ends the calibration at its first
    /// round, the configuration as it came.
    #[test]
    fn an_offset_within_the_threshold_converges_at_once() {
        for (configuration, initial) in CONFIGURATIONS.into_iter().zip(INITIAL) {
            let (result, record) = run(
                || devices(constant([0, 0, 0x40])),
                configuration,
                initial,
                &[initial],
                None,
                false,
            );
            let outcome = result.expect("the calibration ends");
            assert!(outcome.converged);
            assert_eq!(outcome.iterations, 1);
            assert_eq!(outcome.configuration, configuration);
            assert_eq!(record, PhyRecord::Clean);
        }
    }

    /// An offset outside the threshold at every round: each round forces
    /// the codes the last one moved by the estimate itself (the step of an
    /// estimate weighed against itself, with no population: I 4 192, Q
    /// -4 192), twelve rounds, and the configuration ends with the codes of
    /// the last move, its second word as it came.
    #[test]
    fn an_offset_outside_the_threshold_moves_the_codes_for_twelve_rounds() {
        for (configuration, initial) in CONFIGURATIONS.into_iter().zip(INITIAL) {
            let rounds = moving(initial, |_| (4_192, 4_192_u16.wrapping_neg()));
            let (result, record) = run(
                || devices(constant(FAR)),
                configuration,
                initial,
                &rounds,
                None,
                false,
            );
            let outcome = result.expect("the calibration ends");
            assert!(!outcome.converged);
            assert_eq!(outcome.iterations, 12);
            assert_eq!(
                (outcome.last_estimate.i, outcome.last_estimate.q),
                (4_192, -4_192)
            );
            let [i, q] = initial;
            let (i, q) = (i.wrapping_sub(12 * 4_192), q.wrapping_add(12 * 4_192));
            assert_eq!(
                outcome.configuration,
                [u32::from(i) | (u32::from(q) << 16), configuration[1]]
            );
            assert_eq!(record, PhyRecord::Clean);
        }
    }

    /// The threshold follows the population of the BB group's second
    /// result's low six bits: an offset at it converges at the first round,
    /// one past it does not.
    #[test]
    fn the_threshold_follows_the_population_of_the_pbus_result() {
        // Populations zero through six, and the threshold of each.
        for (population, threshold) in [2, 2, 4, 4, 10, 10, 10].into_iter().enumerate() {
            for (offset, converged) in [(threshold, true), (threshold + 1, false)] {
                // One unit of the estimate: its shift and its control plus
                // one.
                let accumulator = offset * ((0x0fa0 + 1) << 6);
                let mut log = JournalLog::marked(devices_with(
                    Pbus::with_bb_results(
                        PbusScript::Idle(HostIdle::AtFirstRead),
                        Some([0, (1 << population) - 1]),
                    ),
                    constant([accumulator, -accumulator, 0x40]),
                ));
                let (result, _) = marked(&mut log, |counter, hardware, record| {
                    crate::rx::dc_offset::rx_dco::<RomShortDelay, _>(
                        counter,
                        hardware,
                        CONFIGURATIONS[0],
                        record,
                        WaitSite::RxDcOffset,
                    )
                });
                let outcome = result.expect("the calibration ends");
                assert_eq!(
                    outcome.iterations == 1,
                    converged,
                    "population {population}, offset {offset}"
                );
            }
        }
    }

    /// The BB group's second result sets the step: four of its low six
    /// bits set, and 4 in its field above them, shift the estimate by five
    /// (4 192 by five: 131).
    #[test]
    fn the_pbus_result_sets_the_step() {
        for (configuration, initial) in CONFIGURATIONS.into_iter().zip(INITIAL) {
            let rounds = moving(initial, |_| (131, 131_u16.wrapping_neg()));
            let (result, record) = run(
                || {
                    devices_with(
                        Pbus::with_bb_results(
                            PbusScript::Idle(HostIdle::AtFirstRead),
                            Some([0, 0b100_111100]),
                        ),
                        constant(FAR),
                    )
                },
                configuration,
                initial,
                &rounds,
                None,
                false,
            );
            let outcome = result.expect("the calibration ends");
            assert!(!outcome.converged);
            let [i, q] = initial;
            let (i, q) = (i.wrapping_sub(12 * 131), q.wrapping_add(12 * 131));
            assert_eq!(
                outcome.configuration,
                [u32::from(i) | (u32::from(q) << 16), configuration[1]]
            );
            assert_eq!(record, PhyRecord::Clean);
        }
    }

    /// An offset within the threshold on one side alone: that side's code
    /// stays, the other's moves, and no round converges.
    #[test]
    fn an_offset_within_the_threshold_on_one_side_moves_only_the_other() {
        for (dc, steps) in [
            (
                [0, -0x3fff_0000, 0x7fff_ffff],
                (0, 4_192_u16.wrapping_neg()),
            ),
            ([0x3fff_0000, 0, 0x7fff_ffff], (4_192, 0)),
        ] {
            let rounds = moving(INITIAL[1], |_| steps);
            let (result, _) = run(
                || devices(constant(dc)),
                CONFIGURATIONS[1],
                INITIAL[1],
                &rounds,
                None,
                false,
            );
            let outcome = result.expect("the calibration ends");
            assert!(!outcome.converged);
            assert_eq!(outcome.iterations, 12);
        }
    }

    /// Every round's step weighs its estimate against the round before's,
    /// the first round's against itself, and is halved where the change
    /// exceeds one and a half of the estimate: an I of -1 000 at the first
    /// round and 100 after halves the second round's step (50); of -50 and
    /// 100, a change of just one and a half of it, does not (100). The
    /// later rounds step by the estimate, the first by its own.
    #[test]
    fn every_step_weighs_its_estimate_against_the_one_before() {
        let divided = 64 * (0x0fa0 + 1);
        for (first, second_step) in [(-1_000, 50), (-50, 100)] {
            let rounds = moving(INITIAL[1], |round| match round {
                0 => ((first as i16) as u16, 0),
                1 => (second_step, 0),
                _ => (100, 0),
            });
            let (result, _) = run(
                || {
                    devices(EstimatorScript {
                        accumulators: Accumulators::Changing {
                            before: [first * divided, 0, 0x7fff_ffff],
                            from: 1,
                            after: [100 * divided, 0, 0x7fff_ffff],
                        },
                        ..script(Readiness::After(0), 0)
                    })
                },
                CONFIGURATIONS[1],
                INITIAL[1],
                &rounds,
                None,
                false,
            );
            assert!(!result.expect("the calibration ends").converged, "{first}");
        }
    }

    /// A force test that runs out, or an estimate that never gets ready,
    /// is the calibration's fault at its site; the control is left.
    #[test]
    fn a_fault_leaves_the_control() {
        let rounds = moving(INITIAL[1], |_| (4_192, 4_192_u16.wrapping_neg()));
        for stuck in [0, 3, 4, 9] {
            let (result, record) = run(
                || devices_with(Pbus::new(PbusScript::StuckFrom(stuck)), constant(FAR)),
                CONFIGURATIONS[1],
                INITIAL[1],
                &rounds,
                Some(stuck),
                false,
            );
            assert_eq!(result, Err(PhyFault::Pbus));
            assert_eq!(record.count(), 1);
            assert!(matches!(
                record.last(),
                Some(ExhaustedWait {
                    site: WaitSite::RxDcOffset,
                    ..
                })
            ));
        }
        let (result, record) = run(
            || devices(script(Readiness::Never, 0)),
            CONFIGURATIONS[1],
            INITIAL[1],
            &rounds,
            None,
            true,
        );
        assert_eq!(result, Err(PhyFault::EstimatorReady));
        assert_eq!(record.count(), 1);
    }
}

/// The RX DC offset's control held cleared, a level run by its scope.
mod control_cleared {
    use super::*;
    use crate::rx::dc_offset::ControlCleared;

    /// The take-down runs once on either arm: by the scope on the body's
    /// end and on its failure. The field is cleared once and left once,
    /// and the answer is the body's.
    ///
    /// SOURCE: ROM_REV0_PHY_RX_DCO_CAL, BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
    #[test]
    fn the_take_down_runs_once_on_either_arm() {
        for fails in [false, true] {
            let (result, record) = same(
                || devices(EstimatorScript::QUIET),
                |_, hardware, _| {
                    crate::scope::within(ControlCleared::new(hardware), |_| body(fails))
                },
                |_, hardware| {
                    oer_chips_esp32s31_hal::radio::phy::rx_dco::clear_control(hardware);
                    oer_chips_esp32s31_hal::radio::phy::rx_dco::leave_control(hardware);
                },
            );
            assert_eq!(result, body(fails), "fails: {fails}");
            assert_eq!(record, PhyRecord::Clean, "fails: {fails}");
        }
    }
}

/// The vendor's `phy_check_rx_sat`: PBUS in its debug mode, its eleven
/// force tests, 5 µs, 100 samples of the activity indication, the work
/// mode written back on every way out.
mod rx_saturation {
    use super::*;
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};

    /// The eleven force tests, as the vendor's check forces them.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_CHECK_RX_SAT (`phy_check_rx_sat`).
    fn forces(parameter_002: u8) -> [(Selector, PbusPath, u16); 11] {
        [
            (RftxA, First, 0),
            (RftxA, Second, 1),
            (RftxB, First, 0),
            (Rfrx, First, 0x40),
            (Rfrx, Second, u16::from(parameter_002)),
            (Bb, First, 0x189),
            (Bb, Second, 0),
            (DcoA, First, 0x100),
            (DcoB, First, 0x100),
            (DcoA, Second, 0x100),
            (DcoB, Second, 0x100),
        ]
    }

    #[test]
    fn the_rx_saturation_forces_samples_and_takes_the_debug_mode_down() {
        use oer_chips_esp32s31_hal::radio::phy::{iq_estimator, pbus::port};
        use oer_chips_family_radio_phy::pbus::{configure_debug_mode, configure_work_mode};
        for stuck in [None, Some(0), Some(5), Some(10)] {
            for active in [0, 1, 42, 100, 200] {
                for parameter_002 in [0, 0x5a] {
                    let pbus = stuck.map_or(PbusScript::Idle(HostIdle::AtFirstRead), |stuck| {
                        PbusScript::StuckFrom(stuck)
                    });
                    let (result, record) = same(
                        || devices_with(Pbus::new(pbus), script(Readiness::Never, active)),
                        |counter, hardware, record| {
                            crate::rx::saturation::rx_saturation::<RomShortDelay, _>(
                                counter,
                                hardware,
                                parameter_002,
                                record,
                                WaitSite::RxSaturation,
                            )
                        },
                        |counter, hardware| {
                            configure_debug_mode(&mut port(hardware));
                            if vendor_forces(counter, hardware, &forces(parameter_002), stuck) {
                                settle(counter, 5);
                                for _ in 0..100 {
                                    let _ = iq_estimator::sample_activity(hardware);
                                }
                            }
                            let _ = configure_work_mode(&mut port(hardware));
                        },
                    );
                    match stuck {
                        None => {
                            let measured = result.expect("the check ends");
                            assert_eq!(u32::from(measured.saturated_samples), active.min(100));
                            assert_eq!(record, PhyRecord::Clean);
                        }
                        Some(_) => {
                            assert_eq!(result, Err(PhyFault::Pbus));
                            assert_eq!(record.count(), 1);
                            assert!(matches!(
                                record.last(),
                                Some(ExhaustedWait {
                                    site: WaitSite::RxSaturation,
                                    transaction: Transaction::Pbus(_),
                                })
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// The signal power, as the vendor's `phy_get_rx_sig_pwr` measures it.
mod signal_power {
    use super::*;

    /// The vendor's power of `words` at `shift`: each word shifted right
    /// by the shift less two (five bits of it), the sums of I and Q and
    /// the difference of their differences squared and added.
    fn power(shift: u8, [sum_i, difference_i, difference_q, sum_q]: [i32; 4]) -> i64 {
        let right = u32::from(shift.wrapping_sub(2)) & 0x1f;
        let sum = i64::from((sum_i >> right).wrapping_add(sum_q >> right));
        let difference = i64::from((difference_i >> right).wrapping_sub(difference_q >> right));
        sum.wrapping_mul(sum)
            .wrapping_add(difference.wrapping_mul(difference))
    }

    /// Both PHY clocks on, TX first, the estimator disabled and enabled
    /// again with the shift's control, the poll; ready, one measurement and
    /// the estimator left enabled; not, the estimator disabled and the
    /// measurement's fault at its site.
    ///
    /// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_get_rx_sig_pwr`).
    #[test]
    fn the_signal_power_enables_polls_and_measures() {
        use oer_chips_esp32s31_hal::{
            radio::phy::{iq_estimator, pbus},
            types::PhyClockPair::Enabled,
        };
        for (ready, not_ready, readies) in readiness() {
            for (shift, control) in [(2, 0x4), (12, 0x1000), (33, 0x2)] {
                let (result, record) = same(
                    || devices(script(ready, 0)),
                    |counter, hardware, record| {
                        crate::rx::signal_power::signal_power::<RomShortDelay, _>(
                            counter,
                            hardware,
                            shift,
                            record,
                            WaitSite::CrystalDuty,
                        )
                    },
                    |counter, hardware| {
                        pbus::configure_tx_clock(hardware, Enabled);
                        pbus::configure_rx_clock(hardware, Enabled);
                        vendor_disable(counter, hardware);
                        vendor_enable(counter, hardware, control);
                        vendor_poll(counter, hardware, not_ready, readies);
                        if readies {
                            let _ = iq_estimator::read_signal_power(hardware);
                        } else {
                            vendor_disable(counter, hardware);
                        }
                    },
                );
                if readies {
                    assert_eq!(result, Ok(power(shift, WORDS)), "{shift}");
                    assert_eq!(record, PhyRecord::Clean);
                } else {
                    assert_eq!(result, Err(PhyFault::EstimatorReady));
                    assert_eq!(
                        record.last(),
                        Some(ExhaustedWait {
                            site: WaitSite::CrystalDuty,
                            transaction: Transaction::EstimatorReady,
                        })
                    );
                }
            }
        }
    }
}

mod crystal_duty {
    use super::*;
    use crate::analog::{
        crystal_duty::{XtalDutyCalibrationOutcome, XtalDutyCalibrationParameters},
        i2c::{Address, analog_i2c},
        rfpll::journal_tests::{AT_ONCE, Synthesizer, models, vendor_direct_frequency},
    };
    use PbusPath::{First, Second};
    use Selector::{Bb, Rfrx, RftxA, RftxB};
    use oer_chips_esp32s31_hal::radio::phy::devices::{AnalogAsWritten, AnalogSpace};

    /// The analog bytes of a run: the initial duty's field reads `initial`,
    /// the RFPLL's bytes read as [`Synthesizer::SHORT`] gives them, every
    /// other register as written (made up for a test).
    pub(super) struct Bytes {
        initial: u8,
        reads: core::cell::Cell<std::collections::BTreeMap<Address, u32>>,
        rest: AnalogAsWritten,
    }

    impl core::fmt::Debug for Bytes {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("Bytes")
                .field("initial", &self.initial)
                .finish_non_exhaustive()
        }
    }

    impl AnalogSpace for Bytes {
        fn written(&self, address: Address, byte: u8, now: u32) {
            self.rest.written(address, byte, now);
        }

        fn answer(&self, address: Address, now: u32) -> u8 {
            let initial = analog_i2c::ulp_bod::xtal_duty_initial::XTAL_DUTY_INITIAL;
            if address == initial.address() {
                return initial
                    .place(self.initial)
                    .map_or(0, |field| field.apply(self.rest.answer(address, now)));
            }
            let mut reads = self.reads.take();
            let earlier = reads.get(&address).copied().unwrap_or(0);
            reads.insert(address, earlier.saturating_add(1));
            self.reads.set(reads);
            Synthesizer::SHORT
                .byte(address, earlier)
                .unwrap_or_else(|| self.rest.answer(address, now))
        }
    }

    /// The models of a crystal duty's run.
    pub(super) type Crystal = PhyDevices<AsWritten, Bytes>;

    /// The signal's power by measurement: constant (49 at shift 12); in
    /// pairs of 1 and 1 600 in turn, so that every sample and every repeat
    /// of a candidate lies outside its bounds; or constant but for the four
    /// samples of one candidate of the first pass, which read 1. At shift
    /// 12 a power is the square of the sum of I over 1 024.
    #[derive(Clone, Copy, Debug)]
    pub(super) enum Power {
        Flat,
        Alternating,
        Dip(u8),
        /// Powers of 16 but for the first pass's first candidate's fourth
        /// sample, 9: on its lower bound.
        Edge,
    }

    impl Power {
        const fn signal(self) -> Signal {
            match self {
                Self::Edge => Signal::Dip {
                    words: [4 << 10, 0, 0, 0],
                    low: [3 << 10, 0, 0, 0],
                    from: 3,
                    count: 1,
                },
                Self::Flat => Signal::Constant([7 << 10, 0, 0, 0]),
                Self::Alternating => Signal::InPairs([1 << 10, 0, 0, 0], [40 << 10, 0, 0, 0]),
                Self::Dip(candidate) => Signal::Dip {
                    words: [7 << 10, 0, 0, 0],
                    low: [1 << 10, 0, 0, 0],
                    from: 4 * candidate as u32,
                    count: 4,
                },
            }
        }
    }

    /// The models: the initial duty `initial`, the estimator ready as
    /// `ready` says, the signal as `power` says, PBUS as `pbus` says.
    pub(super) fn crystal(
        initial: u8,
        ready: Readiness,
        power: Power,
        pbus: PbusScript,
    ) -> Crystal {
        let mut devices = models(
            AT_ONCE,
            Bytes {
                initial,
                reads: core::cell::Cell::new(std::collections::BTreeMap::new()),
                rest: AnalogAsWritten::new(0),
            },
        );
        devices.pbus = Pbus::new(pbus);
        devices.estimator = Estimator::new(EstimatorScript {
            signal: power.signal(),
            ..script(ready, 0)
        });
        devices
    }

    pub(super) const PARAMETER: XtalDutyCalibrationParameters = XtalDutyCalibrationParameters {
        restore_duty: 0x21,
        rf_frequency_offset_base: 0x31,
        pbus_rx_path_value: 0x42,
    };

    /// The vendor's first candidate around the initial duty.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
    const fn first(initial: u8) -> u8 {
        match initial {
            0..=11 => initial,
            12..=47 => initial - 12,
            _ => initial - 24,
        }
    }

    /// The analog bus's observation of a command, as the vendor's busy
    /// poll: 20 µs, ours.
    const OBSERVATION: u64 = 20;

    fn duty_write<A: Answers>(
        counter: &runs::Marking<'_, A>,
        hardware: &mut Marked<'_, '_, A>,
        duty: u8,
    ) {
        use oer_chips_esp32s31_hal::{
            peripherals::analog_bus::{self, routed},
            radio::phy::registers::analog_master,
        };
        analog_bus::write_byte(
            analog_master(hardware),
            routed(analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS).expect("a host serves it"),
            duty,
            runs::poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }

    fn path_off<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
        use oer_chips_esp32s31_hal::{
            peripherals::analog_bus::{self, routed_field},
            radio::phy::registers::analog_master,
        };
        analog_bus::write_field(
            analog_master(hardware),
            routed_field(
                analog_i2c::ulp_bod::xtal_duty_calibration_path_enable::XTAL_DUTY_CALIBRATION_PATH_ENABLE,
            )
            .expect("a host serves it")
            .place(0)
            .expect("within the field"),
            runs::poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }

    /// The vendor's `phy_get_rx_sig_pwr` at shift 12, `not_ready` samples
    /// not ready before the ready one.
    ///
    /// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_get_rx_sig_pwr`).
    fn vendor_power<A: Answers>(
        counter: &runs::Marking<'_, A>,
        hardware: &mut Marked<'_, '_, A>,
        not_ready: u32,
    ) {
        use oer_chips_esp32s31_hal::{
            radio::phy::{iq_estimator, pbus},
            types::PhyClockPair::Enabled,
        };
        pbus::configure_tx_clock(hardware, Enabled);
        pbus::configure_rx_clock(hardware, Enabled);
        vendor_disable(counter, hardware);
        vendor_enable(counter, hardware, 0x1000);
        vendor_poll(counter, hardware, not_ready, true);
        let _ = iq_estimator::read_signal_power(hardware);
    }

    /// A pass's set-up's ten force tests.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
    const SET_UP: [(Selector, PbusPath, u16); 10] = [
        (RftxA, First, 0),
        (RftxA, Second, 1),
        (RftxB, First, 0),
        (Rfrx, First, 0x40),
        (Rfrx, Second, PARAMETER.pbus_rx_path_value as u16),
        (Bb, First, 0x189),
        (Bb, Second, 0xf0),
        (Rfrx, First, 0x43),
        (Bb, First, 0x38),
        (Bb, First, 0x189),
    ];

    /// Where a run of the vendor's order ends.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum End {
        /// Both passes whole.
        Whole,
        /// The first pass's first set-up force test runs out, and every one
        /// after it.
        SetUp,
        /// The first pass's RX DC offset's first estimate never gets ready.
        NeverReady,
        /// The second pass's take-down's three force tests run out.
        TakeDown,
    }

    /// A pass's take-down: the tone off, both clocks off, three force
    /// tests (each running out when `stuck`), the work mode.
    fn take_down<A: Answers>(
        counter: &runs::Marking<'_, A>,
        hardware: &mut Marked<'_, '_, A>,
        stuck: bool,
    ) {
        use oer_chips_esp32s31_hal::{
            radio::phy::{agc, pbus},
            system::owner::SharedPhyAccess,
            types::PhyClockPair::Disabled,
        };
        counter.label("the pass's take-down");
        hardware.stop_calibration_tone(0x80, 0x28);
        pbus::configure_rx_clock(hardware, Disabled);
        pbus::configure_tx_clock(hardware, Disabled);
        for (selector, path) in [(Rfrx, First), (Bb, First), (Bb, Second)] {
            let ran_out = vendor_force(counter, hardware, selector, path, 0).is_err();
            assert_eq!(ran_out, stuck);
        }
        assert!(oer_chips_family_radio_phy::pbus::configure_work_mode(
            &mut pbus::port(hardware)
        ));
        settle(counter, 1);
        agc::configure_pbus_work_mode_pulse(hardware);
        settle(counter, 2);
        agc::clear_pbus_work_mode_pulse(hardware);
    }

    /// The vendor's `phy_xtal_duty_cal`: the initial duty read, the path
    /// off; then each pass at 0x988 and 0x9b0: the path off, the initial
    /// duty, the frequency five codes below (its SDM's values `sdm`), the
    /// tone and both clocks on, the debug mode and ten force tests, the RX
    /// DC offset in its cleared control, 24 candidates (each written, 20
    /// µs, `measurements` signal powers, each poll `not_ready` samples not
    /// ready before the ready one), the duty to restore, and the
    /// take-down. The second pass restores the first's winner `won`. A
    /// fault ends the run at `end` after the pass's take-down.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL,
    /// ROM_REV0_PHY_PBUS.
    #[expect(
        clippy::too_many_arguments,
        reason = "the vendor run's inputs, each a test's"
    )]
    fn vendor<A: Answers>(
        counter: &runs::Marking<'_, A>,
        hardware: &mut Marked<'_, '_, A>,
        initial: u8,
        not_ready: u32,
        measurements: u32,
        sdm: [[u8; 4]; 2],
        won: u8,
        end: End,
    ) {
        use oer_chips_esp32s31_hal::{
            peripherals::analog_bus::{self, routed_field},
            radio::phy::{pbus, registers::analog_master, rx_dco},
            system::owner::SharedPhyAccess,
            types::PhyClockPair::Enabled,
        };
        let _initial = analog_bus::read_field(
            analog_master(hardware),
            routed_field(analog_i2c::ulp_bod::xtal_duty_initial::XTAL_DUTY_INITIAL)
                .expect("a host serves it"),
            runs::poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
        path_off(counter, hardware);
        for (pass, restore) in [PARAMETER.restore_duty, won].into_iter().enumerate() {
            counter.label("a pass: the path, the initial duty, the frequency");
            path_off(counter, hardware);
            duty_write(counter, hardware, initial);
            vendor_direct_frequency(counter, hardware, sdm[pass]);
            counter.label("the pass's set-up");
            hardware.start_calibration_tone(0x80, 0);
            pbus::configure_rx_clock(hardware, Enabled);
            pbus::configure_tx_clock(hardware, Enabled);
            oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
            let forces = SET_UP;
            if end == End::SetUp {
                assert!(!vendor_forces(counter, hardware, &forces, Some(0)));
                take_down(counter, hardware, true);
                return;
            }
            assert!(vendor_forces(counter, hardware, &forces, None));
            counter.label("the RX DC offset");
            rx_dco::clear_control(hardware);
            vendor_rx_dco(
                counter,
                hardware,
                [0x100, 0x100],
                &[[0x100, 0x100]],
                None,
                end == End::NeverReady,
                not_ready,
            );
            rx_dco::leave_control(hardware);
            if end == End::NeverReady {
                take_down(counter, hardware, false);
                return;
            }
            counter.label("the candidates");
            for offset in 0..24 {
                duty_write(counter, hardware, first(initial) + offset);
                settle(counter, 20);
                for _ in 0..measurements {
                    vendor_power(counter, hardware, not_ready);
                }
            }
            duty_write(counter, hardware, restore);
            take_down(counter, hardware, end == End::TakeDown && pass == 1);
        }
    }

    /// The SDM's values of each pass's frequency, 0x983 and 0x9ab at
    /// crystal 0x31.
    const SDM: [[u8; 4]; 2] = [[0x31, 0x2a, 0xaa, 0x05], [0x32, 0x80, 0x00, 0x00]];

    /// The calibration on `make`'s models, against the vendor's order.
    fn calibrated(
        make: impl Fn() -> Crystal,
        initial: u8,
        not_ready: u32,
        measurements: u32,
        won: u8,
        end: End,
    ) -> (Result<XtalDutyCalibrationOutcome, PhyFault>, PhyRecord) {
        same(
            make,
            |counter, hardware, record| {
                crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                    counter,
                    hardware,
                    PARAMETER,
                    record,
                    WaitSite::CrystalDuty,
                )
            },
            |counter, hardware| {
                vendor(
                    counter,
                    hardware,
                    initial,
                    not_ready,
                    measurements,
                    SDM,
                    won,
                    end,
                );
            },
        )
    }

    /// Two passes, at 0x988 and 0x9b0, in the vendor's order. The
    /// candidate of least power wins, the first of equals; the second pass
    /// restores the first's winner.
    #[test]
    fn two_passes_search_their_candidates_and_the_least_power_wins() {
        // The initial duty puts the first candidate in each of its three
        // ranges, and on each side of each bound between them.
        for initial in [0x05, 11, 12, 0x1e, 47, 48, 0x3c] {
            for not_ready in [0, 2] {
                let first = first(initial);
                let (result, record) = calibrated(
                    || {
                        crystal(
                            initial,
                            Readiness::After(not_ready),
                            Power::Dip(5),
                            PbusScript::Idle(HostIdle::AtFirstRead),
                        )
                    },
                    initial,
                    not_ready,
                    4,
                    first + 5,
                    End::Whole,
                );
                let outcome = result.expect("the calibration ends");
                assert_eq!(record, PhyRecord::Clean);
                assert_eq!(outcome.initial_duty, initial);
                assert_eq!(outcome.low_frequency.frequency_code, 0x988);
                assert_eq!(outcome.low_frequency.best_candidate, first + 5);
                assert_eq!(outcome.low_frequency.best_filtered_power, 1);
                assert_eq!(outcome.high_frequency.frequency_code, 0x9b0);
                assert_eq!(outcome.high_frequency.best_candidate, first);
                assert_eq!(outcome.high_frequency.best_filtered_power, 49);
            }
        }
    }

    /// A sample outside two thirds to three halves of its candidate's mean
    /// is measured again, twice at most, and the last measurement kept:
    /// samples of 1 and 1 600 in pairs keep a mean of 800, each candidate
    /// measured twelve times.
    #[test]
    fn a_sample_outside_its_bounds_is_measured_again() {
        let (result, _) = calibrated(
            || {
                crystal(
                    0x1e,
                    Readiness::After(0),
                    Power::Alternating,
                    PbusScript::Idle(HostIdle::AtFirstRead),
                )
            },
            0x1e,
            0,
            12,
            first(0x1e),
            End::Whole,
        );
        let outcome = result.expect("the calibration ends");
        assert_eq!(outcome.low_frequency.best_filtered_power, 800);
        assert_eq!(outcome.high_frequency.best_filtered_power, 800);
    }

    /// A sample on its lower bound lies inside it and is kept: powers of
    /// 16, 16, 16 and 9 make a mean of 14 and a lower bound of 9, and no
    /// candidate is measured again.
    #[test]
    fn a_sample_on_its_lower_bound_is_kept() {
        let (result, _) = calibrated(
            || {
                crystal(
                    0x1e,
                    Readiness::After(0),
                    Power::Edge,
                    PbusScript::Idle(HostIdle::AtFirstRead),
                )
            },
            0x1e,
            0,
            4,
            first(0x1e),
            End::Whole,
        );
        let outcome = result.expect("the calibration ends");
        assert_eq!(outcome.high_frequency.best_filtered_power, 16);
        // The first candidate's filtered power: its four samples, kept.
        assert_eq!(outcome.low_frequency.best_filtered_power, (3 * 16 + 9) / 4);
    }

    /// A fault ends the calibration with it, after its pass's take-down:
    /// the first set-up force test running out, and every one after it;
    /// the RX DC offset's first estimate never ready; the last pass's
    /// take-down's three force tests running out, each a record, every
    /// write after them made. A whole run publishes 38 force tests: each
    /// pass ten of its set-up, six of its RX DC offset, three of its
    /// take-down.
    #[test]
    fn a_fault_ends_the_calibration_after_its_pass_s_take_down() {
        let cases = [
            (
                End::SetUp,
                Readiness::After(0),
                PbusScript::StuckFrom(0),
                PhyFault::Pbus,
                1 + 3,
            ),
            (
                End::NeverReady,
                Readiness::Never,
                PbusScript::Idle(HostIdle::AtFirstRead),
                PhyFault::EstimatorReady,
                1,
            ),
            (
                End::TakeDown,
                Readiness::After(0),
                PbusScript::StuckFrom(38 - 3),
                PhyFault::Pbus,
                3,
            ),
        ];
        for (end, ready, pbus, fault, records) in cases {
            let (result, record) = calibrated(
                || crystal(0x1e, ready, Power::Flat, pbus),
                0x1e,
                0,
                4,
                first(0x1e),
                end,
            );
            assert_eq!(result.map(|_| ()), Err(fault), "{end:?}");
            assert_eq!(record.count(), records, "{end:?}");
            assert!(
                matches!(
                    record.last(),
                    Some(ExhaustedWait {
                        site: WaitSite::CrystalDuty,
                        ..
                    })
                ),
                "{end:?}"
            );
        }
    }

    /// The bound counts what the longest run does: in each pass 24
    /// candidates, each measured twelve times when every sample and every
    /// repeat lies outside its bounds (the vendor's order above holds that
    /// count); it is the sum of that run's counts, and that run spins
    /// within it.
    #[test]
    fn the_crystal_duty_spins_within_its_bound() {
        let ((outcome, micros), _) = same(
            || {
                crystal(
                    0x1e,
                    Readiness::After(0),
                    Power::Alternating,
                    PbusScript::Idle(HostIdle::AtFirstRead),
                )
            },
            |counter, hardware, record| {
                let outcome = crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                    counter,
                    hardware,
                    PARAMETER,
                    record,
                    WaitSite::CrystalDuty,
                );
                (outcome, oer_portable_clock::Clock::now(counter).as_micros())
            },
            |counter, hardware| {
                vendor(counter, hardware, 0x1e, 0, 12, SDM, first(0x1e), End::Whole);
            },
        );
        assert!(outcome.is_ok(), "{outcome:?}");
        // Each pass: the initial duty, 24 candidates, the restored duty;
        // 24 candidates measured twelve times.
        let writes: u64 = 2 * (1 + 24 + 1);
        let measurements: u64 = 2 * 24 * 12;
        assert_eq!(
            measurements / 2,
            24 * crate::analog::crystal_duty::CANDIDATE_MEASUREMENTS
        );
        // The bound is these counts' sum: the initial duty's read and every
        // duty's write a command, the path's three writes a field each,
        // every measurement a signal power; and in each pass the direct
        // frequency, the set-up's ten and the take-down's three force
        // tests, the RX DC offset, each candidate's settle and the
        // take-down's two settles.
        use crate::executor::wait::poll::OBSERVATION_MICROS;
        let command = crate::analog::i2c::COMMAND_WAITS * OBSERVATION_MICROS;
        let field = crate::analog::i2c::FIELD_WRITE_WAITS * OBSERVATION_MICROS;
        assert_eq!(
            crate::analog::crystal_duty::CRYSTAL_DUTY_BOUND.as_micros(),
            (1 + writes) * command
                + 3 * field
                + measurements * crate::rx::signal_power::SIGNAL_POWER_BOUND.as_micros()
                + 2 * (crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
                    + (10 + 3) * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
                    + crate::rx::dc_offset::RX_DCO_BOUND.as_micros()
                    + 24 * crate::analog::crystal_duty::CANDIDATE_SETTLE_MICROS
                    + 1
                    + 2)
        );
        assert!(
            micros <= crate::analog::crystal_duty::CRYSTAL_DUTY_BOUND.as_micros(),
            "{micros} µs"
        );
    }

    /// A pass's set-up is taken down once on either arm, by the scope on
    /// the body's end and on its failure: the vendor's set-up, then its
    /// take-down.
    #[test]
    fn a_pass_s_set_up_is_taken_down_once_on_either_arm() {
        use crate::analog::crystal_duty::Prepared;
        use oer_chips_esp32s31_hal::{
            radio::phy::pbus, system::owner::SharedPhyAccess, types::PhyClockPair::Enabled,
        };
        for fails in [false, true] {
            let (result, record) = same(
                || {
                    crystal(
                        0x1e,
                        Readiness::After(0),
                        Power::Flat,
                        PbusScript::Idle(HostIdle::AtFirstRead),
                    )
                },
                |counter, hardware, record| {
                    let prepared = Prepared::<RomShortDelay, _, _>::new(
                        counter,
                        hardware,
                        record,
                        WaitSite::CrystalDuty,
                        PARAMETER.pbus_rx_path_value,
                    );
                    crate::scope::within(prepared, |_| body(fails))
                },
                |counter, hardware| {
                    hardware.start_calibration_tone(0x80, 0);
                    pbus::configure_rx_clock(hardware, Enabled);
                    pbus::configure_tx_clock(hardware, Enabled);
                    oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(
                        hardware,
                    ));
                    assert!(vendor_forces(counter, hardware, &SET_UP, None));
                    take_down(counter, hardware, false);
                },
            );
            assert_eq!(result, body(fails), "fails: {fails}");
            assert_eq!(record, PhyRecord::Clean, "fails: {fails}");
        }
    }
}

/// The RX gain's calibration and publication, whole.
mod rx_gain {
    use super::*;
    use crate::calibration::baseband::PhyRxGainMemoryParameters;
    use crate::rx::{
        gain::{PhyRxGainInitOutcome, PhyRxGainInitParameters},
        gain_calibration::{FINE_CODES, PhyRxGainDcParameters, PhyRxGainTables},
    };
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::{AnalogCommand, ReadyAtOnce};
    use oer_chips_esp32s31_hal::system::owner::SharedPhyContext;

    /// The procedure over `tables`, as its bridge lends them.
    pub(super) fn procedure(
        counter: &Ticking<'_>,
        registers: &mut impl SharedPhyContext,
        parameters: PhyRxGainInitParameters,
        mut tables: PhyRxGainTables,
        record: &mut PhyRecord,
    ) -> (Result<PhyRxGainInitOutcome, PhyFault>, PhyRxGainTables) {
        let result = crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
            counter,
            registers,
            &parameters,
            &mut tables,
            record,
            |_, _| {},
        );
        (result, tables)
    }

    /// The hardware every wait of which is over at once, the shared
    /// field's byte `0x5a`, the estimator ready as `ready` says, with these
    /// accumulators.
    pub(super) fn answers(
        ready: EstimatorReady,
        dc: [i32; 3],
    ) -> EstimatorAnswers<ReadyAtOnce<impl Fn(crate::analog::i2c::Address) -> Option<u8> + Copy>>
    {
        EstimatorAnswers {
            ready,
            active: 0,
            dc,
            signal: SignalWords::Constant([0; 4]),
            rest: ReadyAtOnce::new(|_| Some(0x5a)),
        }
    }

    /// Accumulators of a small offset; of an offset far outside every
    /// threshold, whose squares leave no power; and of no offset under a
    /// power above every threshold, which no estimate and no round accepts.
    pub(super) const NEAR: [i32; 3] = [0x10, -0x08, 0x40];
    pub(super) const FAR: [i32; 3] = [0x3fff_0000, -0x3fff_0000, 0x7fff_ffff];
    pub(super) const LOUD: [i32; 3] = [0, 0, 0x7fff_ffff];

    /// The paths the parameters choose: the whole graph, the tables alone,
    /// the publication alone and neither, each with and without the
    /// saturation found.
    pub(super) fn cases() -> impl Iterator<Item = PhyRxGainInitParameters> {
        [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .flat_map(|(dc_calibrated, tables_initialized)| {
                [false, true].map(move |rx_saturation_detected| {
                    let mut p = parameters();
                    p.dc_calibrated = dc_calibrated;
                    p.tables_initialized = tables_initialized;
                    p.dc.rx_saturation_detected = rx_saturation_detected;
                    p
                })
            })
    }

    /// The whole graph's parameters: the DC calibration and the tables.
    fn whole() -> PhyRxGainInitParameters {
        let mut p = parameters();
        p.dc_calibrated = false;
        p.tables_initialized = false;
        p
    }

    /// `answers` with PBUS answering as `pbus` says.
    fn over<A: Answers>(
        answers: EstimatorAnswers<A>,
        pbus: PbusAnswers,
    ) -> EstimatorAnswers<PbusOver<A>> {
        EstimatorAnswers {
            ready: answers.ready,
            active: answers.active,
            dc: answers.dc,
            signal: answers.signal,
            rest: PbusOver {
                pbus,
                rest: answers.rest,
            },
        }
    }

    /// The force tests of the whole graph over `LOUD`, by place: the shared
    /// bank's seven RX-on and its force, the shared field cleared over its
    /// 11 gains (each 8 forces and a search of 12 rounds of 4 forces and a
    /// cleanup of 2), its three RX-off; the Wi-Fi bank's seven RX-on, its
    /// 8 gains (7 forces and a search each), 5 fine codes (a force and 8
    /// rounds of 2 forces and a cleanup of 2 each) and three RX-off; then
    /// both banks' publication, twice seven RX-on each.
    const SHARED_FIELD: core::ops::Range<usize> = 8..8 + 11 * (8 + 50);
    const SHARED_RX_OFF: usize = SHARED_FIELD.end;
    const WIFI_RX_OFF: usize = SHARED_RX_OFF + 3 + 7 + 8 * (7 + 50) + 5 * (1 + 18);
    const PUBLICATION: core::ops::Range<usize> = WIFI_RX_OFF + 3..WIFI_RX_OFF + 3 + 28;

    /// The accesses of the shared field set on, alone: what follows TSENS's
    /// acquisition.
    fn field_on() -> std::vec::Vec<oer_tools_test_journal::Access> {
        let mut log = JournalLog::new(answers(EstimatorReady::After(0), LOUD));
        on(&mut log, |_, _, _| {});
        let acquired = log.accesses().len();
        let mut log = JournalLog::new(answers(EstimatorReady::After(0), LOUD));
        on(&mut log, |counter, registers, record| {
            crate::analog::i2c::write_field(
                counter,
                registers,
                crate::rx::gain::SHARED_CALIBRATION_ON,
                record,
                WaitSite::RxGainField,
            )
            .expect("the host answers at once")
        });
        log.accesses().split_off(acquired)
    }

    /// Each level of the procedure is taken down once on either arm, by
    /// its scope on the body's end and on its failure. The journal shows
    /// each take-down's writes once: the bank's three RX-off after its
    /// set-up, the shared field set on, the codes forced at the search's
    /// end (the found ones once the body has set them, the initial ones on
    /// a body that fails before).
    #[test]
    fn each_level_takes_itself_down_once_on_either_arm() {
        use crate::rx::gain::{CalibrationBank, ForcedCodes, SharedCalibrationOff};
        use crate::rx::gain_calibration::{rx_off, rx_on};
        use crate::scope::within;
        let on_field = AnalogCommand::of(&field_on());
        for fails in [false, true] {
            let mut log = JournalLog::new(answers(EstimatorReady::After(0), NEAR));
            let (result, record) = on(&mut log, |counter, registers, record| {
                let bank =
                    CalibrationBank::<RomShortDelay, _, _>::new(counter, registers, record, 0x42);
                within(bank, |_| body(fails))
            });
            assert_eq!(result, body(fails), "fails: {fails}");
            assert_eq!(record, PhyRecord::Clean, "fails: {fails}");
            // The set-up's seven RX-on, then the take-down's three RX-off
            // (the last of which forces what the last RX-on does).
            let set_up = (0..7).map(|index| PbusCommand::from(rx_on(index, 0x42)));
            let take_down = (0..3).map(|index| PbusCommand::from(rx_off(index)));
            assert_eq!(
                forces(&log.accesses()),
                set_up.chain(take_down).collect::<std::vec::Vec<_>>(),
                "fails: {fails}"
            );

            let mut log = JournalLog::new(answers(EstimatorReady::After(0), NEAR));
            let (result, record) = on(&mut log, |counter, registers, record| {
                within(
                    SharedCalibrationOff::new(counter, registers, record),
                    |_| body(fails),
                )
            });
            assert_eq!(result, body(fails), "fails: {fails}");
            assert_eq!(record, PhyRecord::Clean, "fails: {fails}");
            let analog = AnalogCommand::of(&log.accesses());
            assert!(analog.ends_with(&on_field), "fails: {fails}");
            let sets = analog
                .windows(on_field.len())
                .filter(|window| *window == on_field.as_slice())
                .count();
            assert_eq!(sets, 1, "fails: {fails}");

            let (initial, found) = ([0x101, 0x102], [0x0a1, 0x0a2]);
            let mut log = JournalLog::new(answers(EstimatorReady::After(0), NEAR));
            let (result, record) = on(&mut log, |counter, registers, record| {
                let codes = ForcedCodes::new(counter, registers, record, PbusPath::Second, initial);
                within(codes, |codes| {
                    body(fails)?;
                    codes.leave(found);
                    Ok(())
                })
            });
            assert_eq!(result, body(fails), "fails: {fails}");
            assert_eq!(record, PhyRecord::Clean, "fails: {fails}");
            let ended = if fails { initial } else { found };
            // Outside a debug mode of its own: compared by their fields.
            let fields = |command: &PbusCommand| (command.selector, command.value, command.path);
            assert_eq!(
                forces(&log.accesses())
                    .iter()
                    .map(fields)
                    .collect::<std::vec::Vec<_>>(),
                [
                    at(Selector::DcoA, PbusPath::Second, ended[0]),
                    at(Selector::DcoB, PbusPath::Second, ended[1]),
                ]
                .iter()
                .map(fields)
                .collect::<std::vec::Vec<_>>(),
                "fails: {fails}"
            );
        }
    }

    /// The procedure holds the RX DCO control cleared once at its root and
    /// once a search: a clear and a write-back each, so two writes of the
    /// field for the root and two for each of the 19 gains' searches and
    /// the 5 fine codes' of the whole graph.
    #[test]
    fn the_rx_dco_control_is_written_by_the_root_and_by_each_search() {
        use crate::rx::gain_calibration::{SHARED_CALIBRATION_GAIN, WIFI_CALIBRATION_GAIN};
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::rx_dco_controls;
        let (result, _, _, accesses) = run(
            answers(EstimatorReady::After(0), NEAR),
            parameters(),
            tables(),
        );
        result.expect("the procedure ends");
        let searches = SHARED_CALIBRATION_GAIN.len() + WIFI_CALIBRATION_GAIN.len() + FINE_CODES;
        assert_eq!(searches, 11 + 8 + 5);
        assert_eq!(rx_dco_controls(&accesses), [0; 2].repeat(1 + searches));
    }

    /// The shared field's set-up that fails after its write is still
    /// taken down: the field-off's write is published and its completion
    /// runs out, the set-on is published after it, and the record keeps
    /// both faults, the set-up's the answer. Each field write is two
    /// commands, its read and its write; the host is busy after each write
    /// alone (the set-on's too, so that its fault is recorded beside the
    /// set-up's), for more reads than a completion's wait takes and fewer
    /// than that wait and the next command's first one take together.
    #[test]
    fn a_shared_field_off_whose_completion_runs_out_is_still_set_on() {
        use crate::rx::gain::SharedCalibrationOff;
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::HostAnswers;
        const BUSY: oer_portable_time::Duration = oer_portable_time::Duration::from_micros(
            crate::executor::wait::poll::OBSERVATION_MICROS * 3 / 2,
        );
        // The commands TSENS's acquisition publishes come first.
        let mut log = JournalLog::new(answers(EstimatorReady::After(0), NEAR));
        on(&mut log, |_, _, _| {});
        let acquired = AnalogCommand::of(&log.accesses()).len();
        assert_eq!(acquired, 0, "the writes below are counted from 0");
        let mut log = JournalLog::new(EstimatorAnswers {
            ready: EstimatorReady::After(0),
            active: 0,
            dc: NEAR,
            signal: SignalWords::Constant([0; 4]),
            rest: HostAnswers::busy_after(&[1, 3], BUSY, |_| Some(0x5a)),
        });
        let (result, record) = on(&mut log, |counter, registers, record| {
            crate::scope::within(
                SharedCalibrationOff::new(counter, registers, record),
                |_| Ok(()),
            )
        });
        assert_eq!(result, Err(PhyFault::AnalogBus));
        assert_eq!(record.count(), 2, "{record:?}");
        let commands = AnalogCommand::of(&log.accesses());
        assert_eq!(commands.len(), 4, "{commands:?}");
        let on_field = AnalogCommand::of(&field_on());
        assert!(commands.ends_with(&on_field), "{commands:?}");
    }

    /// The parameters of the cases: the DC search and the publication,
    /// the shared bank's receive path value and the gain memory's.
    pub(super) fn parameters() -> PhyRxGainInitParameters {
        PhyRxGainInitParameters {
            dc_calibrated: false,
            tables_initialized: false,
            dc: PhyRxGainDcParameters {
                crystal_selector: 0,
                pbus_rx_path_value: 0xbf,
                rx_saturation_detected: false,
            },
            memory: PhyRxGainMemoryParameters {
                parameter_002: 0xbf,
                wifi_auxiliary: 3,
            },
        }
    }

    /// The tables a state holds before the procedure runs.
    pub(super) const fn tables() -> PhyRxGainTables {
        PhyRxGainTables {
            wifi_index_dc: [[0x111; 2]; 8],
            wifi_fine_dc: [[0x122; 2]; FINE_CODES],
            shared_index_dc: [[0x133; 2]; 11],
        }
    }

    /// The procedure's result, the tables it left, its record and its
    /// accesses over `answers`.
    fn run<A: Answers>(
        answers: A,
        p: PhyRxGainInitParameters,
        tables: PhyRxGainTables,
    ) -> (
        Result<PhyRxGainInitOutcome, PhyFault>,
        PhyRxGainTables,
        PhyRecord,
        std::vec::Vec<oer_tools_test_journal::Access>,
    ) {
        let mut log = JournalLog::new(answers);
        let ((result, tables), record) = on(&mut log, |counter, registers, record| {
            procedure(counter, registers, p, tables, record)
        });
        (result, tables, record, log.accesses())
    }

    /// The accumulators of an offset the baseband reads as an I of `i` (its
    /// estimate's shift 4 under the search's control `0x800`), with no Q and
    /// a power every minimum admits at once.
    const fn baseband_i(i: i32) -> [i32; 3] {
        [i * 16 * 0x801, 0, 0x40]
    }

    /// The accumulators the radio stage reads as an I of `i` (its shift 6).
    const fn radio_i(i: i32) -> [i32; 3] {
        [i * 64 * 0x801, 0, 0x40]
    }

    /// The whole graph over `answers`: its quality and the tables it left.
    fn quality<A: Answers>(
        answers: A,
    ) -> (
        crate::rx::gain_calibration::PhyRxGainDcQuality,
        PhyRxGainTables,
    ) {
        let (result, left, record, _) = run(answers, whole(), tables());
        assert_eq!(record, PhyRecord::Clean);
        let quality = result.expect("the procedure ends").dc;
        (quality.expect("the DC searches ran"), left)
    }

    /// Each bank's baseband search has its own threshold: an offset of 10
    /// between the level's two estimates lies within the shared bank's 25,
    /// whose searches converge, and outside the Wi-Fi bank's 3, whose
    /// searches do not. The first fine code forces level 0 and converges;
    /// the others' radio estimate of 2 lies outside the radio stage's 1.
    #[test]
    fn each_bank_s_search_has_its_own_threshold() {
        let (quality, _) = quality(DcByLevel {
            raised: baseband_i(10),
            rest: answers(EstimatorReady::After(0), [0, 0, 0x40]),
        });
        assert_eq!(quality.shared_baseband(), [true; 11]);
        assert_eq!(quality.wifi_baseband(), [false; 8]);
        assert_eq!(quality.wifi_fine(), [true, false, false, false, false]);
    }

    /// The radio stage's threshold is twice the population of the BB
    /// group's second result's low six bits, plus one: a population of 2
    /// makes 5, outside which a radio estimate of 8 lies.
    #[test]
    fn the_radio_threshold_counts_the_pbus_result_s_population() {
        for (second, converged) in [(0b11, false), (0b111_1111, true)] {
            let (quality, _) = quality(BbResults {
                first: 0,
                second,
                rest: DcByLevel {
                    raised: radio_i(8),
                    rest: answers(EstimatorReady::After(0), [0, 0, 0x40]),
                },
            });
            assert_eq!(
                quality.wifi_fine(),
                [true, converged, converged, converged, converged],
                "{second:#b}"
            );
        }
    }

    /// The shared bank forces the BB group's first result with its bit 1
    /// set, after its seven RX-on.
    #[test]
    fn the_shared_bank_forces_its_first_result_with_bit_1_set() {
        for first in [0x105, 0x107] {
            let (result, _, _, accesses) = run(
                BbResults {
                    first,
                    second: 0,
                    rest: answers(EstimatorReady::After(0), LOUD),
                },
                whole(),
                tables(),
            );
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(
                forces(&accesses)[7],
                PbusCommand::from(ForceTest::new(crate::analog::pbus::BB_FIRST, 0x107))
            );
        }
    }

    /// A radio minimum that admits no estimate (the estimator was active
    /// in its poll) answers the search's last measurement, its power the
    /// vendor's 0x38: the first fine code's search moves its I by that
    /// measurement at every round after its first, whose estimate of 4
    /// alone was admitted.
    #[test]
    fn a_radio_minimum_without_an_estimate_answers_the_last_measurement() {
        // Before the first fine code: the shared bank's 11 searches and
        // the Wi-Fi bank's first, each converged at its first round of two
        // estimates.
        let first_radio = 2 * (11 + 1);
        // Each estimate's poll reads once before it is ready: the reading
        // that sees the indication.
        let (quality, left) = quality(ActiveFrom {
            from: first_radio + 1,
            rest: answers(EstimatorReady::After(1), radio_i(4)),
        });
        assert_eq!(quality.shared_baseband(), [true; 11]);
        assert!(quality.wifi_baseband()[0]);
        // Its eight rounds move the I by 4 at each but the last.
        assert_eq!(left.wifi_fine_dc[0], [0x100 - 7 * 4, 0x100]);
    }

    /// The publication writes each bank's generated entries, from the
    /// first to its table's last, the Wi-Fi bank's then the shared bank's
    /// from 0x50 on.
    #[test]
    fn the_publication_writes_every_entry_of_each_bank() {
        use crate::calibration::baseband::PhyRxGainBank;
        use crate::calibration::baseband::generate_phy_rx_gain_table;
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::PbusTableEntry;
        let (result, _, _, accesses) =
            run(answers(EstimatorReady::After(0), NEAR), whole(), tables());
        assert!(result.is_ok(), "{result:?}");
        let written: std::vec::Vec<u8> = PbusTableEntry::of(&accesses)
            .into_iter()
            .filter(|entry| entry.command == (true, false))
            .map(|entry| entry.index)
            .collect();
        let wifi = generate_phy_rx_gain_table(PhyRxGainBank::Wifi).last_index;
        let shared = generate_phy_rx_gain_table(PhyRxGainBank::Shared).last_index;
        let expected: std::vec::Vec<u8> = (0..=wifi).chain(0x50..=0x50 + shared).collect();
        assert_eq!(written, expected);
    }

    /// The observer is told each phase's edges: its start, and its
    /// completion when the next one starts or the procedure ends; a fault
    /// fails the phase it is in.
    #[test]
    fn the_observer_is_told_each_phase_s_edges() {
        use crate::tracking::observation::{Event, Operation};
        use Operation::{
            RxGainControlPhase as Control, RxGainDcPhase as Dc, RxGainPublishPhase as Publish,
        };
        fn observed<A: Answers>(
            answers: A,
            p: PhyRxGainInitParameters,
        ) -> (Result<(), PhyFault>, std::vec::Vec<(Operation, Event)>) {
            let mut log = JournalLog::new(answers);
            let mut events = std::vec::Vec::new();
            let (result, _) = on(&mut log, |counter, registers, record| {
                let mut tables = tables();
                crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
                    counter,
                    registers,
                    &p,
                    &mut tables,
                    record,
                    // The phases' edges; under `radio-health` the
                    // searches' estimates come between them.
                    |operation, event| {
                        if matches!(event, Event::Started | Event::Completed | Event::Failed) {
                            events.push((operation, event));
                        }
                    },
                )
                .map(|_| ())
            });
            (result, events)
        }
        let edges = |phases: &[Operation]| {
            let mut events = std::vec::Vec::new();
            for (index, phase) in phases.iter().enumerate() {
                if let Some(before) = index.checked_sub(1).map(|before| phases[before]) {
                    events.push((before, Event::Completed));
                }
                events.push((*phase, Event::Started));
            }
            events
        };
        let mut published = whole();
        published.dc_calibrated = true;
        let mut initialized = whole();
        initialized.tables_initialized = true;
        for (p, phases) in [
            (whole(), &[Control, Dc, Control, Publish, Control][..]),
            (published, &[Publish, Control][..]),
            (initialized, &[Control][..]),
        ] {
            let (result, events) = observed(answers(EstimatorReady::After(0), NEAR), p);
            assert_eq!(result, Ok(()));
            let mut expected = edges(phases);
            expected.push((Control, Event::Completed));
            assert_eq!(events, expected);
        }
        let (result, events) = observed(
            over(
                answers(EstimatorReady::After(0), NEAR),
                PbusAnswers::StuckFrom(0),
            ),
            whole(),
        );
        assert_eq!(result, Err(PhyFault::Pbus));
        let mut expected = edges(&[Control, Dc]);
        expected.push((Dc, Event::Failed));
        assert_eq!(events, expected);
    }

    /// With `radio-health`, the observer is told each DC/IQ estimate of the
    /// searches in its search's context, and each search's correction. The
    /// first estimate is the shared bank's first gain's, at its low level;
    /// the last radio stage's, the last fine code's.
    #[cfg(feature = "radio-health")]
    #[test]
    fn the_observer_is_told_each_estimate_and_each_correction() {
        use crate::calibration::estimator::{PhyDcIqAccumulatorSnapshot, calculate_dc_iq_estimate};
        use crate::tracking::observation::{Event, health};
        let mut log = JournalLog::new(answers(EstimatorReady::After(0), NEAR));
        let (mut estimates, mut corrections) = (std::vec::Vec::new(), std::vec::Vec::new());
        let (result, _) = on(&mut log, |counter, registers, record| {
            let mut tables = tables();
            crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
                counter,
                registers,
                &whole(),
                &mut tables,
                record,
                |_, event| match event {
                    Event::DcIq(estimate) => estimates.push(estimate),
                    Event::RxDcCorrection(correction) => corrections.push(correction),
                    _ => {}
                },
            )
            .map(|_| ())
        });
        assert_eq!(result, Ok(()));
        assert_eq!(
            estimates.len(),
            EstimatorReads::of(&log.accesses()).accumulators
        );
        // A correction a search: the shared bank's 11, the Wi-Fi bank's 8
        // and its 5 fine codes.
        assert_eq!(corrections.len(), 11 + 8 + 5);
        let [i, q, power] = NEAR;
        let measured = |mode: u8| {
            let estimate = calculate_dc_iq_estimate(
                PhyDcIqEstimateRequest {
                    iteration: 0,
                    chain: 1,
                    control: 0x800,
                    mode,
                },
                PhyDcIqAccumulatorSnapshot { i, q, power },
            );
            [estimate.i, estimate.q, estimate.power]
        };
        let frequency_code = estimates[0].request.context.frequency_code;
        assert!(frequency_code.is_some());
        let first = health::DcIq {
            request: health::Request {
                context: health::Context {
                    gain: 0,
                    measurement: 0,
                    shared_radio: true,
                    radio_stage: false,
                    fine_code: None,
                    high_level: false,
                    frequency_code,
                },
                iteration: 0,
                chain: 1,
                control: 0x800,
                mode: 1,
            },
            estimate: measured(1),
            readiness_activity_edges: 0,
        };
        assert_eq!(estimates[0], first);
        let last = estimates
            .iter()
            .rev()
            .find(|estimate| estimate.request.context.radio_stage)
            .expect("the last fine code's estimate");
        assert_eq!(
            last.request.context,
            health::Context {
                gain: 0,
                measurement: 0,
                shared_radio: false,
                radio_stage: true,
                fine_code: Some(4),
                high_level: false,
                frequency_code,
            }
        );
        assert_eq!((last.request.mode, last.estimate), (0, measured(0)));
        // The first search ends at its first round's high level.
        assert_eq!(
            corrections[0].context,
            health::Context {
                measurement: 1,
                high_level: true,
                ..first.request.context
            }
        );
    }

    /// Each estimate is told with its search's measurement: two a round
    /// in a baseband search, the low level's then the high one's; one a
    /// round in a radio search, counted as the low one's. Each correction
    /// is told with its search's last. Over a receiver whose searches move
    /// the codes, so that searches run more than one round.
    #[cfg(feature = "radio-health")]
    #[test]
    fn each_estimate_is_told_with_its_search_s_measurement() {
        use crate::tracking::observation::{Event, health};
        let mut log = JournalLog::new(plant());
        let mut told = std::vec::Vec::new();
        let (result, _) = on(&mut log, |counter, registers, record| {
            let mut tables = tables();
            crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
                counter,
                registers,
                &whole(),
                &mut tables,
                record,
                |_, event| match event {
                    Event::DcIq(estimate) => told.push((false, estimate.request.context)),
                    Event::RxDcCorrection(correction) => told.push((true, correction.context)),
                    _ => {}
                },
            )
            .map(|_| ())
        });
        assert_eq!(result, Ok(()));
        let searches: std::vec::Vec<&[(bool, health::Context)]> = told
            .split_inclusive(|(correction, _)| *correction)
            .collect();
        assert_eq!(searches.len(), 11 + 8 + 5);
        let mut longest = 0;
        for search in searches {
            let (correction, estimates) = search.split_last().expect("a correction ends it");
            let radio = correction.1.radio_stage;
            let mut expected = 0_u8;
            let mut last = None;
            for (_, context) in estimates {
                if last.is_some_and(|last| last != context.measurement) {
                    expected += if radio { 2 } else { 1 };
                }
                assert_eq!(context.measurement, expected, "{context:?}");
                assert_eq!(context.high_level, !radio && expected % 2 == 1);
                last = Some(context.measurement);
            }
            assert_eq!(Some(correction.1.measurement), last);
            longest = longest.max(expected);
        }
        assert!(longest >= 2, "a search ran more than one round");
    }

    /// The paths the parameters choose end as they name: the DC search
    /// only where neither the DC nor the tables are, a quality from it and
    /// the tables it filled; the tables generated where they are not
    /// initialized. Each over every answer of the estimator.
    #[test]
    fn each_path_the_parameters_choose_ends_as_it_names() {
        for p in cases() {
            let calibrates = !p.dc_calibrated && !p.tables_initialized;
            for dc in [NEAR, FAR, LOUD] {
                for ready in [EstimatorReady::After(0), EstimatorReady::After(2)] {
                    let (result, left, record, accesses) = run(answers(ready, dc), p, tables());
                    let outcome = result.expect("the procedure ends");
                    assert_eq!(record, PhyRecord::Clean);
                    assert_eq!(outcome.dc.is_some(), calibrates, "{p:?}");
                    assert_eq!(outcome.generated_tables, !p.tables_initialized);
                    assert_eq!(left == tables(), !calibrates, "{p:?}");
                    let estimates = EstimatorReads::of(&accesses).accumulators;
                    assert_eq!(estimates > 0, calibrates, "{p:?}");
                    let published = forces(&accesses).len();
                    match (calibrates, p.tables_initialized) {
                        (_, true) => assert_eq!(published, 0, "{p:?}"),
                        (false, false) => assert_eq!(published, 4 * 7, "{p:?}"),
                        (true, false) => assert!(published > 4 * 7, "{p:?}"),
                    }
                }
            }
        }
    }

    /// The whole graph's force tests, by place, over `LOUD`, where no
    /// search ends early: each bank's set-up (seven RX-on) and take-down
    /// (three RX-off), the shared force, each gain's set-up (its codes
    /// unset, the Wi-Fi bank's later gains at the first fine code's pair,
    /// its gain at three paths, the shared mixer), each search's rounds
    /// (the codes at both selectors, then each level at the second
    /// baseband path), each fine code, and the publication's twice seven
    /// RX-on for each bank.
    #[test]
    fn the_whole_graph_forces_its_tests_in_the_vendor_s_order() {
        use crate::rx::gain_calibration::{
            SHARED_CALIBRATION_GAIN, WIFI_CALIBRATION_GAIN, rx_off, rx_on, set_rx_gain_transaction,
            shared_mixer_dgain_transaction,
        };
        let p = whole();
        let (result, left, _, accesses) = run(answers(EstimatorReady::After(0), LOUD), p, tables());
        result.expect("the procedure ends");
        let published = forces(&accesses);
        assert_eq!(published.len(), PUBLICATION.end);
        let path = p.dc.pbus_rx_path_value;
        let command = PbusCommand::from;
        let rx_on = |memory| (0..7).map(move |index| command(rx_on(index, memory)));
        let rx_off: std::vec::Vec<_> = (0..3).map(|index| command(rx_off(index))).collect();
        let gain = |at: usize, encoded: u16, baseband: [u16; 2]| {
            let mut expected = std::vec![
                super::at(Selector::DcoA, PbusPath::First, 0x100),
                super::at(Selector::DcoB, PbusPath::First, 0x100),
                super::at(Selector::DcoA, PbusPath::Second, baseband[0]),
                super::at(Selector::DcoB, PbusPath::Second, baseband[1]),
            ];
            expected.extend((0..3).map(|index| {
                command(set_rx_gain_transaction(
                    u32::from(encoded) << 12,
                    path,
                    index,
                ))
            }));
            assert_eq!(published[at..at + 7], expected, "the gain at {at}");
        };
        let search = |at: usize, rounds: usize, levels: &[u16]| {
            let per_round = 2 + levels.len();
            for round in 0..rounds {
                let start = at + round * per_round;
                let codes = &published[start..start + 2];
                assert_eq!(
                    codes
                        .iter()
                        .map(|code| code.selector)
                        .collect::<std::vec::Vec<_>>(),
                    [selector(Selector::DcoA), selector(Selector::DcoB)],
                    "the round at {start}"
                );
                let forced: std::vec::Vec<_> = levels
                    .iter()
                    .map(|&level| super::at(Selector::Bb, PbusPath::Second, level))
                    .collect();
                assert_eq!(published[start + 2..start + per_round], forced[..]);
            }
            let cleanup = &published[at + rounds * per_round..at + rounds * per_round + 2];
            assert_eq!(
                cleanup
                    .iter()
                    .map(|code| code.selector)
                    .collect::<std::vec::Vec<_>>(),
                [selector(Selector::DcoA), selector(Selector::DcoB)]
            );
        };
        // The shared bank.
        assert!(published[..7].iter().copied().eq(rx_on(path)));
        assert_eq!(published[7], super::at(Selector::Bb, PbusPath::First, 2));
        for (index, encoded) in SHARED_CALIBRATION_GAIN.iter().enumerate() {
            let at = SHARED_FIELD.start + index * 58;
            gain(at, *encoded, [0x100; 2]);
            let mixer = shared_mixer_dgain_transaction(index as u8, path);
            assert_eq!(published[at + 7], command(mixer));
            search(at + 8, 12, &[0, 0x20]);
        }
        assert_eq!(published[SHARED_RX_OFF..SHARED_RX_OFF + 3], rx_off[..]);
        // The Wi-Fi bank: its first gain, the fine codes, the other gains.
        let wifi = SHARED_RX_OFF + 3;
        assert!(published[wifi..wifi + 7].iter().copied().eq(rx_on(path)));
        let first = wifi + 7;
        gain(first, WIFI_CALIBRATION_GAIN[0], [0x100; 2]);
        search(first + 7, 12, &[0, 0x20]);
        let fine = first + 57;
        for (index, code) in [0x00, 0x20, 0x30, 0x38, 0x3c].into_iter().enumerate() {
            let at = fine + index * 19;
            assert_eq!(
                published[at],
                super::at(Selector::Bb, PbusPath::Second, code)
            );
            search(at + 1, 8, &[]);
        }
        let later = fine + 5 * 19;
        for (index, encoded) in WIFI_CALIBRATION_GAIN.iter().enumerate().skip(1) {
            let at = later + (index - 1) * 57;
            gain(at, *encoded, left.wifi_fine_dc[0]);
            search(at + 7, 12, &[0, 0x20]);
        }
        assert_eq!(published[WIFI_RX_OFF..WIFI_RX_OFF + 3], rx_off[..]);
        // The publication: each bank's RX-on before and after its entries.
        let memory = p.memory.parameter_002;
        for bank in 0..2 {
            for half in 0..2 {
                let at = PUBLICATION.start + bank * 14 + half * 7;
                assert!(published[at..at + 7].iter().copied().eq(rx_on(memory)));
            }
        }
    }

    /// A gain after a bank's first starts its search from the first gain's
    /// codes, the first gain from the codes unset: each search's first
    /// round forces them, right after its gain's set-up. Over a receiver
    /// whose searches end where they began, and over one whose searches
    /// move the codes.
    #[test]
    fn a_later_gain_s_search_starts_from_the_first_gain_s_codes() {
        later_gains_start_from_the_first_s_codes(answers(EstimatorReady::After(0), NEAR));
        later_gains_start_from_the_first_s_codes(plant());
    }

    fn later_gains_start_from_the_first_s_codes<A: Answers>(answers: A) {
        use crate::rx::gain_calibration::{
            SHARED_CALIBRATION_GAIN, WIFI_CALIBRATION_GAIN, set_rx_gain_transaction,
        };
        let p = whole();
        let (result, left, _, accesses) = run(answers, p, tables());
        result.expect("the procedure ends");
        let published = forces(&accesses);
        let path = p.dc.pbus_rx_path_value;
        // The codes of the first round after the gain's set-up, which ends
        // with its third path's force (and, in the shared bank, the mixer).
        // The shared bank's gains come first and the Wi-Fi bank's last: a
        // gain both banks set is found from either end.
        let first_round = |encoded: u16, shared: bool| {
            let set: std::vec::Vec<PbusCommand> = (0..3)
                .map(|index| {
                    PbusCommand::from(set_rx_gain_transaction(
                        u32::from(encoded) << 12,
                        path,
                        index,
                    ))
                })
                .collect();
            let mut found = published
                .windows(3)
                .enumerate()
                .filter(|(_, window)| *window == set.as_slice())
                .map(|(at, _)| at);
            let found = if shared {
                found.next()
            } else {
                found.next_back()
            };
            let at = found.expect("the gain is set up") + 3 + usize::from(shared);
            let codes = &published[at..at + 2];
            assert_eq!(
                [codes[0].selector, codes[1].selector],
                [selector(Selector::DcoA), selector(Selector::DcoB)],
                "{encoded:#x} at {at}: {:?}",
                &published[at.saturating_sub(3)..at + 3]
            );
            [codes[0].value, codes[1].value]
        };
        let nine = |[i, q]: [u16; 2]| [i & 0x1ff, q & 0x1ff];
        for (index, encoded) in SHARED_CALIBRATION_GAIN.iter().enumerate() {
            let expected = if index == 0 {
                [0x100; 2]
            } else {
                left.shared_index_dc[0]
            };
            assert_eq!(
                first_round(*encoded, true),
                nine(expected),
                "shared {index}"
            );
        }
        for (index, encoded) in WIFI_CALIBRATION_GAIN.iter().enumerate() {
            let expected = if index == 0 {
                [0x100; 2]
            } else {
                left.wifi_index_dc[0]
            };
            assert_eq!(
                first_round(*encoded, false),
                nine(expected),
                "Wi-Fi {index}"
            );
        }
    }

    /// The codes at which a receiver's offset is cancelled: at the DCO's
    /// first path, which the baseband searches move, and at its second,
    /// which the fine searches move. Both of the first path's lie above the
    /// codes unset, where the shared bank's coarser correction reaches its
    /// threshold.
    const CANCEL_FIRST: [u16; 2] = [0x109, 0x10c];
    const CANCEL_SECOND: [u16; 2] = [0x0e8, 0x112];

    /// A receiver whose offset is the distance of the codes forced from
    /// [`CANCEL_FIRST`] and [`CANCEL_SECOND`]: one code is one unit of a
    /// radio estimate at the searches' control (four of a baseband one),
    /// and no power.
    fn plant() -> oer_chips_esp32s31_hal::radio::phy::registers::journal::DcByCodes<
        EstimatorAnswers<ReadyAtOnce<impl Fn(crate::analog::i2c::Address) -> Option<u8> + Copy>>,
    > {
        oer_chips_esp32s31_hal::radio::phy::registers::journal::DcByCodes {
            first: CANCEL_FIRST,
            second: CANCEL_SECOND,
            // The estimate's shift of a radio measurement and the searches'
            // control plus one.
            scale: (0x800 + 1) << 6,
            rest: answers(EstimatorReady::After(0), [0, 0, 0]),
        }
    }

    /// Over a receiver whose offset the codes cancel, every search moves
    /// its codes and converges, and the tables hold what each found: the
    /// Wi-Fi bank's gains the codes that cancel the first path's offset;
    /// the shared bank's within its threshold of them, whose correction is
    /// coarser, and every one of its gains the first's; the fine codes
    /// those that cancel the second path's.
    #[test]
    fn the_tables_hold_the_codes_each_search_found() {
        let (result, left, record, _) = run(plant(), whole(), tables());
        let outcome = result.expect("the procedure ends");
        assert!(outcome.dc.expect("the calibration ran").all_converged());
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(left.wifi_index_dc, [CANCEL_FIRST; 8]);
        assert_eq!(left.wifi_fine_dc, [CANCEL_SECOND; FINE_CODES]);
        let shared = left.shared_index_dc[0];
        assert_eq!(left.shared_index_dc, [shared; 11]);
        assert_ne!(shared, [0x100; 2], "the shared bank's search moved");
        for (found, cancel) in shared.into_iter().zip(CANCEL_FIRST) {
            // The shared bank's baseband threshold, 25, over four units a
            // code.
            let distance = i32::from(found) - i32::from(cancel);
            assert!(4 * distance.abs() <= 25, "{found:#x} against {cancel:#x}");
        }
    }

    /// Each fine search after the first starts from the codes the last one
    /// found, the first from the codes unset: its first round forces them
    /// at the second path right after its fine code. Over a receiver whose
    /// searches move the codes.
    #[test]
    fn each_fine_search_starts_from_the_last_one_s_codes() {
        use crate::analog::pbus::BB_SECOND;
        let (result, left, _, accesses) = run(plant(), whole(), tables());
        result.expect("the procedure ends");
        let published = forces(&accesses);
        let level = PbusCommand::from(ForceTest::new(BB_SECOND, 0));
        let a_second = at(Selector::DcoA, PbusPath::Second, 0);
        // A fine search begins with its code at the BB group's second path,
        // then its first round's codes at the DCO's second path; a baseband
        // round forces its level there and then estimates.
        let first_rounds: std::vec::Vec<[u16; 2]> = published
            .windows(3)
            .filter(|window| {
                (window[0].selector, window[0].path) == (level.selector, level.path)
                    && (window[1].selector, window[1].path) == (a_second.selector, a_second.path)
            })
            .map(|window| [window[1].value, window[2].value])
            .collect();
        let mut expected = std::vec![[0x100; 2]];
        expected.extend(left.wifi_fine_dc[..FINE_CODES - 1].iter().copied());
        assert_eq!(first_rounds, expected);
    }

    /// After the tables, the limits and the IQ correction: the Wi-Fi bank's
    /// largest gain index and the initial index its last index, below the
    /// initial index's largest; both IQ corrections' modes set.
    #[test]
    fn the_limits_and_the_iq_correction_follow_the_tables() {
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
            IqCorrectionModes, RxGainLimits,
        };
        for p in cases() {
            let (result, _, _, accesses) =
                run(answers(EstimatorReady::After(0), NEAR), p, tables());
            let outcome = result.expect("the procedure ends");
            assert_eq!(
                RxGainLimits::of(&accesses),
                RxGainLimits {
                    max_index: Some(outcome.wifi_last_index),
                    initial_index: Some(outcome.wifi_last_index),
                },
                "{p:?}"
            );
            assert_eq!(
                IqCorrectionModes::of(&accesses),
                IqCorrectionModes {
                    rx: Some(true),
                    tx: Some(true),
                },
                "{p:?}"
            );
        }
    }

    /// Each bank's level writes the DC calibration's registers enabled at
    /// its set-up and disabled at its take-down; it turns both clocks on,
    /// RX first, and its take-down off, RX first; so does each bank's
    /// publication.
    #[test]
    fn each_bank_sets_its_registers_and_its_clocks_up_and_down() {
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
            ClockPairs, rx_gain_dc_calibrations,
        };
        use oer_chips_esp32s31_hal::types::{PhyClockPair, PhyRxGainDcCalibration};
        let (result, _, _, accesses) =
            run(answers(EstimatorReady::After(0), NEAR), whole(), tables());
        result.expect("the procedure ends");
        let (on, off) = (
            Some(PhyRxGainDcCalibration::Enabled),
            Some(PhyRxGainDcCalibration::Disabled),
        );
        assert_eq!(rx_gain_dc_calibrations(&accesses), [on, off, on, off]);
        let pairs = |rx, tx| ClockPairs {
            rx: Some(rx),
            tx: Some(tx),
        };
        let (enabled, disabled) = (PhyClockPair::Enabled, PhyClockPair::Disabled);
        // Two banks' levels, then two banks' publications.
        let level = [
            pairs(enabled, disabled),
            pairs(enabled, enabled),
            pairs(disabled, enabled),
            pairs(disabled, disabled),
        ];
        assert_eq!(ClockPairs::of(&accesses), level.repeat(4));
    }

    /// A calibration starts from cleared tables: the tables it is lent do
    /// not change what it does or what it leaves.
    #[test]
    fn a_calibration_does_not_read_the_tables_it_is_lent() {
        let stale = PhyRxGainTables {
            wifi_fine_dc: [[19; 2]; FINE_CODES],
            ..tables()
        };
        for dc in [NEAR, LOUD] {
            let (result, left, record, accesses) =
                run(answers(EstimatorReady::After(0), dc), whole(), tables());
            let (stale_result, stale_left, stale_record, stale_accesses) =
                run(answers(EstimatorReady::After(0), dc), whole(), stale);
            assert_eq!(result, stale_result);
            assert_eq!(left, stale_left);
            assert_eq!(record, stale_record);
            assert_eq!(
                oer_tools_test_journal::first_difference(
                    &entries(&accesses),
                    &entries(&stale_accesses)
                ),
                None
            );
        }
    }

    /// A publication alone writes the tables it is lent: other tables,
    /// other writes.
    #[test]
    fn a_publication_writes_the_tables_it_is_lent() {
        let mut p = whole();
        p.dc_calibrated = true;
        let (result, left, _, accesses) = run(answers(EstimatorReady::After(0), NEAR), p, tables());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(left, tables());
        let (_, _, _, cleared) = run(
            answers(EstimatorReady::After(0), NEAR),
            p,
            PhyRxGainTables::CLEARED,
        );
        assert!(
            oer_tools_test_journal::first_difference(&entries(&accesses), &entries(&cleared))
                .is_some()
        );
    }

    /// Initialized tables: no force test, no estimate, no analog command;
    /// the limits and the IQ correction alone.
    #[test]
    fn initialized_tables_write_only_the_limits_and_the_correction() {
        let mut p = whole();
        p.tables_initialized = true;
        let (result, left, record, accesses) =
            run(answers(EstimatorReady::After(0), NEAR), p, tables());
        let outcome = result.expect("the procedure ends");
        assert!(!outcome.generated_tables);
        assert!(outcome.dc.is_none());
        assert_eq!(left, tables());
        assert_eq!(record, PhyRecord::Clean);
        assert!(forces(&accesses).is_empty());
        assert_eq!(EstimatorReads::of(&accesses).ready, 0);
        assert!(AnalogCommand::of(&accesses).is_empty());
    }

    /// A force test that runs out ends the procedure with its fault, the
    /// accesses before it those of the run without it; every force test
    /// after it runs out too, and each level open there is taken down: a
    /// search's two codes, a bank's three RX-off, the work mode; the
    /// shared field set again where it was cleared.
    #[test]
    fn a_force_test_that_runs_out_takes_down_each_level_open() {
        let (_, _, _, whole_run) = run(answers(EstimatorReady::After(0), LOUD), whole(), tables());
        let on_field = AnalogCommand::of(&field_on());
        // (where, the take-down's force tests, whether the analog commands
        // end with the shared field's set: under the field the take-down
        // sets it again, after it the shared bank's end did)
        let places = [
            (0, 3, false),
            (6, 3, false),
            (7, 3, false),
            (SHARED_FIELD.start, 3, true),
            (SHARED_FIELD.start + 5, 3, true),
            (SHARED_FIELD.start + 8, 2 + 3, true),
            (SHARED_FIELD.start + 40, 2 + 3, true),
            (SHARED_RX_OFF + 3, 3, true),
            (SHARED_RX_OFF + 10, 3, true),
            (700, 2 + 3, true),
            (1100, 2 + 3, true),
            (PUBLICATION.start, 0, true),
            (PUBLICATION.start + 9, 0, true),
            (PUBLICATION.end - 1, 0, true),
        ];
        for (stuck, take_down, field) in places {
            let (result, _, record, accesses) = run(
                over(
                    answers(EstimatorReady::After(0), LOUD),
                    PbusAnswers::StuckFrom(stuck),
                ),
                whole(),
                tables(),
            );
            assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
            assert_eq!(usize::from(record.count()), 1 + take_down, "{stuck}");
            assert!(matches!(
                record.last(),
                Some(ExhaustedWait {
                    site: WaitSite::RxGain,
                    transaction: Transaction::Pbus(_),
                })
            ));
            // The run is the whole run's up to the status's read after the
            // force test that ran out.
            let at =
                oer_tools_test_journal::first_difference(&entries(&whole_run), &entries(&accesses))
                    .map(|difference| difference.index)
                    .expect("the runs part");
            assert_eq!(forces(&accesses[..at]).len(), stuck + 1, "{stuck}");
            let end = PbusEnd::of(&accesses);
            // The work mode's rewrite of the command word with the last
            // force test's transaction bit is one write more that sets it.
            assert_eq!(end.commands, stuck + 1 + take_down + 1, "{stuck}");
            assert_eq!(end.work_mode_after_last_command, Some(true), "{stuck}");
            let analog = AnalogCommand::of(&accesses);
            assert_eq!(analog.ends_with(&on_field), field, "{stuck}: {analog:?}");
        }
    }

    /// An estimate that never gets ready under the shared field is the
    /// procedure's fault at its site; the search's codes, the field and
    /// the bank are taken down.
    #[test]
    fn an_estimate_that_never_gets_ready_takes_down_each_level_open() {
        let on_field = AnalogCommand::of(&field_on());
        for ready in [
            EstimatorReady::Never,
            EstimatorReady::For(1),
            EstimatorReady::For(40),
        ] {
            let (result, _, record, accesses) = run(answers(ready, LOUD), whole(), tables());
            assert_eq!(result, Err(PhyFault::EstimatorReady));
            assert_eq!(record.count(), 1);
            assert_eq!(
                record.last(),
                Some(ExhaustedWait {
                    site: WaitSite::RxGain,
                    transaction: Transaction::EstimatorReady,
                })
            );
            assert!(AnalogCommand::of(&accesses).ends_with(&on_field));
            let published = forces(&accesses);
            let rx_off: std::vec::Vec<_> = (0..3)
                .map(|index| PbusCommand::from(crate::rx::gain_calibration::rx_off(index)))
                .collect();
            assert!(published.ends_with(&rx_off), "{ready:?}");
            assert_eq!(
                PbusEnd::of(&accesses).work_mode_after_last_command,
                Some(true)
            );
        }
    }

    /// An RX-off force test that runs out is the bank's fault: every write
    /// of its take-down runs, the three RX-off, the work mode and the
    /// registers, then the DC control is restored and nothing is
    /// published.
    #[test]
    fn an_rx_off_that_runs_out_is_the_bank_s_fault_and_publishes_nothing() {
        let (result, _, record, accesses) = run(
            over(
                answers(EstimatorReady::After(0), LOUD),
                PbusAnswers::StuckFrom(WIFI_RX_OFF),
            ),
            whole(),
            tables(),
        );
        assert_eq!(result, Err(PhyFault::Pbus));
        assert_eq!(record.count(), 3, "each RX-off that ran out");
        let end = PbusEnd::of(&accesses);
        // The work mode's clear of the debug mode rewrites the command word
        // whole, and the last RX-off that ran out left its transaction bit
        // set there: one write more that sets it, then the work mode.
        assert_eq!(end.commands, WIFI_RX_OFF + 3 + 1);
        assert_eq!(end.work_mode_after_last_command, Some(true));
    }

    #[test]
    fn a_cleanup_force_that_runs_out_is_the_search_s_fault() {
        // The first gain's eight forces and its search's twelve rounds of
        // four.
        let cleanup = SHARED_FIELD.start + 8 + 12 * 4;
        let mut log = JournalLog::new(over(
            answers(EstimatorReady::After(0), LOUD),
            PbusAnswers::StuckFrom(cleanup),
        ));
        let ((result, _), record) = on(&mut log, |counter, registers, record| {
            procedure(counter, registers, whole(), tables(), record)
        });
        assert_eq!(result, Err(PhyFault::Pbus));
        assert_eq!(
            record.count(),
            2 + 3,
            "both cleanup forces and the three RX-off"
        );
        let accesses = log.accesses();
        let end = PbusEnd::of(&accesses);
        // The work mode's rewrite of the command word with the last RX-off's
        // transaction bit is one write more that sets it.
        assert_eq!(end.commands, cleanup + 2 + 3 + 1);
        assert_eq!(end.work_mode_after_last_command, Some(true));
        let commands = AnalogCommand::of(&accesses);
        assert!(
            commands.ends_with(&AnalogCommand::of(&field_on())),
            "{commands:?}"
        );
    }

    /// The shared field's set that the analog host refuses is the bank's
    /// fault, at the field's site, and the bank's take-down still runs;
    /// nothing after the bank does.
    #[test]
    fn a_refused_field_set_is_the_bank_s_fault() {
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
            FrequencyAnswers, FrequencyReady, HostAnswers,
        };
        let mut log = JournalLog::new(answers(EstimatorReady::After(0), LOUD));
        let ((result, _), _) = on(&mut log, |counter, registers, record| {
            procedure(counter, registers, whole(), tables(), record)
        });
        assert!(result.is_ok(), "{result:?}");
        let whole_run = AnalogCommand::of(&log.accesses());
        let set = AnalogCommand::of(&field_on());
        let at = (0..=whole_run.len() - set.len())
            .rev()
            .find(|&at| whole_run[at..at + set.len()] == set[..])
            .expect("the run sets the field");
        let loud = answers(EstimatorReady::After(0), LOUD);
        let refused = EstimatorAnswers {
            ready: loud.ready,
            active: loud.active,
            dc: loud.dc,
            signal: loud.signal,
            rest: FrequencyAnswers {
                ready: FrequencyReady::After(0),
                rest: HostAnswers::stuck_from(at, |_| Some(0x5a)),
            },
        };
        let mut log = JournalLog::new(refused);
        let ((result, _), record) = on(&mut log, |counter, registers, record| {
            procedure(counter, registers, whole(), tables(), record)
        });
        assert!(result.is_err(), "{result:?}");
        assert_eq!(record.count(), 1);
        assert!(matches!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::RxGainField,
                ..
            })
        ));
        let accesses = log.accesses();
        // The shared bank's take-down: its three RX-off, then nothing of
        // the Wi-Fi bank.
        assert_eq!(PbusEnd::of(&accesses).commands, SHARED_RX_OFF + 3);
        assert_eq!(AnalogCommand::of(&accesses).len(), at + 1);
    }

    /// A fault at any estimate leaves the state's tables as they were: the
    /// procedure builds them beside the state's, and the bridge publishes
    /// them after `Ok` alone. The run without a fault publishes.
    #[test]
    fn a_fault_at_each_estimate_leaves_the_state_s_tables() {
        use crate::tracking::calibration::{
            PhyCalibrationRxGainTransition, PhyCalibrationTrackingAction,
        };
        let run = |ready| {
            let mut state = crate::state::PhyState::default();
            state.publish_rx_gain_tables(&tables());
            let mut log = JournalLog::new(answers(ready, NEAR));
            let memories = RadioMemories::new(&mut log, 0);
            let counter = Ticking(log.time());
            with_hardware(&log, memories, |hardware| {
                oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
                    .expect("TSENS is idle");
                PhyCalibrationRxGainTransition::lower(
                    PhyCalibrationTrackingAction::RecalibrateRxGain,
                    whole(),
                )
                .expect("the RX gain's action")
                .run::<RomShortDelay, _, _, _>(
                    &counter,
                    hardware,
                    &mut state,
                    |_, _| {},
                );
            })
            .expect("each memory holds its block's window");
            let estimates =
                u32::try_from(EstimatorReads::of(&log.accesses()).ready).expect("a small count");
            (state.rx_gain_tables(), state.record().count(), estimates)
        };
        let (published, faults, estimates) = run(EstimatorReady::After(0));
        assert_eq!(faults, 0);
        assert_ne!(published, tables());
        assert!(estimates > 0);
        for estimate in 0..estimates {
            let (kept, faults, _) = run(EstimatorReady::For(estimate));
            assert_eq!(faults, 1, "the estimate {estimate} ran out");
            assert_eq!(kept, tables(), "after a fault at the estimate {estimate}");
        }
    }
}

mod order;

mod bounds {
    use super::*;
    use crate::{
        analog::{pbus::FORCE_TEST_BOUND, rfpll::journal_tests::SAMPLE_PAST},
        calibration::estimator::{
            DC_IQ_BOUND, ENABLE_SETTLE_MICROS, READINESS_HOLD_MICROS, READINESS_SAMPLES,
        },
    };
    use oer_tools_test_journal::Access;
    use std::vec::Vec;

    fn ready_reads(accesses: &[Access]) -> u64 {
        EstimatorReads::of(accesses).ready as u64
    }

    fn force_tests(accesses: &[Access]) -> u64 {
        PbusEnd::of(accesses).commands as u64
    }

    /// `run` over `answers`: its result, its accesses and its microseconds.
    fn timed<A: Answers, T>(
        answers: A,
        run: impl FnOnce(&Ticking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
    ) -> (T, Vec<Access>, u64) {
        let mut log = JournalLog::new(answers);
        let ((result, micros), _) = on(&mut log, |counter, registers, record| {
            let result = run(counter, registers, record);
            (result, u64::from(counter.0.now()))
        });
        (result, log.accesses(), micros)
    }

    /// The estimate's bound is its two settles and a poll that never sees
    /// ready, each sample with its hold; that run spins within it.
    #[test]
    fn the_dc_iq_estimate_spins_within_its_bound() {
        let (result, accesses, micros) = timed(
            estimator(EstimatorReady::Never, 0),
            |counter, registers, record| {
                crate::calibration::estimator::dc_iq::<RomShortDelay, _>(
                    counter,
                    registers,
                    DC_IQ_REQUEST,
                    record,
                    WaitSite::RxDcOffset,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::EstimatorReady));
        let samples = ready_reads(&accesses);
        assert_eq!(samples, u64::from(READINESS_SAMPLES));
        assert_eq!(
            DC_IQ_BOUND.as_micros(),
            2 * ENABLE_SETTLE_MICROS + samples * READINESS_HOLD_MICROS
        );
        assert!(
            micros <= DC_IQ_BOUND.as_micros() + (samples + 2) * SAMPLE_PAST,
            "{micros} µs"
        );
    }

    /// The signal power's bound is its three settles and a poll that never
    /// sees ready; that run spins within it.
    #[test]
    fn the_signal_power_spins_within_its_bound() {
        let (result, accesses, micros) = timed(
            estimator(EstimatorReady::Never, 0),
            |counter, registers, record| {
                crate::rx::signal_power::signal_power::<RomShortDelay, _>(
                    counter,
                    registers,
                    12,
                    record,
                    WaitSite::CrystalDuty,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::EstimatorReady));
        let samples = ready_reads(&accesses);
        assert_eq!(samples, u64::from(READINESS_SAMPLES));
        let bound = crate::rx::signal_power::SIGNAL_POWER_BOUND.as_micros();
        assert_eq!(
            bound,
            3 * ENABLE_SETTLE_MICROS + samples * READINESS_HOLD_MICROS
        );
        assert!(micros <= bound + (samples + 3) * SAMPLE_PAST, "{micros} µs");
    }

    /// The saturation's bound is its eleven force tests at their longest
    /// and its settle; the run with every force test idle at its last
    /// read spins within it, and a force test that never ends ends it.
    #[test]
    fn the_rx_saturation_spins_within_its_bound() {
        let longest = EstimatorAnswers {
            rest: PbusAnswers::Idle(HostIdle::AfterEachCommand(
                oer_portable_time::Duration::from_micros(
                    crate::executor::wait::poll::OBSERVATION_MICROS + 1,
                ),
            )),
            ..estimator(EstimatorReady::Never, 0)
        };
        let (result, accesses, micros) = timed(longest, |counter, registers, record| {
            crate::rx::saturation::rx_saturation::<RomShortDelay, _>(
                counter,
                registers,
                0,
                record,
                WaitSite::RxSaturation,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        let forces = force_tests(&accesses);
        assert_eq!(forces, 11);
        let bound = crate::rx::saturation::RX_SATURATION_BOUND.as_micros();
        assert_eq!(bound, forces * FORCE_TEST_BOUND.as_micros() + 5);
        assert!(micros <= bound + (forces + 1) * SAMPLE_PAST, "{micros} µs");
        let out = EstimatorAnswers {
            rest: PbusAnswers::Idle(HostIdle::NeverAfterCommand),
            ..estimator(EstimatorReady::Never, 0)
        };
        let ((result, last), _, _) = timed(out, |counter, registers, record| {
            let result = crate::rx::saturation::rx_saturation::<RomShortDelay, _>(
                counter,
                registers,
                0,
                record,
                WaitSite::RxSaturation,
            );
            (result, record.last().map(|last| last.site))
        });
        assert_eq!(result, Err(PhyFault::Pbus));
        assert_eq!(last, Some(WaitSite::RxSaturation));
    }

    /// The RX gain's bound counts its longest run: no search accepts a
    /// round, every DC search takes its eight attempts, every force test
    /// is idle at its last read. The run makes the bound's counts and
    /// spins within it with its estimates ready at once.
    #[test]
    fn the_rx_gain_spins_within_its_bound() {
        use crate::rx::{
            dc_offset::{RX_DC_MINIMUM_BOUND, RX_DC_MINIMUM_MAX_ATTEMPTS},
            gain::{BASEBAND_ROUNDS, RADIO_ROUNDS, RX_GAIN_BOUND, SEARCH_SETTLE_MICROS},
            gain_calibration::FINE_CODES,
        };
        let whole = super::rx_gain::answers(EstimatorReady::After(0), super::rx_gain::LOUD);
        let longest = EstimatorAnswers {
            ready: whole.ready,
            active: whole.active,
            dc: whole.dc,
            signal: whole.signal,
            rest: PbusOver {
                pbus: PbusAnswers::Idle(HostIdle::AfterEachCommand(
                    oer_portable_time::Duration::from_micros(
                        crate::executor::wait::poll::OBSERVATION_MICROS + 1,
                    ),
                )),
                rest: whole.rest,
            },
        };
        let mut p = super::rx_gain::parameters();
        p.dc_calibrated = false;
        p.tables_initialized = false;
        let ((result, _), accesses, micros) = timed(longest, |counter, registers, record| {
            super::rx_gain::procedure(counter, registers, p, super::rx_gain::tables(), record)
        });
        assert!(result.is_ok(), "{result:?}");
        // The searches: a baseband one for each of the 8 Wi-Fi gains and
        // the 11 shared ones, a radio one for each fine code.
        let baseband = 19 * u64::from(BASEBAND_ROUNDS);
        let radio = FINE_CODES as u64 * u64::from(RADIO_ROUNDS);
        let minimums = 2 * baseband + radio;
        let estimates = ready_reads(&accesses);
        assert_eq!(estimates, minimums * u64::from(RX_DC_MINIMUM_MAX_ATTEMPTS));
        // Each bank's seven RX-on and three RX-off, the shared force, each
        // gain's DCO and gain forces (and the shared mixer), each search's
        // rounds and its cleanup, each fine code's force, and each bank's
        // publication's twice seven RX-on.
        let forces = force_tests(&accesses);
        assert_eq!(
            forces,
            2 * (7 + 3)
                + 1
                + 8 * 7
                + 11 * 8
                + 19 * 2
                + 4 * baseband
                + FINE_CODES as u64 * (1 + 2)
                + 2 * radio
                + 2 * 2 * 7
        );
        let settles = 2 * baseband + radio;
        let field =
            crate::analog::i2c::FIELD_WRITE_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS;
        assert_eq!(
            RX_GAIN_BOUND.as_micros(),
            forces * FORCE_TEST_BOUND.as_micros()
                + minimums * RX_DC_MINIMUM_BOUND.as_micros()
                + settles * SEARCH_SETTLE_MICROS
                + 2 * field
                + 2 * crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
                // Each bank's and each publication's work mode: its two
                // settles.
                + 4 * 3
        );
        assert_eq!(
            RX_DC_MINIMUM_BOUND.as_micros(),
            u64::from(RX_DC_MINIMUM_MAX_ATTEMPTS) * DC_IQ_BOUND.as_micros()
        );
        assert!(micros <= RX_GAIN_BOUND.as_micros(), "{micros} µs");
    }

    /// The RX DC offset's bound is its set-up's four force tests and, for
    /// each of its twelve rounds, two force tests, the settle and an
    /// estimate at its bound. A run that never converges, every force test
    /// at its longest, makes those counts and spins within the bound with
    /// its estimates ready at once.
    #[test]
    fn the_rx_dc_offset_spins_within_its_bound() {
        // An offset far outside every threshold: no round converges.
        let longest = EstimatorAnswers {
            rest: PbusAnswers::Idle(HostIdle::AfterEachCommand(
                oer_portable_time::Duration::from_micros(
                    crate::executor::wait::poll::OBSERVATION_MICROS + 1,
                ),
            )),
            dc: [0x3fff_0000, -0x3fff_0000, 0x7fff_ffff],
            ..estimator(EstimatorReady::After(0), 0)
        };
        let (result, accesses, micros) = timed(longest, |counter, registers, record| {
            crate::rx::dc_offset::rx_dco::<RomShortDelay, _>(
                counter,
                registers,
                [0x0100_0100; 2],
                record,
                WaitSite::RxDcOffset,
            )
        });
        let outcome = result.expect("the calibration ends");
        assert!(!outcome.converged);
        let rounds = u64::from(outcome.iterations);
        assert_eq!(rounds, 12);
        let forces = force_tests(&accesses);
        assert_eq!(forces, 4 + 2 * rounds);
        assert_eq!(
            crate::rx::dc_offset::RX_DCO_BOUND.as_micros(),
            forces * FORCE_TEST_BOUND.as_micros() + rounds * (10 + DC_IQ_BOUND.as_micros())
        );
        assert!(
            micros <= crate::rx::dc_offset::RX_DCO_BOUND.as_micros(),
            "{micros} µs"
        );
    }
}
