//! The receive leaves' procedures against today's machines on the journal
//! of register accesses: the DC/IQ estimate, the RX DC offset, the RX
//! saturation, the signal power and the crystal duty. Today's machines are
//! driven as today's lowering drove them, their delays ended at once; each
//! comparison runs both over the same answers and finds the same accesses
//! and the same outcome.

use core::cell::Cell;

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::registers::journal::{
        EstimatorAnswers, EstimatorReads, EstimatorReady, HostIdle, JournalPlacement, PbusAnswers,
        PbusEnd, PbusOver, RadioMemories, SignalWords, with_hardware,
    },
};
use oer_portable_mmio::journal::{Answers, JournalLog, compare_runs};
use oer_portable_time::Instant;

use crate::{
    RomShortDelay,
    calibration::estimator::{
        PhyDcIqAction, PhyDcIqCompletion, PhyDcIqEstimateRequest, PhyDcIqEstimateTransition,
    },
    fault::PhyFault,
    record::{ExhaustedWait, PhyRecord, Transaction, WaitSite},
};

/// A counter whose time moves a microsecond at each sample.
#[derive(Default)]
struct Ticking {
    micros: Cell<u64>,
}

impl oer_portable_settle::SettleCounter for Ticking {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        crate::executor::test_clock::sample_at(Instant::from_micros(micros))
    }
}

