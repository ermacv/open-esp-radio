//! The transmit leaves' procedures against today's machines on the journal
//! of register accesses: the power attenuation, the TX capacitance's
//! search and its root, the power control point, the TX power, the power
//! detector's reference codes, the TX DC offset and the TX DC through the
//! power detector. Today's machines are driven as today's port completed
//! them (its leaf completer over a timer whose waits end at once); each
//! comparison runs both over the same answers and finds the same accesses
//! and the same outcome.
//!
//! Today's tone conversion polls up to 10 000 reads without a hold, the
//! procedure's 40 reads with a hold between them: the comparisons answer
//! ready within 40 reads, and a conversion that never reads ready is held
//! by its own test.

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::{
        i2c::Address,
        registers::journal::{
            HostIdle, JournalPlacement, PbusAnswers, PbusOver, RadioMemories, ReadyAfter,
            ReadyAtOnce, SarAnswers, TxDcAnswers, with_hardware,
        },
    },
};
use oer_portable_mmio::journal::{Answers, JournalLog, compare_runs};

use super::{Stepping, run};
use crate::{
    RomShortDelay,
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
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
        // The restore slot of the TX DC through the power detector is
        // TSENS's, held from the cold RF-init's acquisition on.
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// Run today's machine and the procedure over `answers`: their accesses
/// are the same, and each outcome is what `same` accepts.
fn compare<A: Answers + Clone, O, N>(
    answers: A,
    today: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> O,
    procedure: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> N,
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

/// Drive today's machine `$machine` to its end, completing each action
/// `$action` by `$complete`; the last action, `Complete` or `Failed`.
macro_rules! today {
    ($machine:expr, $Action:ident, |$action:ident| $complete:expr) => {{
        let mut machine = $machine;
        loop {
            let $action = machine.action();
            if matches!($action, $Action::Complete(_) | $Action::Failed(_)) {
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

/// The rest of the hardware: PBUS as `pbus` says, every analog host idle
/// and the synthesizer ready at once.
fn rest(pbus: PbusAnswers) -> Rest {
    PbusOver {
        pbus,
        rest: ReadyAtOnce::new(no_analog as fn(Address) -> Option<u8>),
    }
}

/// A SAR sample that moves with each conversion.
fn moving_sample(conversion: u32) -> u16 {
    (0x0f0 + conversion.wrapping_mul(37) % 211) as u16
}

/// TX DC comparators that move with each read.
fn moving_comparators(read: u32) -> [bool; 2] {
    [read.is_multiple_of(3), read % 5 < 2]
}

/// The answers of the transmit path: the SAR and the TX DC comparators
/// ready as `ready` says, over `pbus`.
fn answers(ready: ReadyAfter, pbus: PbusAnswers) -> SarAnswers<TxDcAnswers<Rest>> {
    SarAnswers {
        ready,
        sample: moving_sample,
        rest: TxDcAnswers {
            ready,
            comparators: moving_comparators,
            rest: rest(pbus),
        },
    }
}

const IDLE: PbusAnswers = PbusAnswers::Idle(HostIdle::AtFirstRead);

/// The readiness answers of a tone conversion's poll each comparison runs
/// over: at once, after a few reads, at the procedure's last read.
fn tone_readiness() -> [ReadyAfter; 3] {
    [
        ReadyAfter::After(0),
        ReadyAfter::After(3),
        ReadyAfter::After(u32::from(crate::tx::sar::READY_SAMPLES) - 1),
    ]
}

/// The readiness answers of an observation settle's poll: at once, after a
/// few reads, and never (both poll by the same settle).
fn settled_readiness() -> [ReadyAfter; 3] {
    [
        ReadyAfter::After(0),
        ReadyAfter::After(3),
        ReadyAfter::Never,
    ]
}

const ENVIRONMENT: PhyTxCalibrationParameters = PhyTxCalibrationParameters {
    pbus_tx_path_value: 0x0c,
    pbus_rx_path_value: 0x21,
    dco: [0x101, 0x0ff, 0x102, 0x0fe],
};

const REFERENCE_CODES: [i16; 2] = [0x040, 0x180];

mod attenuation_and_cap {
    use super::*;
    use crate::tx::calibration::{
        PhyPowerAttenuationAction, PhyPowerAttenuationCompletion,
        PhyPowerAttenuationExternalBinding, PhyPowerAttenuationRequest,
        PhyPowerAttenuationTransition, PhyTxCapAction, PhyTxCapCompletion, PhyTxCapExternalBinding,
        PhyTxCapParameters, PhyTxCapSearchCompletion, PhyTxCapSearchExternalBinding,
        PhyTxCapTransition,
    };

    async fn attenuation_step(
        completer: &Completer<'_>,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        action: PhyPowerAttenuationAction,
    ) -> PhyPowerAttenuationCompletion {
        completer
            .complete_power_attenuation(
                PhyPowerAttenuationExternalBinding::lower(action).expect("a pending action lowers"),
                registers,
            )
            .await
            .expect("today's completer completes its action")
    }

    const ATTENUATION: PhyPowerAttenuationRequest = PhyPowerAttenuationRequest {
        tone_selector: 0x80,
        initial_attenuation: 40,
        target_power: 0x28,
        power_offset: 3,
        reference_codes: REFERENCE_CODES,
    };

    #[test]
    fn the_power_attenuation_is_today_s() {
        for ready in tone_readiness() {
            compare(
                answers(ready, IDLE),
                |timer, registers, _| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyPowerAttenuationTransition::new(ATTENUATION),
                            PhyPowerAttenuationAction,
                            |action| attenuation_step(&completer, registers, action).await
                        )
                    })
                },
                |timer, registers, record| {
                    crate::tx::calibration::power_attenuation::<RomShortDelay, _>(
                        timer,
                        registers,
                        ATTENUATION,
                        record,
                        WaitSite::TxCap,
                    )
                },
                |old, new| matches!((old, new), (PhyPowerAttenuationAction::Complete(old), Ok(new)) if old == new),
            );
        }
    }

    /// One action of today's TX capacitance, as today's port completed it.
    async fn tx_cap_step(
        completer: &Completer<'_>,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        action: PhyTxCapAction,
        record: &mut PhyRecord,
    ) -> PhyTxCapCompletion {
        let timer = completer.timer;
        match PhyTxCapExternalBinding::lower(action).expect("a pending action lowers") {
            PhyTxCapExternalBinding::Environment(binding) => PhyTxCapCompletion::Environment(
                completer
                    .complete_tx_calibration_environment(binding, registers, record)
                    .await
                    .expect("today's environment completes"),
            ),
            PhyTxCapExternalBinding::Rfpll(frequency) => {
                PhyTxCapCompletion::Rfpll(crate::analog::rfpll::set_table_frequency::<
                    RomShortDelay,
                    _,
                >(
                    timer,
                    registers,
                    frequency,
                    record,
                    WaitSite::TxCapFrequency,
                ))
            }
            PhyTxCapExternalBinding::Field(value) => {
                crate::analog::i2c::write_field(
                    timer,
                    registers,
                    value,
                    record,
                    WaitSite::TxCalibrationField,
                )
                .expect("the host is idle");
                PhyTxCapCompletion::FieldWritten
            }
            PhyTxCapExternalBinding::Attenuation(binding) => PhyTxCapCompletion::Attenuation(
                completer
                    .complete_power_attenuation(binding, registers)
                    .await
                    .expect("today's attenuation completes"),
            ),
            PhyTxCapExternalBinding::Search(binding) => PhyTxCapCompletion::Search(match binding {
                PhyTxCapSearchExternalBinding::Mmio(binding) => binding.execute_target(registers),
                PhyTxCapSearchExternalBinding::Field(value) => {
                    crate::analog::i2c::write_field(
                        timer,
                        registers,
                        value,
                        record,
                        WaitSite::TxCalibrationField,
                    )
                    .expect("the host is idle");
                    PhyTxCapSearchCompletion::FieldWritten
                }
                PhyTxCapSearchExternalBinding::ToneSar(binding) => {
                    PhyTxCapSearchCompletion::ToneSar(
                        completer
                            .complete_tone_sar(binding, registers)
                            .await
                            .expect("today's conversion completes"),
                    )
                }
            }),
        }
    }

    fn parameters(clear_tone_after_ready: bool) -> PhyTxCapParameters {
        PhyTxCapParameters {
            crystal_selector: 0,
            environment: ENVIRONMENT,
            clear_tone_after_ready,
            reference_codes: REFERENCE_CODES,
            power_offset: 3,
            initial_attenuation: 40,
        }
    }

    #[test]
    fn the_tx_capacitance_is_today_s() {
        for ready in tone_readiness() {
            for clear in [false, true] {
                let parameters = parameters(clear);
                compare(
                    answers(ready, IDLE),
                    |timer, registers, record| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(
                                PhyTxCapTransition::new(parameters),
                                PhyTxCapAction,
                                |action| tx_cap_step(&completer, registers, action, record).await
                            )
                        })
                    },
                    |timer, registers, record| {
                        crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                            timer,
                            registers,
                            parameters,
                            record,
                            WaitSite::TxCap,
                        )
                    },
                    |old, new| matches!((old, new), (PhyTxCapAction::Complete(old), Ok(new)) if old == new),
                );
            }
        }
    }

    /// A watch that keeps what it was told.
    #[derive(Default)]
    struct Seen(std::vec::Vec<crate::tx::sar::Readiness>);

    impl crate::tx::sar::Watch for Seen {
        const WATCHES: bool = true;
        fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
            self.0.push(readiness);
        }
    }

    #[test]
    fn a_tone_conversion_that_never_reads_ready_is_a_sar_fault_after_forty_reads() {
        let mut log = JournalLog::new(answers(ReadyAfter::Never, IDLE));
        let mut seen = Seen::default();
        let (result, record) = on(&mut log, |timer, registers, record| {
            crate::tx::sar::convert::<RomShortDelay, _, _>(
                timer,
                registers,
                crate::tx::sar::ReadyPoll::Tone,
                crate::tx::sar::ToneArm::Cleared,
                &mut seen,
                record,
                WaitSite::TxCap,
            )
        });
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(
            record.last(),
            Some(crate::record::ExhaustedWait {
                site: WaitSite::TxCap,
                transaction: Transaction::SarReady,
            })
        );
        let [readiness] = seen.0.as_slice() else {
            panic!("one conversion was watched: {:?}", seen.0);
        };
        assert_eq!(readiness.observations, crate::tx::sar::READY_SAMPLES);
        assert!(!readiness.ready);
    }
}

