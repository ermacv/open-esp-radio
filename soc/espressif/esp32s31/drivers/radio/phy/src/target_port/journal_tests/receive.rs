//! The receive leaves' procedures on the journal of register accesses: the
//! DC/IQ estimate, the RX DC offset, the RX saturation, the signal power,
//! the crystal duty and the RX gain. Each test reads what a procedure did
//! from the journal (its force tests, its estimator's control writes and
//! reads, its analog commands) and its result and record, against what the
//! vendor's procedure does, written out here.

use oer_portable_machine_model::{Answers, AsWritten, JournalLog};
use oer_portable_time_model::VirtualCounter;
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_hal::{
    radio::phy::registers::journal::JournalPlacement,
    radio::phy::registers::journal::RadioMemories,
    radio::phy::registers::journal::with_sensed_hardware,
};
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;

use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Accumulators;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Activity;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Estimator;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::EstimatorScript;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Readiness;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Signal;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use crate::journal_runs::{self as runs, marked, poll, same, settle, vendor_force};
use crate::{
    analog::pbus::{PbusPath, PbusPoint, Selector},
    calibration::estimator::PhyDcIqEstimateRequest,
    fault::PhyFault,
    record::{ExhaustedWait, PhyRecord, Transaction, WaitSite},
};

/// A counter over a run's time: each sample moves it a microsecond.
struct Ticking<'t>(&'t VirtualCounter);

impl oer_portable_time_contracts_settle::SettleCounter for Ticking<'_> {
    fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        self.0.sample()
    }
}

impl oer_portable_time_contracts_clock::Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.now()))
    }
}

impl crate::wait::WaitTally for Ticking<'_> {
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

type Hardware<'a, 'b, A> =
    SensedHardware<'a, JournalPlacement<'b, A, oer_portable_machine_model::Unmarked>>;