impl crate::executor::wait::WaitTally for Ticking {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

type Hardware<'a, 'b, A> = PhyHardware<'a, JournalPlacement<'b, A>>;

/// `run` over the chip's blocks on `log`, TSENS acquired; the record it
/// left beside its result.
fn on<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Ticking, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let counter = Ticking::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        // The restore slot of the RX DC offset's control is TSENS's, held
        // from the cold RF-init's acquisition on.
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// Run today's machine and the procedure over `answers`: their accesses
/// are the same, and each outcome is what `same` accepts.
fn compare<A: Answers + Clone, O, N>(
    answers: A,
    today: impl FnOnce(&Ticking, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> O,
    procedure: impl FnOnce(&Ticking, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> N,
    same: impl FnOnce(&O, &N) -> bool,
) where
    O: core::fmt::Debug,
    N: core::fmt::Debug,
{
    let mut old = None;
    let mut new = None;
    let difference = compare_runs(
        answers,
        |log| old = Some(on(log, today).0),
        |log| new = Some(on(log, procedure).0),
    );
    assert_eq!(difference, None, "today's machine and the procedure differ");
    let (old, new) = (old.expect("today ran"), new.expect("the procedure ran"));
    assert!(same(&old, &new), "today: {old:?}, procedure: {new:?}");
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

/// The readiness answers each comparison runs over: at once, after a few
/// reads, at the poll's last read, one read after it, and never.
fn readiness() -> [EstimatorReady; 5] {
    let last = u32::from(crate::HARDWARE_EDGE_LIMIT) - 1;
    [
        EstimatorReady::After(0),
        EstimatorReady::After(3),
        EstimatorReady::After(last),
        EstimatorReady::After(last + 1),
        EstimatorReady::Never,
    ]
}

/// One action of today's DC/IQ estimate, as today's receive program
/// completes it: a delay at once, the readiness poll and the accumulators'
/// reads in one capture.
fn today_dc_iq_step(
    counter: &Ticking,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    action: PhyDcIqAction,
) -> PhyDcIqCompletion {
    use crate::executor::rx::Hardware as _;
    registers
        .estimator::<RomShortDelay, _>(counter, action)
        .expect("today's estimator completes its action")
}

/// Today's DC/IQ estimate, to its end.
fn today_dc_iq(
    counter: &Ticking,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    request: PhyDcIqEstimateRequest,
) -> PhyDcIqAction {
    let mut machine = PhyDcIqEstimateTransition::new(request);
    loop {
        let action = machine.action();
        if matches!(
            action,
            PhyDcIqAction::Complete(_) | PhyDcIqAction::Failed(_)
        ) {
            return action;
        }
        let completion = today_dc_iq_step(counter, registers, action);
        machine
            .advance(completion)
            .expect("today's machine takes its completion");
    }
}

const DC_IQ_REQUEST: PhyDcIqEstimateRequest = PhyDcIqEstimateRequest {
    iteration: 2,
    chain: 1,
    control: 0x0fa0,
    mode: 0,
};

#[test]
fn the_dc_iq_estimate_is_today_s() {
    for ready in readiness() {
        for active in [0, 1, 7] {
            compare(
                estimator(ready, active),
                |counter, registers, _| today_dc_iq(counter, registers, DC_IQ_REQUEST),
                |counter, registers, record| {
                    crate::calibration::estimator::dc_iq::<RomShortDelay, _>(
                        counter,
                        registers,
                        DC_IQ_REQUEST,
                        record,
                        WaitSite::RxDcOffset,
                    )
                },
                |old, new| match (old, new) {
                    (PhyDcIqAction::Complete(old), Ok(new)) => old == new,
                    (PhyDcIqAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                    _ => false,
                },
            );
        }
    }
}

mod rx_dc_offset {
    use super::*;
    use crate::rx::dc_offset::{
        PhyRxDcoRequest,
        today::{PhyRxDcoAction, PhyRxDcoExternalBinding, PhyRxDcoTransition},
    };

    /// One action of today's RX DC offset, as today's port completed it.
    pub(super) fn today_step(
        counter: &Ticking,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        action: PhyRxDcoAction,
        record: &mut PhyRecord,
        site: WaitSite,
    ) -> crate::rx::dc_offset::today::PhyRxDcoCompletion {
        match PhyRxDcoExternalBinding::lower(action).expect("a pending action lowers") {
            PhyRxDcoExternalBinding::Mmio(binding) => {
                binding.execute_target(registers).expect("the slot is free")
            }
            PhyRxDcoExternalBinding::Pbus(binding) => {
                crate::analog::pbus::force_for_parent(counter, registers, binding, record, site)
            }
            PhyRxDcoExternalBinding::Timer(binding) => binding.into_completion(),
            PhyRxDcoExternalBinding::DcIq(_) => {
                let PhyRxDcoAction::DcIq(action) = action else {
                    panic!("an estimate's binding comes of its action");
                };
                crate::rx::dc_offset::today::PhyRxDcoCompletion::DcIq(today_dc_iq_step(
                    counter, registers, action,
                ))
            }
        }
    }

    /// Today's RX DC offset, to its end.
    fn today(
        counter: &Ticking,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        request: PhyRxDcoRequest,
        record: &mut PhyRecord,
        site: WaitSite,
    ) -> PhyRxDcoAction {
        let mut machine = PhyRxDcoTransition::new(request);
        loop {
            let action = machine.action();
            if matches!(
                action,
                PhyRxDcoAction::Complete(_) | PhyRxDcoAction::Failed(_)
            ) {
                return action;
            }
            let completion = today_step(counter, registers, action, record, site);
            machine
                .advance(completion)
                .expect("today's machine takes its completion");
        }
    }

    #[test]
    fn the_rx_dc_offset_is_today_s() {
        let pbus = [
            PbusAnswers::Idle(HostIdle::AtFirstRead),
            PbusAnswers::StuckFrom(0),
            PbusAnswers::StuckFrom(3),
            PbusAnswers::StuckFrom(9),
        ];
        for configuration in [[0x0100_0100; 2], [0xfff0_0010, 0x55aa_aa55]] {
            let request = PhyRxDcoRequest {
                configuration,
                ..PhyRxDcoRequest::XTAL_DUTY
            };
            for rest in pbus {
                // Twelve rounds of a poll at its last read are the bound's
                // test; here a few reads stand for it.
                for ready in [
                    EstimatorReady::After(0),
                    EstimatorReady::After(3),
                    EstimatorReady::Never,
                ] {
                    compare(
                        EstimatorAnswers {
                            rest,
                            ..estimator(ready, 0)
                        },
                        |counter, registers, record| {
                            today(counter, registers, request, record, WaitSite::RxDcOffset)
                        },
                        |counter, registers, record| {
                            crate::rx::dc_offset::rx_dco::<RomShortDelay, _>(
                                counter,
                                registers,
                                configuration,
                                record,
                                WaitSite::RxDcOffset,
                            )
                        },
                        |old, new| match (old, new) {
                            (PhyRxDcoAction::Complete(old), Ok(new)) => old == new,
                            (
                                PhyRxDcoAction::Failed(
                                    crate::rx::dc_offset::today::PhyRxDcoFailure::PbusForceTimedOut(
                                        _,
                                    ),
                                ),
                                Err(PhyFault::Pbus),
                            )
                            | (
                                PhyRxDcoAction::Failed(
                                    crate::rx::dc_offset::today::PhyRxDcoFailure::DcIq(_),
                                ),
                                Err(PhyFault::EstimatorReady),
                            ) => true,
                            _ => false,
                        },
                    );
                }
            }
        }
    }
}

/// The RX DC offset's control held cleared: its end on the success arm.
mod control_cleared {
    use super::*;
    use crate::rx::dc_offset::ControlCleared;

    /// A restore the slot refuses at the level's end is the end's fault,
    /// by its own variant, and the record keeps the site.
    #[test]
    fn a_restore_the_slot_refuses_is_the_level_s_fault() {
        let mut log = JournalLog::new(estimator(EstimatorReady::After(0), 0));
        let (result, record) = on(&mut log, |_, registers, record| {
            let mut level = ControlCleared::open(registers, record, WaitSite::RxDcOffset)
                .expect("the slot is free");
            let (inner, _) = level.parts();
            // A restore beside the level's empties the slot under it.
            oer_chips_esp32s31_hal::radio::phy::rx_dco::restore_control(inner)
                .expect("the slot holds the capture");
            level.end()
        });
        assert_eq!(result, Err(PhyFault::RestoreSlot));
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::RxDcOffset,
                transaction: Transaction::RestoreSlot,
            })
        );
    }

    /// The level's end on the success arm restores the field: the slot
    /// is free again for a new level.
    #[test]
    fn the_level_s_end_restores_the_field() {
        let mut log = JournalLog::new(estimator(EstimatorReady::After(0), 0));
        let (result, record) = on(&mut log, |_, registers, record| {
            ControlCleared::open(registers, record, WaitSite::RxDcOffset)
                .expect("the slot is free")
                .end()?;
            ControlCleared::open(registers, record, WaitSite::RxDcOffset)?.end()
        });
        assert_eq!(result, Ok(()));
        assert_eq!(record, PhyRecord::Clean);
    }
}

mod rx_saturation {
    use super::*;
    use crate::rx::saturation::today::{
        PhyRxSaturationAction, PhyRxSaturationExternalBinding, PhyRxSaturationOutcome,
        PhyRxSaturationTransition,
    };

    /// Today's RX saturation, to its end, as today's port drove it.
    fn today(
        counter: &Ticking,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        parameter_002: u8,
        record: &mut PhyRecord,
    ) -> PhyRxSaturationOutcome {
        let mut machine = PhyRxSaturationTransition::new(parameter_002);
        loop {
            let action = machine.action();
            if let PhyRxSaturationAction::Complete(outcome) = action {
                return outcome;
            }
            let completion = match PhyRxSaturationExternalBinding::lower(action)
                .expect("a pending action lowers")
            {
                PhyRxSaturationExternalBinding::Mmio(binding) => binding.execute_target(registers),
                PhyRxSaturationExternalBinding::Pbus(binding) => {
                    crate::analog::pbus::force_for_parent(
                        counter,
                        registers,
                        binding,
                        record,
                        WaitSite::RxSaturation,
                    )
                }
                PhyRxSaturationExternalBinding::Timer(binding) => binding.into_completion(),
                PhyRxSaturationExternalBinding::Sample(binding) => {
                    binding.execute_target(registers)
                }
            };
            machine
                .advance(completion)
                .expect("today's machine takes its completion");
        }
    }

    /// A measured saturation is today's; a force test that ran out ends
    /// both, and today's work mode without its pulse is the procedure's
    /// take-down.
    #[test]
    fn the_rx_saturation_is_today_s() {
        let pbus = [
            PbusAnswers::Idle(HostIdle::AtFirstRead),
            PbusAnswers::StuckFrom(0),
            PbusAnswers::StuckFrom(5),
            PbusAnswers::StuckFrom(10),
        ];
        for rest in pbus {
            for active in [0, 1, 42, 100, 200] {
                for parameter_002 in [0, 0x5a] {
                    compare(
                        EstimatorAnswers {
                            rest,
                            ..estimator(EstimatorReady::Never, active)
                        },
                        |counter, registers, record| {
                            today(counter, registers, parameter_002, record)
                        },
                        |counter, registers, record| {
                            crate::rx::saturation::rx_saturation::<RomShortDelay, _>(
                                counter,
                                registers,
                                parameter_002,
                                record,
                                WaitSite::RxSaturation,
                            )
                        },
                        |old, new| match (old, new) {
                            (
                                PhyRxSaturationOutcome::Measured {
                                    saturated_samples, ..
                                },
                                Ok(new),
                            ) => *saturated_samples == new.saturated_samples,
                            (PhyRxSaturationOutcome::PbusTimedOut(_), Err(PhyFault::Pbus)) => true,
                            _ => false,
                        },
                    );
                }
            }
        }
    }
}

mod signal_power {
    use super::*;
    use crate::rx::signal_power::today::{
        PhySignalPowerAction, PhySignalPowerClock, PhySignalPowerCompletion, PhySignalPowerRequest,
        PhySignalPowerTransition,
    };

    /// One action of today's signal power, as today's cold lowering
    /// completed it: a delay at once, a readiness poll one read.
    pub(super) fn today_step(
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
        action: PhySignalPowerAction,
    ) -> PhySignalPowerCompletion {
        use crate::calibration::estimator::{
            configure_target, sample_readiness_target, set_enable_target,
        };
        use oer_chips_esp32s31_hal::radio::phy::{iq_estimator, pbus};
        match action {
            PhySignalPowerAction::ConfigureClock {
                request,
                clock,
                state,
            } => {
                match clock {
                    PhySignalPowerClock::Tx => pbus::configure_tx_clock(registers, state),
                    PhySignalPowerClock::Rx => pbus::configure_rx_clock(registers, state),
                }
                PhySignalPowerCompletion::ClockConfigured {
                    request,
                    clock,
                    state,
                }
            }
            PhySignalPowerAction::SetEstimatorEnable { request, enable } => {
                set_enable_target(registers, enable);
                PhySignalPowerCompletion::EstimatorEnableSet { request, enable }
            }
            PhySignalPowerAction::DelayMicros {
                request,
                phase,
                micros,
            } => PhySignalPowerCompletion::DelayElapsed {
                request,
                phase,
                micros,
            },
            PhySignalPowerAction::ConfigureEstimator { request, control } => {
                configure_target(registers, control);
                PhySignalPowerCompletion::EstimatorConfigured { request, control }
            }
            PhySignalPowerAction::AwaitReadinessEdge {
                request,
                readiness_samples,
                ..
            } => {
                if readiness_samples >= crate::HARDWARE_EDGE_LIMIT {
                    PhySignalPowerCompletion::ReadinessTimedOut(request)
                } else {
                    PhySignalPowerCompletion::ReadinessObserved {
                        request,
                        snapshot: sample_readiness_target(registers),
                    }
                }
            }
            PhySignalPowerAction::ReadAccumulators(request) => {
                let words = iq_estimator::read_signal_power(registers);
                PhySignalPowerCompletion::AccumulatorsRead {
                    request,
                    snapshot: crate::rx::signal_power::PhySignalPowerAccumulatorSnapshot {
                        sum_i: words.sum_i,
                        difference_i: words.difference_i,
                        difference_q: words.difference_q,
                        sum_q: words.sum_q,
                    },
                }
            }
            PhySignalPowerAction::Complete(_) | PhySignalPowerAction::Failed(_) => {
                panic!("an ended measurement has no step")
            }
        }
    }

    /// Today's signal power, to its end.
    fn today(
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
        shift: u8,
    ) -> PhySignalPowerAction {
        let mut machine = PhySignalPowerTransition::new(PhySignalPowerRequest {
            measurement: 0,
            shift,
        });
        loop {
            let action = machine.action();
            if matches!(
                action,
                PhySignalPowerAction::Complete(_) | PhySignalPowerAction::Failed(_)
            ) {
                return action;
            }
            let completion = today_step(registers, action);
            machine
                .advance(completion)
                .expect("today's machine takes its completion");
        }
    }

    #[test]
    fn the_signal_power_is_today_s() {
        for ready in readiness() {
            for shift in [2, 12, 33] {
                compare(
                    estimator(ready, 0),
                    |_, registers, _| today(registers, shift),
                    |counter, registers, record| {
                        crate::rx::signal_power::signal_power::<RomShortDelay, _>(
                            counter,
                            registers,
                            shift,
                            record,
                            WaitSite::CrystalDuty,
                        )
                    },
                    |old, new| match (old, new) {
                        (PhySignalPowerAction::Complete(old), Ok(new)) => old.value == *new,
                        (PhySignalPowerAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                        _ => false,
                    },
                );
            }
        }
    }
}

mod crystal_duty {
    use super::*;
    use crate::analog::crystal_duty::{
        XtalDutyCalibrationParameters,
        today::{
            XtalDutyCalibrationAction, XtalDutyCalibrationCompletion,
            XtalDutyCalibrationTransition, XtalDutyPassAction, XtalDutyPassCompletion,
            XtalDutyPrepareAction, XtalDutyPrepareCompletion, XtalDutyRestoreAction,
            XtalDutyRestoreCompletion, XtalDutySearchAction, XtalDutySearchCompletion,
        },
    };
    use crate::calibration::cold::{
        PhyColdI2cAction, PhyColdI2cError, PhyColdI2cOutcome, PhyColdI2cRequest,
        PhyColdI2cTransaction,
    };
    use oer_chips_esp32s31_hal::radio::phy::{
        agc, pbus,
        registers::journal::{AnalogCommand, ReadyAtOnce},
    };
    use oer_chips_esp32s31_hal::system::owner::SharedPhyContext;

    /// One analog-I2C transaction as today's cold port ran it: a start
    /// refused busy tried again, a completion observed again until done.
    fn i2c(registers: &mut impl SharedPhyContext, request: PhyColdI2cRequest) -> PhyColdI2cOutcome {
        let mut transaction = PhyColdI2cTransaction::new(request);
        for _ in 0..crate::HARDWARE_EDGE_LIMIT {
            match transaction.action() {
                PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                    match transaction.start_target(registers) {
                        Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                        Err(error) => panic!("today's transaction refused: {error:?}"),
                    }
                }
                PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                    transaction
                        .observe_target_edge(registers)
                        .expect("today's completion is observed");
                }
                PhyColdI2cAction::Complete(outcome) => return outcome,
            }
        }
        panic!("the host answers within today's limit")
    }

    fn prepare(
        counter: &Ticking,
        registers: &mut impl SharedPhyContext,
        action: XtalDutyPrepareAction,
        record: &mut PhyRecord,
    ) -> XtalDutyPrepareCompletion {
        use XtalDutyPrepareAction as A;
        use XtalDutyPrepareCompletion as C;
        match action {
            A::Rfpll(request) => C::Rfpll(crate::analog::rfpll::set_frequency::<RomShortDelay, _>(
                counter,
                registers,
                request,
                record,
                WaitSite::CrystalDutyFrequency,
            )),
            A::ConfigureCalibrationTone {
                enabled,
                selector,
                step,
            } => {
                crate::hardware::configure_phy_calibration_tone(registers, enabled, selector, step);
                C::CalibrationToneConfigured {
                    enabled,
                    selector,
                    step,
                }
            }
            A::ConfigureRxClock { state } => {
                pbus::configure_rx_clock(registers, state);
                C::RxClockConfigured { state }
            }
            A::ConfigureTxClock { state } => {
                pbus::configure_tx_clock(registers, state);
                C::TxClockConfigured { state }
            }
            A::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(registers));
                C::PbusDebugModeConfigured
            }
            A::ForcePbus(command) => {
                match crate::analog::pbus::force(
                    counter,
                    registers,
                    command,
                    record,
                    WaitSite::ColdForceTest,
                ) {
                    Ok(()) => C::PbusForceCompleted(command),
                    Err(_) => C::PbusForceTimedOut(command),
                }
            }
            A::PrepareRxDcoControlRestore => {
                oer_chips_esp32s31_hal::radio::phy::rx_dco::prepare_control_restore(registers)
                    .expect("the slot is free");
                C::RxDcoControlRestorePrepared
            }
            A::RxDco(action) => C::RxDco(super::rx_dc_offset::today_step(
                counter,
                registers,
                action,
                record,
                WaitSite::ColdForceTest,
            )),
            A::RestoreRxDcoControl => {
                oer_chips_esp32s31_hal::radio::phy::rx_dco::restore_control(registers)
                    .expect("the slot holds the capture");
                C::RxDcoControlRestored
            }
            A::Complete(_) | A::Failed(_) => panic!("an ended set-up has no step"),
        }
    }

    fn search(
        registers: &mut impl SharedPhyContext,
        action: XtalDutySearchAction,
    ) -> XtalDutySearchCompletion {
        match action {
            XtalDutySearchAction::WriteCandidate { address, candidate } => {
                i2c(registers, PhyColdI2cRequest::write_byte(address, candidate));
                XtalDutySearchCompletion::CandidateWritten { address, candidate }
            }
            XtalDutySearchAction::DelayMicros { candidate, .. } => {
                XtalDutySearchCompletion::DelayElapsed { candidate }
            }
            XtalDutySearchAction::SignalPower(action) => XtalDutySearchCompletion::SignalPower(
                super::signal_power::today_step(registers, action),
            ),
            XtalDutySearchAction::Complete(_) | XtalDutySearchAction::Failed(_) => {
                panic!("an ended search has no step")
            }
        }
    }

    fn restore(
        counter: &Ticking,
        registers: &mut impl SharedPhyContext,
        action: XtalDutyRestoreAction,
        record: &mut PhyRecord,
    ) -> XtalDutyRestoreCompletion {
        use XtalDutyRestoreAction as A;
        use XtalDutyRestoreCompletion as C;
        match action {
            A::ConfigureCalibrationTone {
                enabled,
                selector,
                step,
            } => {
                crate::hardware::configure_phy_calibration_tone(registers, enabled, selector, step);
                C::CalibrationToneConfigured {
                    enabled,
                    selector,
                    step,
                }
            }
            A::ConfigureRxClock { state } => {
                pbus::configure_rx_clock(registers, state);
                C::RxClockConfigured { state }
            }
            A::ConfigureTxClock { state } => {
                pbus::configure_tx_clock(registers, state);
                C::TxClockConfigured { state }
            }
            A::ForcePbus(command) => {
                match crate::analog::pbus::force(
                    counter,
                    registers,
                    command,
                    record,
                    WaitSite::ColdForceTest,
                ) {
                    Ok(()) => C::PbusForceCompleted(command),
                    Err(_) => C::PbusForceTimedOut(command),
                }
            }
            A::ConfigurePbusWorkMode => C::PbusWorkModeConfigured {
                settle_required: oer_chips_family_radio_phy::pbus::configure_work_mode(
                    &mut pbus::port(registers),
                ),
            },
            A::DelayMicros(micros) => C::DelayElapsed { micros },
            A::ConfigurePbusWorkModePulse => {
                agc::configure_pbus_work_mode_pulse(registers);
                C::PbusWorkModePulseConfigured
            }
            A::ClearPbusWorkModePulse => {
                agc::clear_pbus_work_mode_pulse(registers);
                C::PbusWorkModePulseCleared
            }
            A::Complete | A::Failed(_) => panic!("an ended take-down has no step"),
        }
    }

    fn pass(
        counter: &Ticking,
        registers: &mut impl SharedPhyContext,
        action: XtalDutyPassAction,
        record: &mut PhyRecord,
    ) -> XtalDutyPassCompletion {
        match action {
            XtalDutyPassAction::WriteMasked { value } => {
                i2c(registers, PhyColdI2cRequest::write_field(value));
                XtalDutyPassCompletion::MaskedWrite {
                    field: value.field(),
                }
            }
            XtalDutyPassAction::WriteByte { address, value } => {
                i2c(registers, PhyColdI2cRequest::write_byte(address, value));
                XtalDutyPassCompletion::ByteWrite { address }
            }
            XtalDutyPassAction::Prepare(action) => {
                XtalDutyPassCompletion::Prepare(prepare(counter, registers, action, record))
            }
            XtalDutyPassAction::Search(action) => {
                XtalDutyPassCompletion::Search(search(registers, action))
            }
            XtalDutyPassAction::Restore(action) => {
                XtalDutyPassCompletion::Restore(restore(counter, registers, action, record))
            }
            XtalDutyPassAction::Complete(_) | XtalDutyPassAction::Failed(_) => {
                panic!("an ended pass has no step")
            }
        }
    }

    /// Today's crystal duty, to its end, as today's cold port drove it.
    fn today(
        counter: &Ticking,
        registers: &mut impl SharedPhyContext,
        parameter: XtalDutyCalibrationParameters,
        record: &mut PhyRecord,
    ) -> XtalDutyCalibrationAction {
        let mut machine = XtalDutyCalibrationTransition::new(parameter);
        loop {
            let action = machine.action();
            let completion = match action {
                XtalDutyCalibrationAction::Complete(_) | XtalDutyCalibrationAction::Failed(_) => {
                    return action;
                }
                XtalDutyCalibrationAction::ReadInitialDuty { field } => {
                    let PhyColdI2cOutcome::Read { value, .. } =
                        i2c(registers, PhyColdI2cRequest::read_field(field))
                    else {
                        panic!("a read ends in its byte");
                    };
                    XtalDutyCalibrationCompletion::InitialDutyRead { field, value }
                }
                XtalDutyCalibrationAction::DisableCalibrationPath { value } => {
                    i2c(registers, PhyColdI2cRequest::write_field(value));
                    XtalDutyCalibrationCompletion::CalibrationPathDisabled {
                        field: value.field(),
                    }
                }
                XtalDutyCalibrationAction::Pass(action) => {
                    XtalDutyCalibrationCompletion::Pass(pass(counter, registers, action, record))
                }
            };
            machine
                .advance(completion)
                .expect("today's machine takes its completion");
        }
    }

    /// The signal's power by measurement: constant, or in pairs of 1 and
    /// 1 600 in turn, so that every sample and every repeat of a candidate
    /// lies outside its bounds. At shift 12 a power is the square of the
    /// sum of I over 1 024.
    #[derive(Clone, Copy, Debug)]
    enum Signal {
        Flat,
        Alternating,
    }

    fn answers(
        initial: u8,
        ready: EstimatorReady,
        signal: Signal,
    ) -> EstimatorAnswers<ReadyAtOnce<impl Fn(crate::analog::i2c::Address) -> Option<u8> + Copy>>
    {
        EstimatorAnswers {
            ready,
            active: 0,
            dc: [0x1234, -0x0567, 0x0089_abcd],
            signal: match signal {
                Signal::Flat => SignalWords::Constant([7 << 10, 0, 0, 0]),
                Signal::Alternating => {
                    SignalWords::InPairs([1 << 10, 0, 0, 0], [40 << 10, 0, 0, 0])
                }
            },
            rest: ReadyAtOnce::new(move |_| Some(initial)),
        }
    }

    const PARAMETER: XtalDutyCalibrationParameters = XtalDutyCalibrationParameters {
        restore_duty: 0x21,
        rf_frequency_offset_base: 0x31,
        pbus_rx_path_value: 0x42,
    };

    #[test]
    fn the_crystal_duty_is_today_s() {
        // The initial duty's byte puts the first candidate in each of its
        // three ranges.
        for initial in [0x05, 0x1e, 0x3c] {
            for signal in [Signal::Flat, Signal::Alternating] {
                for ready in [EstimatorReady::After(0), EstimatorReady::After(2)] {
                    compare(
                        answers(initial, ready, signal),
                        |counter, registers, record| today(counter, registers, PARAMETER, record),
                        |counter, registers, record| {
                            crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                                counter,
                                registers,
                                PARAMETER,
                                record,
                                WaitSite::CrystalDuty,
                            )
                        },
                        |old, new| match (old, new) {
                            (XtalDutyCalibrationAction::Complete(old), Ok(new)) => old == new,
                            _ => false,
                        },
                    );
                }
            }
        }
    }

    /// The writes of the candidate's byte and the measurements of a run.
    fn counts(accesses: &[oer_portable_mmio::journal::Access]) -> (usize, usize) {
        let duty = analog_i2c_duty();
        let writes = AnalogCommand::of(accesses)
            .into_iter()
            .filter(|command| command.address == duty && command.written.is_some())
            .count();
        (writes, EstimatorReads::of(accesses).measurements)
    }

    fn analog_i2c_duty() -> crate::analog::i2c::Address {
        crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS
    }

    /// The bound counts what the longest run does: in each pass 24
    /// candidates, each with twelve measurements when every sample and
    /// every repeat lies outside its bounds; and that run spins within it.
    #[test]
    fn the_crystal_duty_spins_within_its_bound() {
        let mut log = JournalLog::new(answers(0x1e, EstimatorReady::After(0), Signal::Alternating));
        let (result, _) = on(&mut log, |counter, registers, record| {
            let result = crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                counter,
                registers,
                PARAMETER,
                record,
                WaitSite::CrystalDuty,
            );
            (result, counter.micros.get())
        });
        let (outcome, micros) = result;
        assert!(outcome.is_ok(), "{outcome:?}");
        let (writes, measurements) = counts(&log.accesses());
        // The initial duty, 24 candidates and the restored duty, each pass.
        assert_eq!(writes, 2 * (1 + 24 + 1));
        assert_eq!(measurements, 2 * 24 * 12);
        assert_eq!(
            measurements as u64 / 2,
            24 * crate::analog::crystal_duty::CANDIDATE_MEASUREMENTS
        );
        assert!(
            micros <= crate::analog::crystal_duty::CRYSTAL_DUTY_BOUND.as_micros(),
            "{micros} µs"
        );
    }

    /// The take-down on the success arm: the first of its force tests
    /// that runs out is the crystal duty's fault, by its own variant, and
    /// every write after it runs: the two force tests left and the work
    /// mode.
    #[test]
    fn a_force_test_that_runs_out_in_the_take_down_is_the_crystal_duty_s_fault() {
        let whole = || answers(0x1e, EstimatorReady::After(0), Signal::Flat);
        fn run<A: Answers>(
            counter: &Ticking,
            registers: &mut Hardware<'_, '_, A>,
            record: &mut PhyRecord,
        ) -> Result<(), PhyFault> {
            crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                counter,
                registers,
                PARAMETER,
                record,
                WaitSite::CrystalDuty,
            )
            .map(|_| ())
        }
        let mut log = JournalLog::new(whole());
        let (result, record) = on(&mut log, run);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(record, PhyRecord::Clean);
        let commands = PbusEnd::of(&log.accesses()).commands;
        // The last pass's take-down is the run's last three force tests.
        let whole = whole();
        let mut log = JournalLog::new(EstimatorAnswers {
            ready: whole.ready,
            active: whole.active,
            dc: whole.dc,
            signal: whole.signal,
            rest: PbusOver {
                pbus: PbusAnswers::StuckFrom(commands - 3),
                rest: whole.rest,
            },
        });
        let (result, record) = on(&mut log, run);
        assert_eq!(result, Err(PhyFault::Pbus));
        assert_eq!(record.count(), 3, "each force test that ran out");
        assert!(matches!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::CrystalDuty,
                transaction: Transaction::Pbus(_),
            })
        ));
        let end = PbusEnd::of(&log.accesses());
        // The work mode's clear of the debug mode rewrites the command word
        // whole, and the last force test that ran out left its transaction
        // bit set there: one write more that sets it.
        assert_eq!(end.commands, commands + 1);
        assert_eq!(end.work_mode_after_last_command, Some(true));
    }
}