mod power {
    use super::*;
    use crate::tx::power::{
        PhyPowerControlPointAction, PhyPowerControlPointExternalBinding,
        PhyPowerControlPointRequest, PhyPowerControlPointTransition, PhyTxPowerAction,
        PhyTxPowerCompletion, PhyTxPowerExternalBinding, PhyTxPowerMode, PhyTxPowerParameters,
        PhyTxPowerTransition,
    };

    const POINT: PhyPowerControlPointRequest = PhyPowerControlPointRequest {
        identity: 1,
        target: 52,
        tone_selector: 0x80,
        base_attenuation: 20,
        initial_serial_error: 4,
        power_offset: 3,
        reference_codes: REFERENCE_CODES,
        clear_tone_after_ready: true,
    };

    #[test]
    fn the_power_control_point_is_today_s() {
        for ready in tone_readiness() {
            compare(
                answers(ready, IDLE),
                |timer, registers, _| {
                    let completer = Completer::new(timer);
                    run(async {
                        today!(
                            PhyPowerControlPointTransition::new(POINT),
                            PhyPowerControlPointAction,
                            |action| completer
                                .complete_power_control_point(
                                    PhyPowerControlPointExternalBinding::lower(action)
                                        .expect("a pending action lowers"),
                                    registers,
                                )
                                .await
                                .expect("today's completer completes its action")
                        )
                    })
                },
                |timer, registers, record| {
                    crate::tx::power::power_control_point::<RomShortDelay, _>(
                        timer,
                        registers,
                        POINT,
                        record,
                        WaitSite::TxPower,
                    )
                },
                |old, new| matches!((old, new), (PhyPowerControlPointAction::Complete(old), Ok(new)) if old == new),
            );
        }
    }

