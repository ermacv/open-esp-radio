//! The IQ calibrations' procedures on the journal of register accesses,
//! both ways: each procedure's declared longest run (`bounds`), where each
//! fault of the TX IQ's calibration and of the RX IQ's root leaves the
//! hardware (`endings`), and each procedure's order and tables (`order`).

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
use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog};
use std::vec::Vec;

use super::Stepping;
use crate::{
    RomShortDelay,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    tx::calibration::PhyTxCalibrationParameters,
};

type Hardware<'a, 'b, A> = PhyHardware<'a, JournalPlacement<'b, A>>;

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

    /// Each declared IQ bound is its exact sum, written out from the counts
    /// it names: a force test's 20 µs, a bus command's two observation
    /// settles of 20 µs, a field write's four, a tone conversion's
    /// 1 + 2 + 39; the estimate's, the RX DC offset's, the frequency's and
    /// the temperature's bounds as their own modules declare them.
    #[test]
    fn each_iq_bound_is_its_exact_sum() {
        use crate::{rx::iq::*, tx::iq::*};
        let micros = |bound: oer_portable_time::Duration| bound.as_micros();
        let tone = 1 + 2 + 39;
        let command = 2 * 20;
        let field = 4 * 20;
        let estimate = micros(crate::calibration::estimator::DC_IQ_BOUND);
        let dco = micros(crate::rx::dc_offset::RX_DCO_BOUND);
        let frequency = micros(crate::analog::rfpll::SET_FREQUENCY_BOUND);
        let temperature = micros(crate::analog::temperature::TEMPERATURE_BOUND);
        // Two passes of two conversions; each polarity's 2 µs and linear
        // power; seven iterations of two mismatch powers.
        let linear = 2 * 2 * tone;
        assert_eq!(micros(TX_IQ_LINEAR_POWER_BOUND), linear);
        let mismatch = 2 * (2 + linear);
        assert_eq!(micros(TX_IQ_MIS_POWER_BOUND), mismatch);
        let cover = 7 * 2 * mismatch;
        assert_eq!(micros(TX_IQ_COVER_BOUND), cover);
        assert_eq!(micros(TX_IQ_LOOPBACK_BOUND), field);
        // The longer entry: the environment's fifteen force tests, not the
        // loopback's seven; the exit's seven and the work mode's 1 + 2; the
        // loopback's two ends; the search's six iterations of two
        // conversions; the cover.
        let calibration = 15 * 20 + (7 * 20 + 1 + 2) + 2 * field + 6 * 2 * tone + cover;
        assert_eq!(micros(TX_IQ_CALIBRATION_BOUND), calibration);
        // The frequency, three byte writes and three field reads, both
        // phases and the temperature.
        assert_eq!(
            micros(TX_IQ_INIT_BOUND),
            frequency + 6 * command + 2 * calibration + temperature
        );
        assert_eq!(micros(RX_IQ_ESTIMATE_BOUND), estimate);
        assert_eq!(micros(RX_IQ_ADJUSTED_TX_BOUND), 3 * command);
        let cover = 2 * estimate;
        assert_eq!(micros(RX_IQ_COVER_BOUND), cover);
        assert_eq!(micros(RX_IQ_RF_CALIBRATION_BOUND), cover);
        let data = 4 * cover;
        assert_eq!(micros(RX_IQ_DATA_BOUND), data);
        // Two passes of nine force tests, the DC offset and the power's
        // estimate; the first pass's two D-code writes and adjusted
        // coefficient; the data.
        let gain = 2 * (9 * 20 + dco + estimate) + 2 * command + 3 * command + data;
        assert_eq!(micros(RX_IQ_GAIN_BOUND), gain);
        // The frequency, the capacitance's byte, seven RX-on and five
        // TX-off force tests, the loopback's two ends, the search and the
        // work mode's 1 + 2.
        assert_eq!(
            micros(RX_IQ_INIT_BOUND),
            frequency + command + (7 + 5) * 20 + 2 * field + gain + 1 + 2
        );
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
            };
            let sar = |rest: Stack| SarAnswers {
                ready: ReadyAfter::After(0),
                sample: moving_sample as fn(u32) -> u16,
                rest,
            };
            let mut clean =
                JournalLog::new(sar(stack(PbusAnswers::Idle(HostIdle::AtFirstRead), idle())));
            assert!(calibrate(&mut clean).0.is_ok(), "{variant:?}");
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
                let (result, record) = calibrate(&mut log);
                let end = end(&log.accesses());
                assert!(result.is_err(), "{variant:?} {name}");
                if name.starts_with("pbus") {
                    // The environment's exit runs last, every force of it
                    // stuck: the record keeps the exit's site.
                    assert_eq!(
                        record.last().map(|last| last.site),
                        Some(WaitSite::TxCalibrationEnvironment),
                        "{variant:?} {name}"
                    );
                }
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
                // PBUS is back in its work mode and the tone word is given
                // back at every fault, the loopback's enable included: the
                // Loopback form's one level is taken down whole.
                assert_eq!(
                    end.pbus.work_mode_after_last_command,
                    Some(true),
                    "{variant:?} {name}: {end:?}"
                );
                assert_eq!(
                    end.tone_written_back,
                    Some(true),
                    "{variant:?} {name}: {end:?}"
                );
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
        // The transmit path's five TX-off forces: the clean run's last.
        let debug_forces = |accesses: &[Access]| -> Vec<PbusCommand> {
            PbusCommand::of(accesses)
                .into_iter()
                .filter(|command| command.debug)
                .collect()
        };
        let clean_forces = debug_forces(&accesses);
        let tx_off = &clean_forces[clean_forces.len() - 5..];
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
            // The take-down writes every TX-off force past a fault, a
            // fault of these forces included: the last forces in the debug
            // mode are the clean run's.
            let forces = debug_forces(&log.accesses());
            assert_eq!(
                forces.get(forces.len().saturating_sub(5)..),
                Some(tx_off),
                "{name}"
            );
            // PBUS is back in its work mode at every fault of a level.
            assert_eq!(
                end.pbus.work_mode_after_last_command,
                Some(true),
                "{name}: {end:?}"
            );
            // Every fault ends with both clock pairs off, as the clean run
            // does: the one level of the root's status, the receive path
            // and the loopback is taken down whole, the loopback's disable
            // first, even when its set-up failed at an RX-on force or at
            // the loopback's enable.
            assert_eq!(end.clocks, clean_end.clocks, "{name}: {end:?}");
            if rx_on(&name) || loopback_enable(&name) {
                // The correction inside the level never began.
                assert_eq!(
                    end.modes,
                    IqCorrectionModes { rx: None, tx: None },
                    "{name}: {end:?}"
                );
            } else {
                // Every later fault leaves the correction mode as the clean
                // run does.
                assert_eq!(end.modes, clean_end.modes, "{name}: {end:?}");
            }
        }
    }
}

mod order;