mod bounds {
    use super::*;
    use crate::{
        analog::{pbus::FORCE_TEST_BOUND, rfpll::journal_tests::SAMPLE_PAST},
        calibration::estimator::{
            DC_IQ_BOUND, ENABLE_SETTLE_MICROS, READINESS_HOLD_MICROS, READINESS_SAMPLES,
        },
    };
    use oer_portable_mmio::journal::Access;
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
        run: impl FnOnce(&Ticking, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
    ) -> (T, Vec<Access>, u64) {
        let mut log = JournalLog::new(answers);
        let ((result, micros), _) = on(&mut log, |counter, registers, record| {
            let result = run(counter, registers, record);
            (result, counter.micros.get())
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
    /// attempt spins within it, and a force test that never ends ends it.
    #[test]
    fn the_rx_saturation_spins_within_its_bound() {
        let attempts =
            u32::try_from(crate::executor::wait::poll::OBSERVATION_MICROS).expect("a small count");
        let longest = EstimatorAnswers {
            rest: PbusAnswers::Idle(HostIdle::AfterEachCommand(attempts - 1)),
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

    /// The RX DC offset's bound is its set-up's four force tests and, for
    /// each of its twelve rounds, two force tests, the settle and an
    /// estimate at its bound. A run that never converges, every force test
    /// at its longest, makes those counts and spins within the bound with
    /// its estimates ready at once.
    #[test]
    fn the_rx_dc_offset_spins_within_its_bound() {
        let attempts =
            u32::try_from(crate::executor::wait::poll::OBSERVATION_MICROS).expect("a small count");
        // An offset far outside every threshold: no round converges.
        let longest = EstimatorAnswers {
            rest: PbusAnswers::Idle(HostIdle::AfterEachCommand(attempts - 1)),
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