    /// One action of today's TX power, as today's port completed it.
    async fn tx_power_step(
        completer: &Completer<'_>,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        action: PhyTxPowerAction,
        record: &mut PhyRecord,
    ) -> PhyTxPowerCompletion {
        let timer = completer.timer;
        match PhyTxPowerExternalBinding::lower(action).expect("a pending action lowers") {
            PhyTxPowerExternalBinding::Environment(binding) => PhyTxPowerCompletion::Environment(
                completer
                    .complete_tx_calibration_environment(binding, registers, record)
                    .await
                    .expect("today's environment completes"),
            ),
            PhyTxPowerExternalBinding::Rfpll(frequency) => {
                PhyTxPowerCompletion::Rfpll(crate::analog::rfpll::set_table_frequency::<
                    RomShortDelay,
                    _,
                >(
                    timer,
                    registers,
                    frequency,
                    record,
                    WaitSite::TxPowerFrequency,
                ))
            }
            PhyTxPowerExternalBinding::I2c(binding) => {
                crate::target_executor::complete_tx_power_i2c(binding, registers, |kind, micros| {
                    crate::executor::wait::delay::<RomShortDelay, _>(timer, kind, micros)
                })
                .await
                .expect("the host is idle")
            }
            PhyTxPowerExternalBinding::Mmio(binding) => binding.execute_target(registers),
            PhyTxPowerExternalBinding::ToneSar(binding) => PhyTxPowerCompletion::ToneSar(
                completer
                    .complete_tone_sar(binding, registers)
                    .await
                    .expect("today's conversion completes"),
            ),
            PhyTxPowerExternalBinding::Point(binding) => PhyTxPowerCompletion::Point(
                completer
                    .complete_power_control_point(binding, registers)
                    .await
                    .expect("today's point completes"),
            ),
        }
    }

