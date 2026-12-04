//! The IQ calibrations' procedures against today's machines on the journal
//! of register accesses, both ways: the TX IQ's linear and mismatch
//! powers, its cover, its loopback, its calibration in both forms and its
//! root; the RX IQ's two estimates, its adjusted TX coefficient, its
//! cover, its RF calibration, its data, its gain search and its root.
//! Today's machines are driven as today's port completed them (its leaf
//! completer over a timer whose waits end at once); each comparison runs
//! both over the same answers and finds the same accesses and the same
//! outcome.
//!
//! One access differs by design (`research/589-path-table-2026-12-03.md`,
//! section 11, difference 1): the TX-IQ calibration reads the first tone
//! path's control word before its environment's entry, today's machine
//! after it. The comparisons of the calibration and its root take that
//! read out of both journals, and find that each read the same value and
//! that nothing today wrote the word before it read it.
//!
//! Today's tone conversion polls up to 10 000 reads without a hold, the
//! procedure's 40 reads with a hold between them: the comparisons answer
//! ready within 40 reads.

use oer_chips_esp32s31_hal::{
    radio::{
        domain::PhyHardware,
        phy::{
            i2c::Address,
            registers::journal::{
                EstimatorAnswers, EstimatorReady, HostIdle, JournalPlacement, PbusAnswers,
                PbusOver, RadioMemories, ReadyAfter, ReadyAtOnce, SarAnswers, SignalWords,
                tone_path_0_control, with_hardware,
            },
        },
    },
    types::{PhyClockPair, TxIqMismatchPolarity},
};
use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog, first_difference};
use std::vec::Vec;

use super::{Stepping, run};
use crate::{
    RomShortDelay,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    target_port::TargetCompleter,
    tx::calibration::PhyTxCalibrationParameters,
};

type Hardware<'a, 'b, A> = PhyHardware<'a, JournalPlacement<'b, A>>;
type Completer<'t> = TargetCompleter<'t, RomShortDelay, Stepping>;

/// `run` over the chip's blocks on `log`; the record it left beside its
/// result.
fn on<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        // The TX IQ's temperature read is TSENS's, held from the cold
        // RF-init's acquisition on.
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// What a comparison takes out of both journals before it compares them.
#[derive(Clone, Copy)]
enum Moved {
    /// Nothing: the two journals are compared whole.
    Nothing,
    /// The reads of the first tone path's control word.
    ToneWordReads,
}

/// The reads of the tone word in `accesses`, and `accesses` without them.
fn without_tone_reads(accesses: &[Access]) -> (Vec<u32>, Vec<Access>) {
    let (reads, rest): (Vec<&Access>, Vec<&Access>) = accesses
        .iter()
        .partition(|access| tone_path_0_control(access) == Some(Direction::Read));
    (
        reads.into_iter().map(|access| access.value).collect(),
        rest.into_iter().copied().collect(),
    )
}

/// Run today's machine and the procedure over `answers`: their accesses
/// are the same but for what `moved` names, and each outcome is what
/// `same` accepts. Where the tone word's reads moved, each read the same
/// value, and today's machine wrote the word nowhere before its first
/// read of it.
fn compare<A: Answers + Clone, O, N>(
    answers: A,
    moved: Moved,
    today: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> O,
    procedure: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> N,
    same: impl FnOnce(&O, &N) -> bool,
) where
    O: core::fmt::Debug,
    N: core::fmt::Debug,
{
    let mut old_log = JournalLog::new(answers.clone());
    let old = on(&mut old_log, today).0;
    let mut new_log = JournalLog::new(answers);
    let new = on(&mut new_log, procedure).0;
    let (old_accesses, new_accesses) = (old_log.accesses(), new_log.accesses());
    match moved {
        Moved::Nothing => assert_eq!(
            first_difference(&old_accesses, &new_accesses),
            None,
            "today's machine and the procedure differ"
        ),
        Moved::ToneWordReads => {
            let first_read = old_accesses
                .iter()
                .position(|access| tone_path_0_control(access) == Some(Direction::Read))
                .expect("today's machine reads the tone word");
            assert!(
                !old_accesses[..first_read]
                    .iter()
                    .any(|access| tone_path_0_control(access) == Some(Direction::Write)),
                "today's machine writes the tone word before it reads it"
            );
            let (old_reads, old_rest) = without_tone_reads(&old_accesses);
            let (new_reads, new_rest) = without_tone_reads(&new_accesses);
            assert_eq!(old_reads, new_reads, "the tone word's reads read the same");
            assert_eq!(
                first_difference(&old_rest, &new_rest),
                None,
                "today's machine and the procedure differ"
            );
        }
    }
    assert!(same(&old, &new), "today: {old:?}, procedure: {new:?}");
}

/// Drive today's machine `$machine` to its end, completing each action
/// `$action` by `$complete`; the last action, `Complete` or `Failed`.
macro_rules! today {
    ($machine:expr, $Action:ident, |$action:ident| $complete:expr) => {{
        let mut machine = $machine;
        loop {
            let $action = machine.action();
            if matches!($action, $Action::Complete(..) | $Action::Failed(..)) {
                break $action;
            }
            let completion = $complete;
            machine
                .advance(completion)
                .expect("today's machine takes its completion");
        }
    }};
}

type Rest = PbusOver<ReadyAtOnce<fn(Address) -> Option<u8>>>;

/// No analog register's byte: a read command's own data.
fn no_analog(_: Address) -> Option<u8> {
    None
}

/// The rest of the hardware: PBUS idle at its first read, every analog
/// host idle and the synthesizer ready at once.
fn rest() -> Rest {
    PbusOver {
        pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
        rest: ReadyAtOnce::new(no_analog as fn(Address) -> Option<u8>),
    }
}

const ENVIRONMENT: PhyTxCalibrationParameters = PhyTxCalibrationParameters {
    pbus_tx_path_value: 0x0c,
    pbus_rx_path_value: 0x21,
    dco: [0x101, 0x0ff, 0x102, 0x0fe],
};

const REFERENCE_CODES: [i16; 2] = [0x040, 0x180];