/// `run` over the chip's blocks on `log`, TSENS acquired; the record it
/// left beside its result.
fn on<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Ticking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Ticking(log.time());
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(log, memories, |hardware| {
        // TSENS is held from the cold RF-init's acquisition on, as the
        // leaves run under it.
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// A level's body: its fault when it fails, else nothing.
fn body(ends: crate::journal_runs::Ends) -> Result<(), PhyFault> {
    match ends {
        crate::journal_runs::Ends::Well => Ok(()),
        crate::journal_runs::Ends::Fails => Err(PhyFault),
    }
}

/// The device models of the receive leaves' runs.
type Devices = PhyDevices<AsWritten>;

/// The chip's blocks over the models, marked.
type Marked<'h, 'a, A = Devices> = runs::Marked<'h, 'a, A>;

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
    devices.fe.pbus = pbus;
    devices.fe.estimator = Estimator::new(estimator);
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

/// The vendor's `phy_iq_est_enable` at `control`: the configuration and
/// the start's enable, 1 µs, the measurement's enable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable`).
pub(super) fn vendor_enable<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    control: u16,
) {
    use oer_soc_espressif_esp32s31_hal::{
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
pub(super) fn vendor_poll<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    not_ready: u32,
    ready: crate::wait::Seen,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator as estimator;
    for _ in 0..not_ready {
        let _ = estimator::sample_readiness(hardware);
        settle(counter, 1);
    }
    if ready == crate::wait::Seen::Ready {
        let _ = estimator::sample_readiness(hardware);
    }
}

/// The vendor's `phy_iq_est_disable`: the measurement's disable, 1 µs, the
/// start's disable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_disable`).
pub(super) fn vendor_disable<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
) {
    use oer_soc_espressif_esp32s31_hal::{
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
    ready: crate::wait::Seen,
) {
    vendor_enable(counter, hardware, control);
    vendor_poll(counter, hardware, not_ready, ready);
    if ready == crate::wait::Seen::Ready {
        let _ = oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::read_dc_iq_accumulators(
            hardware,
        );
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
fn readiness() -> [(Readiness, u32, crate::wait::Seen); 5] {
    use crate::wait::Seen::{NotReady, Ready};
    [
        (Readiness::After(0), 0, Ready),
        (Readiness::After(3), 3, Ready),
        (Readiness::After(9_999), 9_999, Ready),
        (Readiness::After(10_000), 10_000, NotReady),
        (Readiness::Never, 10_000, NotReady),
    ]
}

const DC_IQ_REQUEST: PhyDcIqEstimateRequest = PhyDcIqEstimateRequest {
    control: 0x0fa0,
    mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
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
                    crate::calibration::estimator::dc_iq::<_>(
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
            if readies == crate::wait::Seen::Ready {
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
                assert_eq!(record, PhyRecord::CLEAN);
            } else {
                assert_eq!(result, Err(PhyFault));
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
/// `first` is not ready.
///
/// SOURCE: ROM_REV0_PHY_RX_DCO_CAL, BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
fn vendor_rx_dco<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    initial: [u16; 2],
    rounds: &[[u16; 2]],
    stuck: Option<usize>,
    first: crate::wait::Seen,
    not_ready: u32,
) {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB};
    use oer_soc_espressif_esp32s31_hal::radio::phy::{pbus::read_result, rx_dco};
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
            if first == crate::wait::Seen::NotReady {
                vendor_estimate(
                    counter,
                    hardware,
                    0x0fa0,
                    10_000,
                    crate::wait::Seen::NotReady,
                );
                break 'run false;
            }
            vendor_estimate(
                counter,
                hardware,
                0x0fa0,
                not_ready,
                crate::wait::Seen::Ready,
            );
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
        first: crate::wait::Seen,
    ) -> (
        Result<crate::rx::dc_offset::PhyRxDcoOutcome, PhyFault>,
        PhyRecord,
    ) {
        let (result, record) = same(
            devices,
            |counter, hardware, record| {
                crate::rx::dc_offset::rx_dco::<_>(
                    counter,
                    hardware,
                    configuration,
                    record,
                    WaitSite::RxDcOffset,
                )
            },
            |counter, hardware| vendor_rx_dco(counter, hardware, initial, rounds, stuck, first, 0),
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
                crate::wait::Seen::Ready,
            );
            let outcome = result.expect("the calibration ends");
            assert!(outcome.converged);
            assert_eq!(outcome.iterations, 1);
            assert_eq!(outcome.configuration, configuration);
            assert_eq!(record, PhyRecord::CLEAN);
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
                crate::wait::Seen::Ready,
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
            assert_eq!(record, PhyRecord::CLEAN);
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
                    crate::rx::dc_offset::rx_dco::<_>(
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
    /// (4 192 by five: 131); with 3 in that field, by four (262). The field
    /// begins at bit 6: from bit 5 the second word would read 7.
    #[test]
    fn the_pbus_result_sets_the_step() {
        for (result_word, step) in [(0b100_111100, 131_u16), (0b011_111100, 262)] {
            for (configuration, initial) in CONFIGURATIONS.into_iter().zip(INITIAL) {
                let rounds = moving(initial, |_| (step, step.wrapping_neg()));
                let (result, record) = run(
                    || {
                        devices_with(
                            Pbus::with_bb_results(
                                PbusScript::Idle(HostIdle::AtFirstRead),
                                Some([0, result_word]),
                            ),
                            constant(FAR),
                        )
                    },
                    configuration,
                    initial,
                    &rounds,
                    None,
                    crate::wait::Seen::Ready,
                );
                let outcome = result.expect("the calibration ends");
                assert!(!outcome.converged);
                let [i, q] = initial;
                let (i, q) = (i.wrapping_sub(12 * step), q.wrapping_add(12 * step));
                assert_eq!(
                    outcome.configuration,
                    [u32::from(i) | (u32::from(q) << 16), configuration[1]],
                    "{result_word:#b}"
                );
                assert_eq!(record, PhyRecord::CLEAN);
            }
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
                crate::wait::Seen::Ready,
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
                0 => (i16::try_from(first).unwrap().cast_unsigned(), 0),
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
                crate::wait::Seen::Ready,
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
                crate::wait::Seen::Ready,
            );
            assert_eq!(result, Err(PhyFault));
            assert_eq!(record.count(), 1);
            assert_eq!(
                record.last_cause(),
                Some((WaitSite::RxDcOffset, crate::record::Cause::Pbus))
            );
        }
        let (result, record) = run(
            || devices(script(Readiness::Never, 0)),
            CONFIGURATIONS[1],
            INITIAL[1],
            &rounds,
            None,
            crate::wait::Seen::NotReady,
        );
        assert_eq!(result, Err(PhyFault));
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::RxDcOffset, crate::record::Cause::EstimatorReady))
        );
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
        for fails in [
            crate::journal_runs::Ends::Well,
            crate::journal_runs::Ends::Fails,
        ] {
            let (result, record) = same(
                || devices(EstimatorScript::QUIET),
                |_, hardware, _| {
                    crate::scope::within(ControlCleared::new(hardware), |_| body(fails))
                },
                |_, hardware| {
                    oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco::clear_control(hardware);
                    oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco::leave_control(hardware);
                },
            );
            assert_eq!(result, body(fails), "fails: {fails:?}");
            assert_eq!(record, PhyRecord::CLEAN, "fails: {fails:?}");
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
    fn forces() -> [(Selector, PbusPath, u16); 11] {
        [
            (RftxA, First, 0),
            (RftxA, Second, 1),
            (RftxB, First, 0),
            (Rfrx, First, 0x40),
            // `phy_param[2]`.
            (Rfrx, Second, 0xbf),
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
        use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, iq_estimator, pbus::port};
        use oer_soc_espressif_family_radio_phy::pbus::{configure_debug_mode, configure_work_mode};
        for stuck in [None, Some(0), Some(5), Some(10)] {
            for active in [0, 1, 42, 100, 200] {
                let pbus = stuck.map_or(PbusScript::Idle(HostIdle::AtFirstRead), |stuck| {
                    PbusScript::StuckFrom(stuck)
                });
                let (result, record) = same(
                    || devices_with(Pbus::new(pbus), script(Readiness::Never, active)),
                    |counter, hardware, record| {
                        crate::rx::saturation::rx_saturation::<_>(
                            counter,
                            hardware,
                            record,
                            WaitSite::RxSaturation,
                        )
                    },
                    |counter, hardware| {
                        configure_debug_mode(&mut port(hardware));
                        if vendor_forces(counter, hardware, &forces(), stuck) {
                            settle(counter, 5);
                            for _ in 0..100 {
                                let _ = iq_estimator::sample_activity(hardware);
                            }
                        }
                        // ROM `phy_pbus_force_mode(0)`: the work mode, and
                        // for the enabled Wi-Fi baseband of these models
                        // its pulse between 1 µs and 2 µs.
                        assert!(configure_work_mode(&mut port(hardware)));
                        settle(counter, 1);
                        agc::configure_pbus_work_mode_pulse(hardware);
                        settle(counter, 2);
                        agc::clear_pbus_work_mode_pulse(hardware);
                    },
                );
                match stuck {
                    None => {
                        let measured = result.expect("the check ends");
                        assert_eq!(u32::from(measured.saturated_samples), active.min(100));
                        assert_eq!(record, PhyRecord::CLEAN);
                    }
                    Some(_) => {
                        assert_eq!(result, Err(PhyFault));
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
        use oer_soc_espressif_esp32s31_hal::{
            radio::phy::{iq_estimator, pbus},
            types::PhyClockPair::Enabled,
        };
        for (ready, not_ready, readies) in readiness() {
            for (shift, control) in [(2, 0x4), (12, 0x1000), (33, 0x2)] {
                let (result, record) = same(
                    || devices(script(ready, 0)),
                    |counter, hardware, record| {
                        crate::rx::signal_power::signal_power::<_>(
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
                        if readies == crate::wait::Seen::Ready {
                            let _ = iq_estimator::read_signal_power(hardware);
                        } else {
                            vendor_disable(counter, hardware);
                        }
                    },
                );
                if readies == crate::wait::Seen::Ready {
                    assert_eq!(result, Ok(power(shift, WORDS)), "{shift}");
                    assert_eq!(record, PhyRecord::CLEAN);
                } else {
                    assert_eq!(result, Err(PhyFault));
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
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;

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
        fn written(&self, address: Address, byte: u8, now: oer_portable_machine_model::RunInstant) {
            self.rest.written(address, byte, now);
        }

        fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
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
        devices.fe.pbus = Pbus::new(pbus);
        devices.fe.estimator = Estimator::new(EstimatorScript {
            signal: power.signal(),
            ..script(ready, 0)
        });
        devices
    }

    pub(super) const PARAMETER: XtalDutyCalibrationParameters =
        XtalDutyCalibrationParameters { restore_duty: 0x21 };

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
        use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
        analog_bus::write_byte(
            analog_master(hardware),
            routed(analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS).expect("a host serves it"),
            duty,
            runs::poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }

    fn path_off<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
        use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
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
        use oer_soc_espressif_esp32s31_hal::{
            radio::phy::{iq_estimator, pbus},
            types::PhyClockPair::Enabled,
        };
        pbus::configure_tx_clock(hardware, Enabled);
        pbus::configure_rx_clock(hardware, Enabled);
        vendor_disable(counter, hardware);
        vendor_enable(counter, hardware, 0x1000);
        vendor_poll(counter, hardware, not_ready, crate::wait::Seen::Ready);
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
        (Rfrx, Second, crate::analog::pbus::RX_PATH as u16),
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
        stuck: crate::journal_runs::Ends,
    ) {
        use oer_soc_espressif_esp32s31_hal::{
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
            assert_eq!(ran_out, stuck == crate::journal_runs::Ends::Fails);
        }
        assert!(
            oer_soc_espressif_family_radio_phy::pbus::configure_work_mode(&mut pbus::port(
                hardware
            ))
        );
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
        use oer_soc_espressif_esp32s31_hal::{
            radio::phy::pbus, radio::phy::registers::analog_master, radio::phy::rx_dco,
            system::owner::SharedPhyAccess, types::PhyClockPair::Enabled,
        };
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
        use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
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
            oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(
                hardware,
            ));
            let forces = SET_UP;
            if end == End::SetUp {
                assert!(!vendor_forces(counter, hardware, &forces, Some(0)));
                take_down(counter, hardware, crate::journal_runs::Ends::Fails);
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
                if end == End::NeverReady {
                    crate::wait::Seen::NotReady
                } else {
                    crate::wait::Seen::Ready
                },
                not_ready,
            );
            rx_dco::leave_control(hardware);
            if end == End::NeverReady {
                take_down(counter, hardware, crate::journal_runs::Ends::Well);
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
            take_down(
                counter,
                hardware,
                if end == End::TakeDown && pass == 1 {
                    crate::journal_runs::Ends::Fails
                } else {
                    crate::journal_runs::Ends::Well
                },
            );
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
                crate::analog::crystal_duty::crystal_duty::<_>(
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
    /// A counter that keeps each departure a run marks, beside the number
    /// of the journal's entries before it; it counts no wait.
    struct Departing<'l> {
        log: &'l JournalLog<Crystal>,
        marks: core::cell::RefCell<std::vec::Vec<(crate::wait::Departure, usize)>>,
    }

    impl oer_portable_time_contracts_settle::SettleCounter for Departing<'_> {
        fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
            limit.micros()
        }
        fn sample(&self) -> u32 {
            self.log.time().sample()
        }
    }

    impl crate::wait::WaitTally for Departing<'_> {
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
        fn departed(&self, departure: crate::wait::Departure) {
            self.marks
                .borrow_mut()
                .push((departure, self.log.entries().len()));
        }
    }

    /// Each pass marks its departure from the vendor's saved RX DC control
    /// word once, at its opening, where the vendor reads the word to write
    /// it back at the pass's end.
    #[test]
    fn each_pass_marks_its_departure_at_its_opening() {
        let mut log = JournalLog::new(crystal(
            0x05,
            Readiness::After(0),
            Power::Dip(5),
            PbusScript::Idle(HostIdle::AtFirstRead),
        ));
        let memories = RadioMemories::new(&mut log, 0);
        let log = &log;
        let counter = Departing {
            log,
            marks: core::cell::RefCell::new(std::vec::Vec::new()),
        };
        let mut record = PhyRecord::CLEAN;
        let result = with_sensed_hardware(log, memories, |hardware| {
            crate::analog::crystal_duty::crystal_duty::<_>(
                &counter,
                hardware,
                PARAMETER,
                &mut record,
                WaitSite::CrystalDuty,
            )
        })
        .expect("each memory holds its block's window");
        assert!(result.is_ok(), "{result:?}");
        let marks = counter.marks.into_inner();
        assert_eq!(
            marks
                .iter()
                .map(|(departure, _)| *departure)
                .collect::<std::vec::Vec<_>>(),
            [crate::wait::Departure::RxDcoControlSavedByCrystalDuty; 2]
        );
        // Each mark opens its pass: the first command of the analog bus
        // after it is the pass's first, the path field's read before its
        // write, the same in both passes.
        let entries = log.entries();
        let opening: std::vec::Vec<_> = marks
            .iter()
            .map(|(_, at)| {
                entries.iter().skip(*at).find_map(|entry| match entry {
                    oer_portable_machine_model::Entry::Access(access)
                        if access.direction == oer_portable_machine_model::Direction::Write =>
                    {
                        oer_soc_espressif_esp32s31_testing_models::analog_bus::command_of(access)
                    }
                    _ => None,
                })
            })
            .collect();
        assert_eq!(opening.first(), opening.get(1));
        assert_eq!(
            opening
                .first()
                .copied()
                .flatten()
                .map(|command| command.direction),
            Some(oer_soc_espressif_esp32s31_testing_models::analog_bus::ReadWrite::Read)
        );
    }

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
                assert_eq!(record, PhyRecord::CLEAN);
                assert_eq!(outcome.initial_duty, initial);
                assert_eq!(outcome.low_frequency.frequency.mhz(), 0x988);
                assert_eq!(outcome.low_frequency.best_candidate, first + 5);
                assert_eq!(outcome.low_frequency.best_filtered_power, 1);
                assert_eq!(outcome.high_frequency.frequency.mhz(), 0x9b0);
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
                crate::record::Cause::Pbus,
                1 + 3,
            ),
            (
                End::NeverReady,
                Readiness::Never,
                PbusScript::Idle(HostIdle::AtFirstRead),
                crate::record::Cause::EstimatorReady,
                1,
            ),
            (
                End::TakeDown,
                Readiness::After(0),
                PbusScript::StuckFrom(38 - 3),
                crate::record::Cause::Pbus,
                3,
            ),
        ];
        for (end, ready, pbus, cause, records) in cases {
            let (result, record) = calibrated(
                || crystal(0x1e, ready, Power::Flat, pbus),
                0x1e,
                0,
                4,
                first(0x1e),
                end,
            );
            assert_eq!(result.map(|_| ()), Err(PhyFault), "{end:?}");
            assert_eq!(record.count(), records, "{end:?}");
            assert_eq!(
                record.last_cause(),
                Some((WaitSite::CrystalDuty, cause)),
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
                let outcome = crate::analog::crystal_duty::crystal_duty::<_>(
                    counter,
                    hardware,
                    PARAMETER,
                    record,
                    WaitSite::CrystalDuty,
                );
                (
                    outcome,
                    oer_portable_time_contracts_clock::Clock::now(counter).as_micros(),
                )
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
        use crate::wait::poll::OBSERVATION_MICROS;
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
        use oer_soc_espressif_esp32s31_hal::{
            radio::phy::pbus, system::owner::SharedPhyAccess, types::PhyClockPair::Enabled,
        };
        for fails in [
            crate::journal_runs::Ends::Well,
            crate::journal_runs::Ends::Fails,
        ] {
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
                    let prepared =
                        Prepared::<_, _>::new(counter, hardware, record, WaitSite::CrystalDuty);
                    crate::scope::within(prepared, |_| body(fails))
                },
                |counter, hardware| {
                    hardware.start_calibration_tone(0x80, 0);
                    pbus::configure_rx_clock(hardware, Enabled);
                    pbus::configure_tx_clock(hardware, Enabled);
                    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
                        &mut pbus::port(hardware),
                    );
                    assert!(vendor_forces(counter, hardware, &SET_UP, None));
                    take_down(counter, hardware, crate::journal_runs::Ends::Well);
                },
            );
            assert_eq!(result, body(fails), "fails: {fails:?}");
            assert_eq!(record, PhyRecord::CLEAN, "fails: {fails:?}");
        }
    }
}

/// The RX gain's calibration and publication, whole.
mod gain;

mod bounds {
    use super::*;
    use crate::{
        analog::{pbus::FORCE_TEST_BOUND, rfpll::journal_tests::SAMPLE_PAST},
        calibration::estimator::{
            DC_IQ_BOUND, ENABLE_SETTLE_MICROS, READINESS_HOLD_MICROS, READINESS_SAMPLES,
        },
    };

    /// What a run leaves: its result, the ready status's reads, the force
    /// tests and its microseconds.
    struct Timed<T> {
        result: T,
        ready_reads: u64,
        force_tests: u64,
        micros: u64,
    }

    /// `run` over `devices`.
    fn timed<T>(
        devices: Devices,
        run: impl FnOnce(&Ticking<'_>, &mut Hardware<'_, '_, Devices>, &mut PhyRecord) -> T,
    ) -> Timed<T> {
        let mut log = JournalLog::new(devices);
        let ((result, micros), _) = on(&mut log, |counter, registers, record| {
            let result = run(counter, registers, record);
            (result, u64::from(counter.0.now()))
        });
        Timed {
            result,
            ready_reads: u64::from(log.answers().fe.estimator.ready_reads()),
            force_tests: log.answers().fe.pbus.commands() as u64,
            micros,
        }
    }

    /// The models with the estimator never ready and every force test idle
    /// as `pbus` says.
    fn never_ready(pbus: PbusScript) -> Devices {
        devices_with(Pbus::new(pbus), script(Readiness::Never, 0))
    }

    /// A force test idle at its window's last read.
    fn longest() -> PbusScript {
        PbusScript::Idle(HostIdle::AfterEachCommand(
            oer_portable_time_values::Duration::from_micros(
                crate::wait::poll::OBSERVATION_MICROS + 1,
            ),
        ))
    }

    /// The estimate's bound is its two settles and a poll that never sees
    /// ready, each sample with its hold; that run spins within it.
    #[test]
    fn the_dc_iq_estimate_spins_within_its_bound() {
        let run = timed(
            never_ready(PbusScript::Idle(HostIdle::AtFirstRead)),
            |counter, registers, record| {
                crate::calibration::estimator::dc_iq::<_>(
                    counter,
                    registers,
                    DC_IQ_REQUEST,
                    record,
                    WaitSite::RxDcOffset,
                )
            },
        );
        assert_eq!(run.result, Err(PhyFault));
        let samples = run.ready_reads;
        assert_eq!(samples, u64::from(READINESS_SAMPLES));
        assert_eq!(
            DC_IQ_BOUND.as_micros(),
            2 * ENABLE_SETTLE_MICROS + samples * READINESS_HOLD_MICROS
        );
        assert!(
            run.micros <= DC_IQ_BOUND.as_micros() + (samples + 2) * SAMPLE_PAST,
            "{} µs",
            run.micros
        );
    }

    /// The signal power's bound is its three settles and a poll that never
    /// sees ready; that run spins within it.
    #[test]
    fn the_signal_power_spins_within_its_bound() {
        let run = timed(
            never_ready(PbusScript::Idle(HostIdle::AtFirstRead)),
            |counter, registers, record| {
                crate::rx::signal_power::signal_power::<_>(
                    counter,
                    registers,
                    12,
                    record,
                    WaitSite::CrystalDuty,
                )
            },
        );
        assert_eq!(run.result, Err(PhyFault));
        let samples = run.ready_reads;
        assert_eq!(samples, u64::from(READINESS_SAMPLES));
        let bound = crate::rx::signal_power::SIGNAL_POWER_BOUND.as_micros();
        assert_eq!(
            bound,
            3 * ENABLE_SETTLE_MICROS + samples * READINESS_HOLD_MICROS
        );
        assert!(
            run.micros <= bound + (samples + 3) * SAMPLE_PAST,
            "{} µs",
            run.micros
        );
    }

    /// The saturation's bound is its eleven force tests at their longest,
    /// its settle and the work mode's two settles; the run with every force test idle at its last
    /// read spins within it, and a force test that never ends ends it.
    #[test]
    fn the_rx_saturation_spins_within_its_bound() {
        let run = timed(never_ready(longest()), |counter, registers, record| {
            crate::rx::saturation::rx_saturation::<_>(
                counter,
                registers,
                record,
                WaitSite::RxSaturation,
            )
        });
        assert!(run.result.is_ok(), "{:?}", run.result);
        let forces = run.force_tests;
        assert_eq!(forces, 11);
        let bound = crate::rx::saturation::RX_SATURATION_BOUND.as_micros();
        assert_eq!(bound, forces * FORCE_TEST_BOUND.as_micros() + 5 + 1 + 2);
        // Each settle may pass its end by a sample: the force tests', the
        // check's and the work mode's two.
        assert!(
            run.micros <= bound + (forces + 3) * SAMPLE_PAST,
            "{} µs",
            run.micros
        );
        let out = timed(
            never_ready(PbusScript::Idle(HostIdle::NeverAfterCommand)),
            |counter, registers, record| {
                let result = crate::rx::saturation::rx_saturation::<_>(
                    counter,
                    registers,
                    record,
                    WaitSite::RxSaturation,
                );
                (result, record.last().map(|last| last.site))
            },
        );
        assert_eq!(out.result, (Err(PhyFault), Some(WaitSite::RxSaturation)));
    }

    /// The RX DC offset's bound is its set-up's four force tests and, for
    /// each of its twelve rounds, two force tests, the settle and an
    /// estimate at its bound. A run that never converges, every force test
    /// at its longest, makes those counts and spins within the bound with
    /// its estimates ready at once.
    #[test]
    fn the_rx_dc_offset_spins_within_its_bound() {
        // An offset far outside every threshold: no round converges.
        let far = EstimatorScript {
            accumulators: Accumulators::Constant([0x3fff_0000, -0x3fff_0000, 0x7fff_ffff]),
            ..script(Readiness::After(0), 0)
        };
        let run = timed(
            devices_with(Pbus::new(longest()), far),
            |counter, registers, record| {
                crate::rx::dc_offset::rx_dco::<_>(
                    counter,
                    registers,
                    [0x0100_0100; 2],
                    record,
                    WaitSite::RxDcOffset,
                )
            },
        );
        let outcome = run.result.expect("the calibration ends");
        assert!(!outcome.converged);
        let rounds = u64::from(outcome.iterations);
        assert_eq!(rounds, 12);
        let forces = run.force_tests;
        assert_eq!(forces, 4 + 2 * rounds);
        assert_eq!(
            crate::rx::dc_offset::RX_DCO_BOUND.as_micros(),
            forces * FORCE_TEST_BOUND.as_micros() + rounds * (10 + DC_IQ_BOUND.as_micros())
        );
        assert!(
            run.micros <= crate::rx::dc_offset::RX_DCO_BOUND.as_micros(),
            "{} µs",
            run.micros
        );
    }
}