    fn parameters(already_calibrated: bool, clear_tone_after_ready: bool) -> PhyTxPowerParameters {
        PhyTxPowerParameters {
            already_calibrated,
            crystal_selector: 0,
            environment: ENVIRONMENT,
            capacitance: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
            target_adjustment: 4,
            power_offset: 3,
            initial_attenuation: 40,
            clear_tone_after_ready,
            reference_codes: REFERENCE_CODES,
        }
    }

    #[test]
    fn the_tx_power_is_today_s_in_both_modes() {
        for ready in tone_readiness() {
            for (already, clear) in [(false, false), (false, true), (true, true)] {
                let parameters = parameters(already, clear);
                for mode in [
                    PhyTxPowerMode::Wifi,
                    PhyTxPowerMode::Bluetooth {
                        tone_selector: 0x40,
                    },
                ] {
                    let machine = match mode {
                        PhyTxPowerMode::Wifi => PhyTxPowerTransition::new(parameters),
                        PhyTxPowerMode::Bluetooth { tone_selector } => {
                            PhyTxPowerTransition::new_bluetooth(parameters, tone_selector)
                        }
                    };
                    compare(
                        answers(ready, IDLE),
                        |timer, registers, record| {
                            let completer = Completer::new(timer);
                            run(async {
                                today!(machine, PhyTxPowerAction, |action| tx_power_step(
                                    &completer, registers, action, record
                                )
                                .await)
                            })
                        },
                        |timer, registers, record| {
                            crate::tx::power::tx_power::<RomShortDelay, _>(
                                timer,
                                registers,
                                parameters,
                                mode,
                                record,
                                WaitSite::TxPower,
                            )
                        },
                        |old, new| matches!((old, new), (PhyTxPowerAction::Complete(old), Ok(new)) if old == new),
                    );
                }
            }
        }
    }
}