mod transmit {
    use super::*;
    use crate::tx::iq::{
        PhyTxIqCalibrationAction, PhyTxIqCalibrationExternalBinding, PhyTxIqCalibrationRequest,
        PhyTxIqCalibrationTransition, PhyTxIqCalibrationVariant, PhyTxIqCoverAction,
        PhyTxIqCoverExternalBinding, PhyTxIqCoverRequest, PhyTxIqCoverTransition,
        PhyTxIqInitAction, PhyTxIqInitExternalBinding, PhyTxIqInitParameters,
        PhyTxIqInitTransition, PhyTxIqLinearPowerAction, PhyTxIqLinearPowerExternalBinding,
        PhyTxIqLinearPowerRequest, PhyTxIqLinearPowerTransition, PhyTxIqLoopbackAction,
        PhyTxIqLoopbackExternalBinding, PhyTxIqLoopbackTransition, PhyTxIqMisPowerAction,
        PhyTxIqMisPowerExternalBinding, PhyTxIqMisPowerRequest, PhyTxIqMisPowerTransition,
    };

    /// A SAR sample that moves with each conversion.
    fn moving_sample(conversion: u32) -> u16 {
        (0x0f0 + conversion.wrapping_mul(37) % 211) as u16
    }

    /// The answers of the transmit path: the SAR ready as `ready` says.
    fn answers(ready: ReadyAfter) -> SarAnswers<Rest> {
        SarAnswers {
            ready,
            sample: moving_sample,
            rest: rest(),
        }
    }

    /// The readiness answers of a tone conversion's poll each comparison
    /// runs over: at once, after a few reads, at the procedure's last read.
    fn tone_readiness() -> [ReadyAfter; 3] {
        [
            ReadyAfter::After(0),
            ReadyAfter::After(3),
            ReadyAfter::After(u32::from(crate::tx::sar::READY_SAMPLES) - 1),
        ]
    }

    #[test]
    fn the_linear_power_is_today_s() {
        for ready in tone_readiness() {
            for clear_tone_after_ready in [false, true] {
                let request = PhyTxIqLinearPowerRequest {
                    identity: 3,
                    reference_codes: REFERENCE_CODES,
                    clear_tone_after_ready,
                };
                compare(
                    answers(ready),
                    Moved::Nothing,
                    |timer, registers, _| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyTxIqLinearPowerTransition::new(request),
                                PhyTxIqLinearPowerAction,
                                |action| completer
                                    .complete_txiq_linear_power(
                                        PhyTxIqLinearPowerExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        registers,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::tx::iq::tx_iq_linear_power::<RomShortDelay, _>(
                            timer,
                            registers,
                            REFERENCE_CODES,
                            crate::tx::calibration::tone_arm(clear_tone_after_ready),
                            record,
                            WaitSite::TxIq,
                        )
                    },
                    |old, new| matches!((old, new), (PhyTxIqLinearPowerAction::Complete(old), Ok(new)) if old.power == *new),
                );
            }
        }
    }