mod power_detector {
    use super::*;
    use crate::tx::power_detector::{
        PhyPwdetAction, PhyPwdetExternalBinding, PhyPwdetParameters, PhyPwdetTransition,
    };

    fn parameters(already_calibrated: bool, clear_tone_after_ready: bool) -> PhyPwdetParameters {
        PhyPwdetParameters {
            already_calibrated,
            pbus_tx_path_value: ENVIRONMENT.pbus_tx_path_value,
            pbus_rx_path_value: ENVIRONMENT.pbus_rx_path_value,
            dco: ENVIRONMENT.dco,
            clear_tone_after_ready,
            reference_codes: REFERENCE_CODES,
        }
    }

    #[test]
    fn the_reference_codes_are_today_s() {
        let pbus = [IDLE, PbusAnswers::StuckFrom(0), PbusAnswers::StuckFrom(14)];
        for ready in settled_readiness() {
            for pbus in pbus {
                for (already, clear) in [(false, false), (false, true), (true, false)] {
                    let parameters = parameters(already, clear);
                    compare(
                        answers(ready, pbus),
                        |timer, registers, record| {
                            let completer = Completer::new(timer);
                            let mut observer = super::super::super::NoopPhyTargetObserver;
                            run(async {
                                today!(
                                    PhyPwdetTransition::new(parameters),
                                    PhyPwdetAction,
                                    |action| {
                                        completer
                                            .complete_pwdet(
                                                PhyPwdetExternalBinding::lower(action)
                                                    .expect("a pending action lowers"),
                                                registers,
                                                &mut observer,
                                                record,
                                            )
                                            .await
                                            .expect("today's completer completes its action")
                                    }
                                )
                            })
                        },
                        |timer, registers, record| {
                            crate::tx::power_detector::pwdet::<RomShortDelay, _>(
                                timer,
                                registers,
                                parameters,
                                record,
                                WaitSite::TxPowerDetector,
                            )
                        },
                        |old, new| match (old, new) {
                            (PhyPwdetAction::Complete(old), Ok(new)) => old == new,
                            (
                                PhyPwdetAction::Failed(_),
                                Err(PhyFault::Pbus | PhyFault::SarReady),
                            ) => true,
                            _ => false,
                        },
                    );
                }
            }
        }
    }
}

mod dc_offset {
    use super::*;
    use crate::tx::dc_offset::{
        PhyTxDcAction, PhyTxDcExternalBinding, PhyTxDcMode, PhyTxDcParameters, PhyTxDcTransition,
    };

    const PARAMETERS: PhyTxDcParameters = PhyTxDcParameters {
        pbus_rx_path_value: 0x21,
    };

    #[test]
    fn the_tx_dc_offset_is_today_s_in_both_graphs() {
        let pbus = [IDLE, PbusAnswers::StuckFrom(0), PbusAnswers::StuckFrom(10)];
        for ready in settled_readiness() {
            for pbus in pbus {
                for mode in [
                    PhyTxDcMode::Wifi,
                    PhyTxDcMode::Bluetooth { tx_path_value: 5 },
                ] {
                    let machine = match mode {
                        PhyTxDcMode::Wifi => PhyTxDcTransition::new(PARAMETERS),
                        PhyTxDcMode::Bluetooth { tx_path_value } => {
                            PhyTxDcTransition::new_bluetooth(PARAMETERS, tx_path_value)
                        }
                    };
                    compare(
                        answers(ready, pbus),
                        |timer, registers, record| {
                            let completer = Completer::new(timer);
                            let mut observer = super::super::super::NoopPhyTargetObserver;
                            run(async {
                                today!(machine, PhyTxDcAction, |action| {
                                    completer
                                        .complete_tx_dc(
                                            PhyTxDcExternalBinding::lower(action)
                                                .expect("a pending action lowers"),
                                            registers,
                                            &mut observer,
                                            record,
                                        )
                                        .await
                                        .expect("today's completer completes its action")
                                })
                            })
                        },
                        |timer, registers, record| {
                            crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
                                timer,
                                registers,
                                PARAMETERS,
                                mode,
                                record,
                                WaitSite::TxDcOffset,
                            )
                        },
                        |old, new| match (old, new) {
                            (PhyTxDcAction::Complete(old), Ok(new)) => old == new,
                            (
                                PhyTxDcAction::Failed(_),
                                Err(PhyFault::Pbus | PhyFault::TxDcReady),
                            ) => true,
                            _ => false,
                        },
                    );
                }
            }
        }
    }
}

mod dc_power_detector {
    use super::*;
    use crate::tx::dc_power_detector::{
        PhyTxDcPwdetAction, PhyTxDcPwdetExternalBinding, PhyTxDcPwdetMode, PhyTxDcPwdetParameters,
        PhyTxDcPwdetTransition,
    };

    const PARAMETERS: PhyTxDcPwdetParameters = PhyTxDcPwdetParameters {
        dco: [
            [0x100, 0x100, 0x100, 0x100],
            [0x101, 0x0ff, 0x110, 0x0f0],
            [0x0fe, 0x102, 0x0f8, 0x108],
        ],
        clear_tone_after_ready: true,
    };

    #[test]
    fn the_tx_dc_through_the_power_detector_is_today_s_in_both_uses() {
        for ready in tone_readiness() {
            for mode in [
                PhyTxDcPwdetMode::Wifi,
                PhyTxDcPwdetMode::Bluetooth { tx_path_value: 5 },
            ] {
                let machine = match mode {
                    PhyTxDcPwdetMode::Wifi => PhyTxDcPwdetTransition::new(PARAMETERS),
                    PhyTxDcPwdetMode::Bluetooth { tx_path_value } => {
                        PhyTxDcPwdetTransition::new_bluetooth(PARAMETERS, tx_path_value)
                    }
                };
                compare(
                    answers(ready, IDLE),
                    |timer, registers, record| {
                        let completer = Completer::new(timer);
                        run(async {
                            today!(machine, PhyTxDcPwdetAction, |action| {
                                completer
                                    .complete_tx_dc_pwdet(
                                        PhyTxDcPwdetExternalBinding::lower(action)
                                            .expect("a pending action lowers"),
                                        registers,
                                        record,
                                    )
                                    .await
                                    .expect("today's completer completes its action")
                            })
                        })
                    },
                    |timer, registers, record| {
                        use oer_chips_esp32s31_hal::radio::phy::power_detector;
                        power_detector::prepare_txdc_calibration(registers)
                            .expect("the slot is free");
                        let result = crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                            timer,
                            registers,
                            PARAMETERS,
                            mode,
                            &mut crate::tx::sar::Unwatched,
                            record,
                            WaitSite::TxDcPowerDetector,
                        );
                        power_detector::restore_txdc_calibration(registers)
                            .expect("the slot holds the calibration's fields");
                        result
                    },
                    |old, new| matches!((old, new), (PhyTxDcPwdetAction::Complete(old), Ok(new)) if old == new),
                );
            }
        }
    }
}