    fn mismatch(polarity: TxIqMismatchPolarity) -> PhyTxIqMisPowerRequest {
        PhyTxIqMisPowerRequest {
            identity: 5,
            polarity,
            attenuation: 0x2c,
            selector: 0x80,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    #[test]
    fn the_mismatch_power_is_today_s() {
        for ready in tone_readiness() {
            for polarity in [TxIqMismatchPolarity::Normal, TxIqMismatchPolarity::Inverted] {
                let request = mismatch(polarity);
                compare(
                    answers(ready),
                    Moved::Nothing,
                    |timer, registers, _| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyTxIqMisPowerTransition::new(request),
                                PhyTxIqMisPowerAction,
                                |action| completer
                                    .complete_txiq_mis_power(
                                        PhyTxIqMisPowerExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        registers,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::tx::iq::tx_iq_mis_power::<RomShortDelay, _>(
                            timer,
                            registers,
                            request,
                            record,
                            WaitSite::TxIq,
                        )
                    },
                    |old, new| matches!((old, new), (PhyTxIqMisPowerAction::Complete(old), Ok(new)) if old == new),
                );
            }
        }
    }

    #[test]
    fn the_cover_is_today_s() {
        for ready in tone_readiness() {
            let request = PhyTxIqCoverRequest {
                identity: 1,
                attenuation: 0x30,
                selector: 0x80,
                reference_codes: REFERENCE_CODES,
                clear_tone_after_ready: false,
            };
            compare(
                answers(ready),
                Moved::Nothing,
                |timer, registers, _| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyTxIqCoverTransition::new(request),
                            PhyTxIqCoverAction,
                            |action| completer
                                .complete_txiq_cover(
                                    PhyTxIqCoverExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    registers,
                                )
                                .await
                                .expect("today's completer completes")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::tx::iq::tx_iq_cover::<RomShortDelay, _>(
                        timer,
                        registers,
                        request,
                        record,
                        WaitSite::TxIq,
                    )
                },
                |old, new| matches!((old, new), (PhyTxIqCoverAction::Complete(old), Ok(new)) if old == new),
            );
        }
    }

    #[test]
    fn the_loopback_is_today_s() {
        for (enabled, state) in [
            (true, PhyClockPair::Enabled),
            (false, PhyClockPair::Disabled),
        ] {
            compare(
                answers(ReadyAfter::After(0)),
                Moved::Nothing,
                |timer, registers, record| {
                    let completer = Completer::new(timer);
                    run(async {
                        let mut machine = PhyTxIqLoopbackTransition::new(enabled);
                        loop {
                            let action = machine.action();
                            if let PhyTxIqLoopbackAction::Complete { enabled } = action {
                                break enabled;
                            }
                            let completion = completer
                                .complete_txiq_loopback(
                                    PhyTxIqLoopbackExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    &mut (),
                                    registers,
                                    record,
                                )
                                .await
                                .expect("today's completer completes");
                            machine
                                .advance(completion)
                                .expect("today's machine takes its completion");
                        }
                    })
                },
                |timer, registers, record| {
                    crate::tx::iq::tx_iq_loopback(
                        timer,
                        registers,
                        state,
                        record,
                        WaitSite::TxIqField,
                    )
                },
                |old, new| *old == enabled && new.is_ok(),
            );
        }
    }

    fn calibration(variant: PhyTxIqCalibrationVariant) -> PhyTxIqCalibrationRequest {
        PhyTxIqCalibrationRequest {
            identity: 1,
            variant,
            environment: ENVIRONMENT,
            attenuation: 0x40,
            selector: 0x80,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    #[test]
    fn the_calibration_is_today_s_but_for_the_tone_word_s_read() {
        for ready in tone_readiness() {
            for variant in [
                PhyTxIqCalibrationVariant::Initial,
                PhyTxIqCalibrationVariant::Loopback,
            ] {
                let request = calibration(variant);
                compare(
                    answers(ready),
                    Moved::ToneWordReads,
                    |timer, registers, record| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyTxIqCalibrationTransition::new(request),
                                PhyTxIqCalibrationAction,
                                |action| completer
                                    .complete_txiq_calibration(
                                        PhyTxIqCalibrationExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        &mut (),
                                        registers,
                                        record,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::tx::iq::tx_iq_calibration::<RomShortDelay, _, _>(
                            timer, registers, request, record,
                        )
                    },
                    |old, new| matches!((old, new), (PhyTxIqCalibrationAction::Complete(old), Ok(new)) if old == new),
                );
            }
        }
    }

    fn parameters(already_calibrated: bool, channel_6_dcode: [u8; 2]) -> PhyTxIqInitParameters {
        PhyTxIqInitParameters {
            already_calibrated,
            crystal_selector: 0,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode,
            initial_attenuation: 0x50,
            environment: ENVIRONMENT,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    #[test]
    fn the_root_is_today_s_but_for_the_tone_word_s_reads() {
        for (already, dcode) in [
            (false, [0x21, 0x1e]),
            (false, [0, 0x1e]),
            (true, [0x21, 0x1e]),
        ] {
            let parameters = parameters(already, dcode);
            compare(
                answers(ReadyAfter::After(3)),
                if already {
                    Moved::Nothing
                } else {
                    Moved::ToneWordReads
                },
                |timer, registers, record| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyTxIqInitTransition::new(parameters),
                            PhyTxIqInitAction,
                            |action| completer
                                .complete_txiq(
                                    PhyTxIqInitExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    &mut (),
                                    registers,
                                    record,
                                )
                                .await
                                .expect("today's completer completes")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::tx::iq::tx_iq_init::<RomShortDelay, _, _>(
                        timer, registers, parameters, record,
                    )
                },
                |old, new| matches!((old, new), (PhyTxIqInitAction::Complete(old), Ok(new)) if old == new),
            );
        }
    }

    /// A PBUS whose hosts never go idle: every force runs out.
    fn stuck(ready: ReadyAfter) -> SarAnswers<Rest> {
        SarAnswers {
            ready,
            sample: moving_sample,
            rest: PbusOver {
                pbus: PbusAnswers::Idle(HostIdle::Never),
                rest: ReadyAtOnce::new(no_analog as fn(Address) -> Option<u8>),
            },
        }
    }

    #[test]
    fn a_force_that_runs_out_takes_every_level_down_and_answers_its_fault() {
        for variant in [
            PhyTxIqCalibrationVariant::Initial,
            PhyTxIqCalibrationVariant::Loopback,
        ] {
            let mut log = JournalLog::new(stuck(ReadyAfter::After(0)));
            let (result, record) = on(&mut log, |timer, registers, record| {
                crate::tx::iq::tx_iq_calibration::<RomShortDelay, _, _>(
                    timer,
                    registers,
                    calibration(variant),
                    record,
                )
            });
            assert_eq!(result, Err(PhyFault::Pbus), "{variant:?}");
            assert!(matches!(record, PhyRecord::Exhausted { .. }), "{record:?}");
            let accesses = log.accesses();
            // The tone word, read first, is written back after the exit.
            let read = accesses
                .iter()
                .position(|access| tone_path_0_control(access) == Some(Direction::Read))
                .expect("the tone word is read");
            let written_back = accesses
                .iter()
                .rposition(|access| tone_path_0_control(access) == Some(Direction::Write))
                .expect("the tone word is written back");
            assert!(read < written_back);
            assert_eq!(accesses[written_back].value, accesses[read].value);
            // The correction mode ends last: at the tone word's write-back
            // the TX word still holds the calibration's mode (low set,
            // high clear), and its last write sets both again.
            use oer_chips_esp32s31_hal::radio::phy::registers::journal::IqCorrectionModes;
            assert_eq!(
                IqCorrectionModes::of(&accesses[..=written_back]).tx,
                Some(false)
            );
            assert_eq!(IqCorrectionModes::of(&accesses).tx, Some(true));
        }
    }
}

mod receive {
    use super::*;
    use crate::rx::iq::{
        PhyRxIqAdjustedTxAction, PhyRxIqAdjustedTxCompletion, PhyRxIqAdjustedTxParameters,
        PhyRxIqAdjustedTxTransition, PhyRxIqCoverAction, PhyRxIqCoverExternalBinding,
        PhyRxIqCoverRequest, PhyRxIqCoverTransition, PhyRxIqDataAction, PhyRxIqDataExternalBinding,
        PhyRxIqDataRequest, PhyRxIqDataTransition, PhyRxIqEstimatorAction,
        PhyRxIqEstimatorExternalBinding, PhyRxIqEstimatorKind, PhyRxIqEstimatorRequest,
        PhyRxIqEstimatorTransition, PhyRxIqGainAction, PhyRxIqGainExternalBinding,
        PhyRxIqGainParameters, PhyRxIqGainTransition, PhyRxIqInitAction,
        PhyRxIqInitExternalBinding, PhyRxIqInitParameters, PhyRxIqInitTransition,
        PhyRxIqMeasurement, PhyRxIqRfCalibrationAction, PhyRxIqRfCalibrationExternalBinding,
        PhyRxIqRfCalibrationRequest, PhyRxIqRfCalibrationTransition,
    };

    /// The estimator ready as `ready` says, its power accumulator reading
    /// `power` and its signal words `signal`, over the rest.
    fn answers(ready: EstimatorReady, power: i32, signal: SignalWords) -> EstimatorAnswers<Rest> {
        EstimatorAnswers {
            ready,
            active: 2,
            dc: [0x0123, -0x0045, power],
            signal,
            rest: rest(),
        }
    }

    const SIGNAL: SignalWords =
        SignalWords::Constant([0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567]);

    /// Signal words that move between pairs of measurements.
    const MOVING: SignalWords = SignalWords::InPairs(
        [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567],
        [0x0001_0000, 0x0000_4000, -0x0000_2000, 0x0002_0000],
    );

    fn readiness() -> [EstimatorReady; 3] {
        [
            EstimatorReady::After(0),
            EstimatorReady::After(3),
            EstimatorReady::Never,
        ]
    }

    #[test]
    fn both_estimates_are_today_s() {
        for ready in readiness() {
            for kind in [
                PhyRxIqEstimatorKind::TotalPower,
                PhyRxIqEstimatorKind::Mismatch { exponent: 14 },
            ] {
                let request = PhyRxIqEstimatorRequest {
                    identity: 0,
                    control: 0x3ff,
                    kind,
                };
                compare(
                    answers(ready, 0x0123_4567, SIGNAL),
                    Moved::Nothing,
                    |timer, registers, _| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyRxIqEstimatorTransition::new(request),
                                PhyRxIqEstimatorAction,
                                |action| completer
                                    .complete_rxiq_estimator(
                                        PhyRxIqEstimatorExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        registers,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| match kind {
                        PhyRxIqEstimatorKind::TotalPower => {
                            crate::rx::iq::rx_iq_total_power::<RomShortDelay, _>(
                                timer,
                                registers,
                                request.control,
                                record,
                                WaitSite::RxIqGain,
                            )
                            .map(PhyRxIqMeasurement::TotalPower)
                        }
                        PhyRxIqEstimatorKind::Mismatch { exponent } => {
                            crate::rx::iq::rx_iq_mismatch::<RomShortDelay, _>(
                                timer,
                                registers,
                                request.control,
                                exponent,
                                record,
                                WaitSite::RxIqGain,
                            )
                            .map(PhyRxIqMeasurement::Mismatch)
                        }
                    },
                    |old, new| match (old, new) {
                        (PhyRxIqEstimatorAction::Complete(old), Ok(new)) => old.measurement == *new,
                        (PhyRxIqEstimatorAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                        _ => false,
                    },
                );
            }
        }
    }

    const ADJUSTED_TX: PhyRxIqAdjustedTxParameters = PhyRxIqAdjustedTxParameters {
        coefficient: 0x0a35,
        current_channel: 6,
        current_temperature: 31,
        calibration_temperature: 7,
        calibration_dcode: [0x21, 0x1e],
    };

    #[test]
    fn the_adjusted_tx_coefficient_is_today_s() {
        compare(
            answers(EstimatorReady::After(0), 0, SIGNAL),
            Moved::Nothing,
            |timer, registers, _| {
                run(async {
                    let mut machine = PhyRxIqAdjustedTxTransition::new(ADJUSTED_TX);
                    loop {
                        let action = machine.action();
                        let PhyRxIqAdjustedTxAction::ReadI2cMasked { field } = action else {
                            break action;
                        };
                        let value = crate::analog::i2c::read_field(
                            timer,
                            registers,
                            oer_chips_esp32s31_hal::peripherals::analog_bus::routed_field(field)
                                .expect("a host serves the field's block"),
                            &mut PhyRecord::Clean,
                            WaitSite::RxIqGain,
                        )
                        .expect("the host is idle");
                        machine
                            .advance(PhyRxIqAdjustedTxCompletion::I2cMaskedRead { field, value })
                            .expect("today's machine takes its completion");
                    }
                })
            },
            |timer, registers, record| {
                crate::rx::iq::rx_iq_adjusted_tx(
                    timer,
                    registers,
                    ADJUSTED_TX,
                    record,
                    WaitSite::RxIqGain,
                )
            },
            |old, new| matches!((old, new), (PhyRxIqAdjustedTxAction::Complete(old), Ok(new)) if old == new),
        );
    }

    #[test]
    fn the_cover_is_today_s() {
        for ready in readiness() {
            let request = PhyRxIqCoverRequest {
                identity: 2,
                exponent: 14,
            };
            compare(
                answers(ready, 0, MOVING),
                Moved::Nothing,
                |timer, registers, _| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyRxIqCoverTransition::new(request),
                            PhyRxIqCoverAction,
                            |action| completer
                                .complete_rxiq_cover(
                                    PhyRxIqCoverExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    registers,
                                )
                                .await
                                .expect("today's completer completes")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::rx::iq::rx_iq_cover::<RomShortDelay, _>(
                        timer,
                        registers,
                        request,
                        record,
                        WaitSite::RxIqGain,
                    )
                },
                |old, new| match (old, new) {
                    (PhyRxIqCoverAction::Complete(old), Ok(new)) => old == new,
                    (PhyRxIqCoverAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                    _ => false,
                },
            );
        }
    }

    #[test]
    fn the_rf_calibration_is_today_s() {
        for ready in readiness() {
            let request = PhyRxIqRfCalibrationRequest {
                identity: 1,
                selector: 0x80,
                attenuation: 0x30,
                exponent: 14,
            };
            compare(
                answers(ready, 0, MOVING),
                Moved::Nothing,
                |timer, registers, _| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyRxIqRfCalibrationTransition::new(request),
                            PhyRxIqRfCalibrationAction,
                            |action| completer
                                .complete_rxiq_rf_calibration(
                                    PhyRxIqRfCalibrationExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    registers,
                                )
                                .await
                                .expect("today's completer completes")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::rx::iq::rx_iq_rf_calibration::<RomShortDelay, _>(
                        timer,
                        registers,
                        request,
                        record,
                        WaitSite::RxIqGain,
                    )
                },
                |old, new| match (old, new) {
                    (PhyRxIqRfCalibrationAction::Complete(old), Ok(new)) => old == new,
                    (PhyRxIqRfCalibrationAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                    _ => false,
                },
            );
        }
    }

    #[test]
    fn the_data_is_today_s() {
        for signal in [SIGNAL, MOVING] {
            for ready in [
                EstimatorReady::After(0),
                EstimatorReady::For(5),
                EstimatorReady::Never,
            ] {
                let request = PhyRxIqDataRequest {
                    selector: 0x80,
                    attenuation: 0x30,
                };
                compare(
                    answers(ready, 0, signal),
                    Moved::Nothing,
                    |timer, registers, _| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyRxIqDataTransition::new(request),
                                PhyRxIqDataAction,
                                |action| completer
                                    .complete_rxiq_data(
                                        PhyRxIqDataExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        registers,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::rx::iq::rx_iq_data::<RomShortDelay, _>(
                            timer,
                            registers,
                            request,
                            record,
                            WaitSite::RxIqGain,
                        )
                    },
                    |old, new| match (old, new) {
                        (PhyRxIqDataAction::Complete(old), Ok(new)) => old == new,
                        (PhyRxIqDataAction::Failed(_), Err(PhyFault::EstimatorReady)) => true,
                        _ => false,
                    },
                );
            }
        }
    }

    /// Total powers (the power accumulator, before its `>> 7`) inside the
    /// data's window, above it and below it.
    const POWERS: [i32; 3] = [0x0010_0000, 0x0200_0000, 0x0000_1000];

    #[test]
    fn the_gain_search_is_today_s() {
        for power in POWERS {
            for dcode in [[0x21, 0x1e], [0x21, 0]] {
                let parameters = PhyRxIqGainParameters {
                    pbus_rx_path_value: 0x21,
                    channel_6_dcode: dcode,
                    adjusted_tx: ADJUSTED_TX,
                };
                compare(
                    answers(EstimatorReady::After(2), power, MOVING),
                    Moved::Nothing,
                    |timer, registers, record| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyRxIqGainTransition::new(parameters),
                                PhyRxIqGainAction,
                                |action| completer
                                    .complete_rxiq_gain(
                                        PhyRxIqGainExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        &mut (),
                                        registers,
                                        record,
                                    )
                                    .await
                                    .expect("today's completer completes")
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::rx::iq::rx_iq_gain::<RomShortDelay, _>(
                            timer, registers, parameters, record,
                        )
                    },
                    |old, new| matches!((old, new), (PhyRxIqGainAction::Complete(old), Ok(new)) if old == new),
                );
            }
        }
    }

    fn parameters() -> PhyRxIqInitParameters {
        PhyRxIqInitParameters {
            crystal_selector: 0,
            pbus_rx_path_value: 0x21,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode: [0x21, 0x1e],
            adjusted_tx: ADJUSTED_TX,
            coefficients: [0x1234, 0x0567, 0x3f7f, 0x2001],
        }
    }

    #[test]
    fn the_root_is_today_s() {
        for power in POWERS {
            compare(
                answers(EstimatorReady::After(2), power, MOVING),
                Moved::Nothing,
                |timer, registers, record| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyRxIqInitTransition::new(parameters()),
                            PhyRxIqInitAction,
                            |action| completer
                                .complete_rxiq(
                                    PhyRxIqInitExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    &mut (),
                                    registers,
                                    record,
                                )
                                .await
                                .expect("today's completer completes")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::rx::iq::rx_iq_init::<RomShortDelay, _, _>(
                        timer,
                        registers,
                        parameters(),
                        record,
                    )
                },
                |old, new| matches!((old, new), (PhyRxIqInitAction::Complete(old), Ok(new)) if old == new),
            );
        }
    }

    #[test]
    fn an_estimate_that_never_ends_takes_the_root_down_as_today() {
        compare(
            answers(EstimatorReady::Never, 0x0010_0000, MOVING),
            Moved::Nothing,
            |timer, registers, record| {
                let completer = Completer::new(timer);
                run(async {
                    today!(
                        PhyRxIqInitTransition::new(parameters()),
                        PhyRxIqInitAction,
                        |action| completer
                            .complete_rxiq(
                                PhyRxIqInitExternalBinding::lower(action)
                                    .expect("a pending action lowers"),
                                &mut (),
                                registers,
                                record,
                            )
                            .await
                            .expect("today's completer completes")
                    )
                })
            },
            |timer, registers, record| {
                crate::rx::iq::rx_iq_init::<RomShortDelay, _, _>(
                    timer,
                    registers,
                    parameters(),
                    record,
                )
            },
            |old, new| {
                matches!(
                    (old, new),
                    (PhyRxIqInitAction::Failed(_), Err(PhyFault::EstimatorReady))
                )
            },
        );
    }
}

/// Each procedure's declared longest run against a run that spins long:
/// every conversion and estimate ready at its poll's last read, every
/// force test idle at its window's last attempt, every search taking its
/// most passes.
mod bounds {
    use super::*;
    use core::cell::Cell;

    /// A counter a microsecond a sample that counts the settles it is
    /// asked for: each settle, hold and poll asks its limit once and takes
    /// at most one sample past it, so its run less that count is at most
    /// the sum of their limits.
    #[derive(Default)]
    struct Counting {
        micros: Cell<u64>,
        settles: Cell<u64>,
    }

    impl oer_portable_settle::SettleCounter for Counting {
        fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
            self.settles.set(self.settles.get() + 1);
            limit.micros()
        }
        fn sample(&self) -> u32 {
            let micros = self.micros.get().wrapping_add(1);
            self.micros.set(micros);
            crate::executor::test_clock::sample_at(oer_portable_time::Instant::from_micros(micros))
        }
    }

    impl crate::executor::wait::WaitTally for Counting {
        const COUNTS: bool = false;
        fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
        fn polled(
            &self,
            _kind: crate::executor::wait::Polled,
            _reads: u32,
            _ready: bool,
            _taken: u64,
        ) {
        }
    }

    /// `run` over the chip's blocks answering `answers`: its result and
    /// its spun microseconds, each settle's sample past its limit taken
    /// off.
    fn spun<A: Answers, T>(
        answers: A,
        run: impl FnOnce(&Counting, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
    ) -> (T, u64) {
        let mut log = JournalLog::new(answers);
        let memories = RadioMemories::new(&mut log, 0);
        let counter = Counting::default();
        let mut record = PhyRecord::Clean;
        let result = with_hardware(&log, memories, |hardware| {
            oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
                .expect("TSENS is idle");
            run(&counter, hardware, &mut record)
        })
        .expect("each memory holds its block's window");
        let micros = counter.micros.get() - counter.settles.get();
        (result, micros)
    }

    /// The rest of the hardware with each force test idle at its window's
    /// last attempt.
    fn slow_rest() -> Rest {
        let attempts =
            u32::try_from(crate::executor::wait::poll::OBSERVATION_MICROS).expect("a small count");
        PbusOver {
            pbus: PbusAnswers::Idle(HostIdle::AfterEachCommand(attempts - 1)),
            rest: ReadyAtOnce::new(no_analog as fn(Address) -> Option<u8>),
        }
    }

    /// Conversions ready at their poll's last read, their samples at zero.
    fn slow_transmit() -> SarAnswers<Rest> {
        SarAnswers {
            ready: ReadyAfter::After(u32::from(crate::tx::sar::READY_SAMPLES) - 1),
            sample: |_| 0,
            rest: slow_rest(),
        }
    }

    /// Estimates ready at their poll's last read, the power above the
    /// data's window and the signal moving, so the search takes both its
    /// passes and the data its four attempts.
    fn slow_receive() -> EstimatorAnswers<Rest> {
        EstimatorAnswers {
            ready: EstimatorReady::After(crate::calibration::estimator::READINESS_SAMPLES - 1),
            active: 0,
            dc: [0, 0, 0x0200_0000],
            signal: SignalWords::InPairs(
                [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567],
                [0x0001_0000, 0x0000_4000, -0x0000_2000, 0x0002_0000],
            ),
            rest: slow_rest(),
        }
    }

    fn calibration(
        variant: crate::tx::iq::PhyTxIqCalibrationVariant,
    ) -> crate::tx::iq::PhyTxIqCalibrationRequest {
        crate::tx::iq::PhyTxIqCalibrationRequest {
            identity: 0,
            variant,
            environment: ENVIRONMENT,
            attenuation: 0x40,
            selector: 0x80,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    #[test]
    fn the_tx_iq_s_procedures_spin_within_their_bounds() {
        use crate::tx::iq::*;
        let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
            tx_iq_linear_power::<RomShortDelay, _>(
                counter,
                registers,
                REFERENCE_CODES,
                crate::tx::calibration::tone_arm(true),
                record,
                WaitSite::TxIq,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_LINEAR_POWER_BOUND.as_micros(), "{micros}");
        let mismatch = PhyTxIqMisPowerRequest {
            identity: 0,
            polarity: TxIqMismatchPolarity::Normal,
            attenuation: 0x30,
            selector: 0x80,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
            tx_iq_mis_power::<RomShortDelay, _>(
                counter,
                registers,
                mismatch,
                record,
                WaitSite::TxIq,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_MIS_POWER_BOUND.as_micros(), "{micros}");
        let cover = PhyTxIqCoverRequest {
            identity: 0,
            attenuation: 0x30,
            selector: 0x80,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
            tx_iq_cover::<RomShortDelay, _>(counter, registers, cover, record, WaitSite::TxIq)
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_COVER_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
            tx_iq_loopback(
                counter,
                registers,
                PhyClockPair::Enabled,
                record,
                WaitSite::TxIqField,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_LOOPBACK_BOUND.as_micros(), "{micros}");
        for variant in [
            PhyTxIqCalibrationVariant::Initial,
            PhyTxIqCalibrationVariant::Loopback,
        ] {
            let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
                tx_iq_calibration::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    calibration(variant),
                    record,
                )
            });
            assert!(result.is_ok(), "{variant:?}");
            assert!(
                micros <= TX_IQ_CALIBRATION_BOUND.as_micros(),
                "{variant:?}: {micros}"
            );
        }
        let parameters = PhyTxIqInitParameters {
            already_calibrated: false,
            crystal_selector: 0,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode: [0x21, 0x1e],
            initial_attenuation: 0x50,
            environment: ENVIRONMENT,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(slow_transmit(), |counter, registers, record| {
            tx_iq_init::<RomShortDelay, _, _>(counter, registers, parameters, record)
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_INIT_BOUND.as_micros(), "{micros}");
    }

    #[test]
    fn the_rx_iq_s_procedures_spin_within_their_bounds() {
        use crate::rx::iq::*;
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_total_power::<RomShortDelay, _>(
                counter,
                registers,
                0x3ff,
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_ESTIMATE_BOUND.as_micros(), "{micros}");
        let adjusted = PhyRxIqAdjustedTxParameters {
            coefficient: 0x0a35,
            current_channel: 6,
            current_temperature: 31,
            calibration_temperature: 7,
            calibration_dcode: [0x21, 0x1e],
        };
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_adjusted_tx(counter, registers, adjusted, record, WaitSite::RxIqGain)
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_ADJUSTED_TX_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_cover::<RomShortDelay, _>(
                counter,
                registers,
                PhyRxIqCoverRequest {
                    identity: 0,
                    exponent: 14,
                },
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_COVER_BOUND.as_micros(), "{micros}");
        let rf = PhyRxIqRfCalibrationRequest {
            identity: 0,
            selector: 0x80,
            attenuation: 0x30,
            exponent: 14,
        };
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_rf_calibration::<RomShortDelay, _>(
                counter,
                registers,
                rf,
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_RF_CALIBRATION_BOUND.as_micros(), "{micros}");
        let data = PhyRxIqDataRequest {
            selector: 0x80,
            attenuation: 0x30,
        };
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_data::<RomShortDelay, _>(counter, registers, data, record, WaitSite::RxIqGain)
        });
        assert!(
            matches!(result, Ok(PhyRxIqDataOutcome { attempts: 4, .. })),
            "{result:?}"
        );
        assert!(micros <= RX_IQ_DATA_BOUND.as_micros(), "{micros}");
        let gain = PhyRxIqGainParameters {
            pbus_rx_path_value: 0x21,
            channel_6_dcode: [0x21, 0x1e],
            adjusted_tx: adjusted,
        };
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_gain::<RomShortDelay, _>(counter, registers, gain, record)
        });
        assert!(
            matches!(
                result,
                Ok(PhyRxIqGainOutcome {
                    baseband_gain: 0,
                    ..
                })
            ),
            "{result:?}"
        );
        assert!(micros <= RX_IQ_GAIN_BOUND.as_micros(), "{micros}");
        let init = PhyRxIqInitParameters {
            crystal_selector: 0,
            pbus_rx_path_value: 0x21,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode: [0x21, 0x1e],
            adjusted_tx: adjusted,
            coefficients: [0; 4],
        };
        let (result, micros) = spun(slow_receive(), |counter, registers, record| {
            rx_iq_init::<RomShortDelay, _, _>(counter, registers, init, record)
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= RX_IQ_INIT_BOUND.as_micros(), "{micros}");
    }
}

/// Where each fault of the TX IQ's calibration, in both its forms, and of
/// the RX IQ's root leaves the hardware: PBUS's work mode, the loopback's
/// clocks, the tone and the correction modes, read from the journal at the
/// end of the run.
mod endings {
    use super::*;
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
        AnalogCommand, ClockPairs, FrequencyAnswers, FrequencyReady, HostAnswers,
        IqCorrectionModes, PbusCommand, PbusEnd, TransmitEvent,
    };

    use std::string::String;

    type Stack = PbusOver<HostAnswers<fn(Address) -> Option<u8>>>;

    /// A SAR sample that moves with each conversion.
    fn moving_sample(conversion: u32) -> u16 {
        (0x0f0 + conversion.wrapping_mul(37) % 211) as u16
    }

    /// PBUS as `pbus` says over the analog hosts as `analog` says.
    fn stack(pbus: PbusAnswers, analog: HostAnswers<fn(Address) -> Option<u8>>) -> Stack {
        PbusOver { pbus, rest: analog }
    }

    fn idle() -> HostAnswers<fn(Address) -> Option<u8>> {
        HostAnswers::new(
            HostIdle::AtFirstRead,
            no_analog as fn(Address) -> Option<u8>,
        )
    }

    /// The fault points of a run: each PBUS force from `pbus_commands` and
    /// each analog command from `analog_commands` stuck from it on.
    fn faults(pbus_commands: usize, analog_commands: usize) -> Vec<(String, Stack)> {
        let mut faults = Vec::new();
        for command in 0..pbus_commands {
            faults.push((
                std::format!("pbus {command}"),
                stack(PbusAnswers::StuckFrom(command), idle()),
            ));
        }
        for command in 0..analog_commands {
            faults.push((
                std::format!("analog {command}"),
                stack(
                    PbusAnswers::Idle(HostIdle::AtFirstRead),
                    HostAnswers::stuck_from(command, no_analog as fn(Address) -> Option<u8>),
                ),
            ));
        }
        faults
    }

    /// The end of a run: PBUS's, the loopback clocks' last write, the
    /// correction modes, and whether the tone word's last write gave back
    /// what its first read found.
    #[derive(Debug)]
    struct End {
        pbus: PbusEnd,
        clocks: Option<ClockPairs>,
        modes: IqCorrectionModes,
        tone_written_back: Option<bool>,
        tone_armed_last: Option<bool>,
    }

    fn end(accesses: &[Access]) -> End {
        let read = accesses
            .iter()
            .find(|access| tone_path_0_control(access) == Some(Direction::Read));
        let written = accesses
            .iter()
            .rev()
            .find(|access| tone_path_0_control(access) == Some(Direction::Write));
        End {
            pbus: PbusEnd::of(accesses),
            clocks: ClockPairs::of(accesses).last().copied(),
            modes: IqCorrectionModes::of(accesses),
            tone_written_back: read
                .zip(written)
                .map(|(read, written)| read.value == written.value),
            tone_armed_last: TransmitEvent::of(accesses).iter().rev().find_map(
                |event| match event {
                    TransmitEvent::TonePath0 { armed, .. } => Some(*armed),
                    _ => None,
                },
            ),
        }
    }

    fn calibration(
        variant: crate::tx::iq::PhyTxIqCalibrationVariant,
    ) -> crate::tx::iq::PhyTxIqCalibrationRequest {
        crate::tx::iq::PhyTxIqCalibrationRequest {
            identity: 0,
            variant,
            environment: ENVIRONMENT,
            attenuation: 0x40,
            selector: 0x80,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    #[test]
    fn every_fault_of_the_tx_iq_calibration_ends_with_its_levels_down() {
        use crate::tx::iq::PhyTxIqCalibrationVariant;
        for variant in [
            PhyTxIqCalibrationVariant::Initial,
            PhyTxIqCalibrationVariant::Loopback,
        ] {
            let request = calibration(variant);
            let calibrate = |log: &mut JournalLog<SarAnswers<Stack>>| {
                on(log, |timer, registers, record| {
                    crate::tx::iq::tx_iq_calibration::<RomShortDelay, _, _>(
                        timer, registers, request, record,
                    )
                })
                .0
            };
            let sar = |rest: Stack| SarAnswers {
                ready: ReadyAfter::After(0),
                sample: moving_sample as fn(u32) -> u16,
                rest,
            };
            let mut clean =
                JournalLog::new(sar(stack(PbusAnswers::Idle(HostIdle::AtFirstRead), idle())));
            assert!(calibrate(&mut clean).is_ok(), "{variant:?}");
            let accesses = clean.accesses();
            let mut points = faults(
                PbusCommand::of(&accesses).len(),
                AnalogCommand::of(&accesses).len(),
            );
            points.push((
                "sar never".into(),
                stack(PbusAnswers::Idle(HostIdle::AtFirstRead), idle()),
            ));
            for (name, answers) in points {
                let mut answers = sar(answers);
                if name == "sar never" {
                    answers.ready = ReadyAfter::Never;
                }
                let mut log = JournalLog::new(answers);
                let result = calibrate(&mut log);
                let end = end(&log.accesses());
                assert!(result.is_err(), "{variant:?} {name}");
                // The correction mode is left, the loopback's clocks are
                // off and the tone is not armed at every fault.
                assert_eq!(end.modes.tx, Some(true), "{variant:?} {name}: {end:?}");
                assert_eq!(
                    end.clocks,
                    Some(ClockPairs {
                        rx: Some(PhyClockPair::Disabled),
                        tx: Some(PhyClockPair::Disabled),
                    }),
                    "{variant:?} {name}: {end:?}"
                );
                assert_ne!(
                    end.tone_armed_last,
                    Some(true),
                    "{variant:?} {name}: {end:?}"
                );
                // The loopback's enable, the Loopback form's first analog
                // read and write, fails before its level stands: the tone
                // word is not read yet, and PBUS stays in the debug mode
                // the loopback's set-up entered, the environment that
                // leaves it never entered. Every other fault gives the tone
                // word back and leaves PBUS in its work mode.
                let at_loopback_enable = variant == PhyTxIqCalibrationVariant::Loopback
                    && matches!(name.as_str(), "analog 0" | "analog 1");
                let (work_mode, tone) = if at_loopback_enable {
                    (Some(false), None)
                } else {
                    (Some(true), Some(true))
                };
                assert_eq!(
                    end.pbus.work_mode_after_last_command, work_mode,
                    "{variant:?} {name}: {end:?}"
                );
                assert_eq!(end.tone_written_back, tone, "{variant:?} {name}: {end:?}");
            }
        }
    }

    fn rx_parameters() -> crate::rx::iq::PhyRxIqInitParameters {
        crate::rx::iq::PhyRxIqInitParameters {
            crystal_selector: 0,
            pbus_rx_path_value: 0x21,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode: [0x21, 0x1e],
            adjusted_tx: crate::rx::iq::PhyRxIqAdjustedTxParameters {
                coefficient: 0x0a35,
                current_channel: 6,
                current_temperature: 31,
                calibration_temperature: 7,
                calibration_dcode: [0x21, 0x1e],
            },
            coefficients: [0; 4],
        }
    }

    type Receive = EstimatorAnswers<FrequencyAnswers<Stack>>;

    #[test]
    fn every_fault_of_the_rx_iq_root_ends_with_its_levels_down() {
        let root = |log: &mut JournalLog<Receive>| {
            on(log, |timer, registers, record| {
                crate::rx::iq::rx_iq_init::<RomShortDelay, _, _>(
                    timer,
                    registers,
                    rx_parameters(),
                    record,
                )
            })
            .0
        };
        let estimator = |ready: EstimatorReady, rest: Stack| EstimatorAnswers {
            ready,
            active: 0,
            dc: [0, 0, 0x0010_0000],
            signal: SignalWords::InPairs(
                [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567],
                [0x0001_0000, 0x0000_4000, -0x0000_2000, 0x0002_0000],
            ),
            rest: FrequencyAnswers {
                ready: FrequencyReady::After(0),
                rest,
            },
        };
        let mut clean = JournalLog::new(estimator(
            EstimatorReady::After(0),
            stack(PbusAnswers::Idle(HostIdle::AtFirstRead), idle()),
        ));
        assert!(root(&mut clean).is_ok());
        let accesses = clean.accesses();
        let clean_end = end(&accesses);
        let mut points: Vec<(String, Receive)> = faults(
            PbusCommand::of(&accesses).len(),
            AnalogCommand::of(&accesses).len(),
        )
        .into_iter()
        .map(|(name, rest)| (name, estimator(EstimatorReady::After(0), rest)))
        .collect();
        points.push((
            "estimator never".into(),
            estimator(
                EstimatorReady::Never,
                stack(PbusAnswers::Idle(HostIdle::AtFirstRead), idle()),
            ),
        ));
        // The receive path's set-up: its seven RX-on forces, PBUS's first.
        let rx_on = |name: &str| (0..7).any(|force| name == std::format!("pbus {force}"));
        // The loopback's enable: the read and the write of its field, the
        // first analog commands after the receive path's forces.
        let first_force = accesses
            .iter()
            .position(|access| !PbusCommand::of(core::slice::from_ref(access)).is_empty())
            .expect("the receive path forces");
        let before = AnalogCommand::of(&accesses[..first_force]).len();
        let loopback_enable = |name: &str| {
            [before, before + 1]
                .iter()
                .any(|command| name == std::format!("analog {command}"))
        };
        for (name, answers) in points {
            let mut log = JournalLog::new(answers);
            let result = root(&mut log);
            let end = end(&log.accesses());
            assert!(result.is_err(), "{name}");
            assert_ne!(end.tone_armed_last, Some(true), "{name}: {end:?}");
            if end.pbus.busy_at_last_read.is_none() {
                // A fault before the receive path (the frequency, the TX
                // capacitance byte): no level stood, none wrote.
                assert_eq!(end.pbus.commands, 0, "{name}: {end:?}");
                assert_eq!(end.clocks, None, "{name}: {end:?}");
                assert_eq!(
                    end.modes,
                    IqCorrectionModes { rx: None, tx: None },
                    "{name}: {end:?}"
                );
                continue;
            }
            // PBUS is back in its work mode at every fault of a level.
            assert_eq!(
                end.pbus.work_mode_after_last_command,
                Some(true),
                "{name}: {end:?}"
            );
            if rx_on(&name) {
                // The receive path's set-up fails before the loopback and
                // the correction stand: the root's status bits, set before
                // the levels and cleared by the loopback's disable alone,
                // leave the RX clock pair forced on.
                assert_eq!(
                    end.clocks,
                    Some(ClockPairs {
                        rx: Some(PhyClockPair::Enabled),
                        tx: Some(PhyClockPair::Disabled),
                    }),
                    "{name}: {end:?}"
                );
                assert_eq!(
                    end.modes,
                    IqCorrectionModes { rx: None, tx: None },
                    "{name}: {end:?}"
                );
            } else if loopback_enable(&name) {
                // The loopback's enable fails: its take-down turns its
                // clocks off, the correction inside it never began.
                assert_eq!(end.clocks, clean_end.clocks, "{name}: {end:?}");
                assert_eq!(
                    end.modes,
                    IqCorrectionModes { rx: None, tx: None },
                    "{name}: {end:?}"
                );
            } else {
                // Every later fault ends as the clean run does: the
                // loopback's clocks off and the correction mode left.
                assert_eq!(end.clocks, clean_end.clocks, "{name}: {end:?}");
                assert_eq!(end.modes, clean_end.modes, "{name}: {end:?}");
            }
        }
    }
}

mod order;