/// Each procedure's declared longest run against a run that spins long:
/// every conversion ready at its poll's last read, every force test idle
/// at its window's last attempt, every point and attenuation iterating to
/// its limit.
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

    /// A force test idle at its window's last attempt.
    fn slow_pbus() -> PbusAnswers {
        let attempts =
            u32::try_from(crate::executor::wait::poll::OBSERVATION_MICROS).expect("a small count");
        PbusAnswers::Idle(HostIdle::AfterEachCommand(attempts - 1))
    }

    /// A conversion ready at its poll's last read.
    fn last_read() -> ReadyAfter {
        ReadyAfter::After(u32::from(crate::tx::sar::READY_SAMPLES) - 1)
    }

    /// Answers whose SAR samples stay at zero: a measured power never
    /// reaches its target, so every point and attenuation iterates to its
    /// limit.
    fn far(ready: ReadyAfter, pbus: PbusAnswers) -> SarAnswers<TxDcAnswers<Rest>> {
        SarAnswers {
            sample: |_| 0,
            ..answers(ready, pbus)
        }
    }

    #[test]
    fn a_tone_conversion_spins_within_its_bound() {
        let bound = crate::tx::sar::TONE_CONVERSION_BOUND.as_micros();
        let (result, micros) = spun(
            far(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::sar::convert::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    crate::tx::sar::ReadyPoll::Tone,
                    crate::tx::sar::ToneArm::Kept,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        // The never-ready poll is the longest: it takes the bound whole.
        assert_eq!(micros, bound);
    }

    #[test]
    fn a_reference_conversion_spins_within_its_bound() {
        let bound = crate::tx::sar::REFERENCE_CONVERSION_BOUND.as_micros();
        let (result, micros) = spun(
            far(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::sar::convert::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    crate::tx::sar::ReadyPoll::Reference,
                    crate::tx::sar::ToneArm::Kept,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxPowerDetector,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_environment_s_two_ends_spin_within_their_bounds() {
        let enter = crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros();
        let exit = crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros();
        let (result, micros) = spun(
            far(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::calibration::enter_tx_calibration(
                    counter,
                    registers,
                    ENVIRONMENT,
                    record,
                    WaitSite::TxCalibrationEnvironment,
                )
            },
        );
        assert_eq!(result, Ok(()));
        assert!(micros <= enter, "{micros} µs > {enter} µs");
        let (result, micros) = spun(
            far(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::calibration::exit_tx_calibration::<RomShortDelay, _>(
                    counter,
                    registers,
                    ENVIRONMENT,
                    record,
                    WaitSite::TxCalibrationEnvironment,
                )
            },
        );
        assert_eq!(result, None);
        assert!(micros <= exit, "{micros} µs > {exit} µs");
    }

    #[test]
    fn the_power_attenuation_spins_within_its_bound() {
        let bound = crate::tx::calibration::POWER_ATTENUATION_BOUND.as_micros();
        let request = crate::tx::calibration::PhyPowerAttenuationRequest {
            tone_selector: 0x80,
            initial_attenuation: 40,
            target_power: 0x28,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(far(last_read(), IDLE), |counter, registers, record| {
            crate::tx::calibration::power_attenuation::<RomShortDelay, _>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxCap,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_capacitance_search_spins_within_its_bound() {
        let bound = crate::tx::calibration::TX_CAP_SEARCH_BOUND.as_micros();
        let request = crate::tx::calibration::PhyTxCapSearchRequest {
            tone_selector: 0x80,
            attenuation: 40,
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(answers(last_read(), IDLE), |counter, registers, record| {
            crate::tx::calibration::tx_cap_search::<RomShortDelay, _>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxCap,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_power_control_point_spins_within_its_bound() {
        let bound = crate::tx::power::POWER_CONTROL_POINT_BOUND.as_micros();
        let request = crate::tx::power::PhyPowerControlPointRequest {
            identity: 1,
            target: 52,
            tone_selector: 0x80,
            base_attenuation: 20,
            initial_serial_error: 4,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(far(last_read(), IDLE), |counter, registers, record| {
            crate::tx::power::power_control_point::<RomShortDelay, _>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxPower,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_power_spins_within_its_bound_in_both_modes() {
        let bound = crate::tx::power::TX_POWER_BOUND.as_micros();
        let parameters = crate::tx::power::PhyTxPowerParameters {
            already_calibrated: false,
            crystal_selector: 0,
            environment: ENVIRONMENT,
            capacitance: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
            target_adjustment: 4,
            power_offset: 3,
            initial_attenuation: 40,
            clear_tone_after_ready: true,
            reference_codes: REFERENCE_CODES,
        };
        for mode in [
            crate::tx::power::PhyTxPowerMode::Wifi,
            crate::tx::power::PhyTxPowerMode::Bluetooth {
                tone_selector: 0x40,
            },
        ] {
            let (result, micros) = spun(
                far(last_read(), slow_pbus()),
                |counter, registers, record| {
                    crate::tx::power::tx_power::<RomShortDelay, _>(
                        counter,
                        registers,
                        parameters,
                        mode,
                        record,
                        WaitSite::TxPower,
                    )
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }

    #[test]
    fn the_reference_codes_spin_within_their_bound() {
        let bound = crate::tx::power_detector::PWDET_BOUND.as_micros();
        let parameters = crate::tx::power_detector::PhyPwdetParameters {
            already_calibrated: false,
            pbus_tx_path_value: ENVIRONMENT.pbus_tx_path_value,
            pbus_rx_path_value: ENVIRONMENT.pbus_rx_path_value,
            dco: ENVIRONMENT.dco,
            clear_tone_after_ready: true,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(
            answers(ReadyAfter::After(3), slow_pbus()),
            |counter, registers, record| {
                crate::tx::power_detector::pwdet::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters,
                    record,
                    WaitSite::TxPowerDetector,
                )
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_dc_offset_spins_within_its_bound_in_both_graphs() {
        let bound = crate::tx::dc_offset::TX_DC_BOUND.as_micros();
        for mode in [
            crate::tx::dc_offset::PhyTxDcMode::Wifi,
            crate::tx::dc_offset::PhyTxDcMode::Bluetooth { tx_path_value: 5 },
        ] {
            let (result, micros) = spun(
                answers(ReadyAfter::After(3), slow_pbus()),
                |counter, registers, record| {
                    crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
                        counter,
                        registers,
                        crate::tx::dc_offset::PhyTxDcParameters {
                            pbus_rx_path_value: 0x21,
                        },
                        mode,
                        record,
                        WaitSite::TxDcOffset,
                    )
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }

    #[test]
    fn the_tx_dc_through_the_power_detector_spins_within_its_bounds() {
        let search = crate::tx::dc_power_detector::TX_DC_PWDET_SEARCH_BOUND.as_micros();
        let request = crate::tx::dc_power_detector::PhyTxDcPwdetSearchRequest {
            identity: 0,
            initial: [0x100; 4],
            clear_tone_after_ready: true,
        };
        let (result, micros) = spun(
            answers(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::dc_power_detector::tx_dc_pwdet_search::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    request,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxDcPowerDetectorSearch,
                )
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= search, "{micros} µs > {search} µs");

        let bound = crate::tx::dc_power_detector::TX_DC_PWDET_BOUND.as_micros();
        let parameters = crate::tx::dc_power_detector::PhyTxDcPwdetParameters {
            dco: [[0x100; 4]; 3],
            clear_tone_after_ready: true,
        };
        for mode in [
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Bluetooth { tx_path_value: 5 },
        ] {
            let (result, micros) = spun(
                answers(last_read(), slow_pbus()),
                |counter, registers, record| {
                    crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                        counter,
                        registers,
                        parameters,
                        mode,
                        &mut crate::tx::sar::Unwatched,
                        record,
                        WaitSite::TxDcPowerDetector,
                    )
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }
}
