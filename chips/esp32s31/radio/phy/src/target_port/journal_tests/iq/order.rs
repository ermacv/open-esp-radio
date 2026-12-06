//! Each IQ procedure on the journal by its own properties: the force
//! tests, the analog commands, the clocks, the tone, the SAR's and the
//! estimator's accesses, the correction words and the settles, in their
//! order, and each table and threshold from both sides, against what the
//! vendor's procedure does, written out here.

use core::cell::RefCell;

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    AnalogCommand, ClockPairs, EstimatorControl, IqEvent, PbusCommand, ToneEvent, TransmitEvent,
};
use oer_portable_time_virtual::VirtualCounter;

use super::*;
use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

/// A settle, a hold or a poll's bound as a [`Marking`] counter was asked
/// for it: how many accesses the journal held then, and its limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Mark {
    at: usize,
    micros: u32,
}

/// A counter over a run's time, a microsecond a sample, marking each
/// limit it is asked for at its place in the journal.
struct Marking<'a> {
    time: &'a VirtualCounter,
    length: &'a dyn Fn() -> usize,
    marks: RefCell<Vec<Mark>>,
}

impl oer_portable_settle::SettleCounter for Marking<'_> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.marks.borrow_mut().push(Mark {
            at: (self.length)(),
            micros: limit.micros(),
        });
        limit.micros()
    }
    fn sample(&self) -> u32 {
        self.time.sample()
    }
}

impl crate::executor::wait::WaitTally for Marking<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// One step of a run as [`timeline`] reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A force test.
    Force(PbusCommand),
    /// An analog command.
    Analog(AnalogCommand),
    /// A write of the clock pairs.
    Clocks(ClockPairs),
    /// An access of the transmit calibration's words.
    Tx(TransmitEvent),
    /// A write of an IQ word; of the tone's mismatch fields only where
    /// they change.
    Iq(IqEvent),
    /// A write of the estimator's control.
    Estimator(EstimatorControl),
    /// A read of the first tone path's control that no write of it
    /// follows at once: a capture of the word, not a modification's read.
    ToneRead,
    /// A settle, a hold or a poll's bound, of these microseconds.
    Settle(u32),
}

/// The steps of a run, in their order.
fn timeline(accesses: &[Access], marks: &[Mark]) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut marks = marks.iter().peekable();
    // The word's memory begins at zero.
    let mut mismatch = Some(IqEvent::ToneMismatch {
        mode: 0,
        polarity: 0,
    });
    for (index, access) in accesses.iter().enumerate() {
        while let Some(mark) = marks.next_if(|mark| mark.at <= index) {
            steps.push(Step::Settle(mark.micros));
        }
        let one = core::slice::from_ref(access);
        steps.extend(PbusCommand::of(one).into_iter().map(Step::Force));
        steps.extend(AnalogCommand::of(one).into_iter().map(Step::Analog));
        steps.extend(ClockPairs::of(one).into_iter().map(Step::Clocks));
        steps.extend(TransmitEvent::of(one).into_iter().map(Step::Tx));
        for event in IqEvent::of(one) {
            if let IqEvent::ToneMismatch { .. } = event {
                if mismatch == Some(event) {
                    continue;
                }
                mismatch = Some(event);
            }
            steps.push(Step::Iq(event));
        }
        steps.extend(EstimatorControl::of(one).into_iter().map(Step::Estimator));
        let modified = accesses
            .get(index + 1)
            .is_some_and(|next| tone_path_0_control(next) == Some(Direction::Write));
        if tone_path_0_control(access) == Some(Direction::Read) && !modified {
            steps.push(Step::ToneRead);
        }
    }
    steps.extend(marks.map(|mark| Step::Settle(mark.micros)));
    steps
}

/// `run` over the chip's blocks on a fresh journal of `answers`, TSENS
/// acquired: its result, its record and its steps.
fn traced<A: Answers, T>(
    answers: A,
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord, Vec<Step>) {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let length = || log.accesses().len();
    let counter = Marking {
        time: log.time(),
        length: &length,
        marks: RefCell::new(Vec::new()),
    };
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    let marks = counter.marks.into_inner();
    (result, record, timeline(&log.accesses(), &marks))
}

/// As [`traced`], with the tone's writes of the run in their order.
fn traced_tones<A: Answers, T>(
    answers: A,
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, Vec<Step>, Vec<ToneEvent>) {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let length = || log.accesses().len();
    let counter = Marking {
        time: log.time(),
        length: &length,
        marks: RefCell::new(Vec::new()),
    };
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    let marks = counter.marks.into_inner();
    let accesses = log.accesses();
    (
        result,
        timeline(&accesses, &marks),
        ToneEvent::of(&accesses),
    )
}

/// The force test of `value` at `selector` on `path` as published.
fn at(selector: Selector, path: PbusPath, value: u16) -> PbusCommand {
    PbusCommand::from(ForceTest::new(PbusPoint::new(selector, path), value))
}

/// The force tests of `steps`.
fn forces(steps: &[Step]) -> Vec<PbusCommand> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Force(command) => Some(*command),
            _ => None,
        })
        .collect()
}

/// The IQ correction words' writes of `steps`.
fn corrections(steps: &[Step]) -> Vec<IqEvent> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Iq(event @ (IqEvent::TxCorrection { .. } | IqEvent::RxCorrection { .. })) => {
                Some(*event)
            }
            _ => None,
        })
        .collect()
}

/// The TX correction word's coefficients as each write of `steps` left
/// them.
fn tx_coefficients(steps: &[Step]) -> Vec<(i8, i8)> {
    corrections(steps)
        .into_iter()
        .filter_map(|event| match event {
            IqEvent::TxCorrection { gain, phase, .. } => Some((gain, phase)),
            _ => None,
        })
        .collect()
}

/// The RX correction word's coefficients as each write of `steps` left
/// them.
fn rx_coefficients(steps: &[Step]) -> Vec<(i8, i8)> {
    corrections(steps)
        .into_iter()
        .filter_map(|event| match event {
            IqEvent::RxCorrection { gain, phase, .. } => Some((gain, phase)),
            _ => None,
        })
        .collect()
}

/// A write of the tone's first path: armed or not, at `step`, its
/// selector's upper byte `selector`'s over four.
fn path_0(armed: bool, selector: u16, step: u8) -> Step {
    Step::Tx(TransmitEvent::TonePath0 {
        armed,
        step,
        selector_high: (selector / 4) as u8,
    })
}

mod receive {
    use super::*;
    use crate::record::{ExhaustedWait, Transaction};
    use crate::rx::iq::{
        PhyRxIqCoverRequest, PhyRxIqDataRequest, PhyRxIqGainParameters, PhyRxIqInitParameters,
        PhyRxIqRfCalibrationRequest, rx_iq_cover, rx_iq_data, rx_iq_gain, rx_iq_init,
        rx_iq_rf_calibration, rx_iq_total_power,
    };
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
        EstimatorAnswers, EstimatorReady, SignalWords,
    };

    /// The estimator's signal words whose mismatch at exponent 14 (each
    /// word `>> 12`) corrects the gain by `sum - 256` and the phase by
    /// about `difference`: the sums of I and Q `sum` and `512 - sum`, the
    /// difference of I `difference`, of Q zero.
    const fn words(sum: i32, difference: i32) -> [i32; 4] {
        [sum << 12, difference << 12, 0, (512 - sum) << 12]
    }

    /// Estimates ready at their first read, the power accumulator `power`,
    /// the signal words `signal`, the synthesizer locked.
    fn estimating(power: i32, signal: SignalWords) -> EstimatorAnswers<Rest> {
        estimating_when(EstimatorReady::After(0), power, signal)
    }

    fn estimating_when(
        ready: EstimatorReady,
        power: i32,
        signal: SignalWords,
    ) -> EstimatorAnswers<Rest> {
        EstimatorAnswers {
            ready,
            active: 0,
            dc: [0, 0, power],
            signal,
            rest: PbusOver {
                pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
                rest: ReadyAtOnce::new(locked as fn(Address) -> Option<u8>),
            },
        }
    }

    /// The synthesizer's analog answers: locked at its first read, every
    /// other byte zero.
    fn locked(address: Address) -> Option<u8> {
        use crate::analog::i2c::analog_i2c::rfpll::lock_status::LOCK_STATUS;
        (address == LOCK_STATUS.address()).then(|| LOCK_STATUS.insert_truncated(0, 1))
    }

    /// The estimator's control writes and the settles of `steps`.
    fn estimator(steps: &[Step]) -> Vec<Step> {
        steps
            .iter()
            .filter(|step| matches!(step, Step::Estimator(_) | Step::Settle(_)))
            .copied()
            .collect()
    }

    fn control(control: u16, start: bool, measurement: bool) -> Step {
        Step::Estimator(EstimatorControl {
            control,
            start,
            measurement,
        })
    }

    /// One estimate's control writes, its poll ready at once: the control
    /// word's two writes (the journal's word begins at zero), the start,
    /// 1 µs, the measurement; then the measurement off, 1 µs, the start
    /// off.
    fn estimate(value: u16, before: u16) -> Vec<Step> {
        std::vec![
            control(before, false, false),
            control(value, false, false),
            control(value, true, false),
            Step::Settle(1),
            control(value, true, true),
            control(value, true, false),
            Step::Settle(1),
            control(value, false, false),
        ]
    }

    /// `phy_iq_est_enable`, the poll, the read and `phy_iq_est_disable`:
    /// the total power's accumulator `>> 7`, arithmetic; a poll that never
    /// sees ready disables the estimator all the same and answers its
    /// fault, the record keeping the site.
    #[test]
    fn the_total_power_is_one_estimate_whole_its_accumulator_over_128() {
        for (power, expected) in [(0x0123_4580, 0x0002_468b), (-0x100, -2), (0x7f, 0)] {
            let (result, record, steps) = traced(
                estimating(power, SignalWords::Constant([0; 4])),
                |counter, registers, record| {
                    rx_iq_total_power::<RomShortDelay, _>(
                        counter,
                        registers,
                        0x3ff,
                        record,
                        WaitSite::RxIqGain,
                    )
                },
            );
            assert_eq!(result, Ok(expected), "{power:#x}");
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(estimator(&steps), estimate(0x3ff, 0));
        }
        let (result, record, steps) = traced(
            estimating_when(EstimatorReady::Never, 0x100, SignalWords::Constant([0; 4])),
            |counter, registers, record| {
                rx_iq_total_power::<RomShortDelay, _>(
                    counter,
                    registers,
                    0x3ff,
                    record,
                    WaitSite::RxIqGain,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::EstimatorReady));
        assert_eq!(
            record,
            PhyRecord::Exhausted {
                last: ExhaustedWait {
                    site: WaitSite::RxIqGain,
                    transaction: Transaction::EstimatorReady,
                },
                count: core::num::NonZeroU16::MIN,
            }
        );
        // The poll's holds stand between the measurement's enable and its
        // disable; the disable runs whole after them.
        let writes: Vec<Step> = estimator(&steps)
            .into_iter()
            .filter(|step| matches!(step, Step::Estimator(_)))
            .collect();
        assert_eq!(
            writes,
            [
                control(0, false, false),
                control(0x3ff, false, false),
                control(0x3ff, true, false),
                control(0x3ff, true, true),
                control(0x3ff, true, false),
                control(0x3ff, false, false),
            ]
        );
        assert_eq!(
            steps[steps.len() - 3..],
            [
                control(0x3ff, true, false),
                Step::Settle(1),
                control(0x3ff, false, false),
            ]
        );
    }

    /// An estimate reads its result once it is ready and before its
    /// disable; one that never reads ready reads none.
    #[test]
    fn an_estimate_reads_its_result_after_ready_and_before_its_disable() {
        use crate::rx::iq::rx_iq_mismatch;
        use oer_chips_esp32s31_hal::radio::phy::registers::journal::EstimatorReads;
        for (ready, reads) in [(EstimatorReady::After(0), 1), (EstimatorReady::Never, 0)] {
            let mut log = JournalLog::new(estimating_when(
                ready,
                0,
                SignalWords::Constant(words(259, 2)),
            ));
            let (result, _) = on(&mut log, |counter, registers, record| {
                rx_iq_mismatch::<RomShortDelay, _>(
                    counter,
                    registers,
                    0x4000,
                    14,
                    record,
                    WaitSite::RxIqGain,
                )
            });
            assert_eq!(result.is_ok(), reads == 1, "{ready:?}");
            let accesses = log.accesses();
            // The disable's first write: the measurement off after it was
            // on.
            let mut measured = false;
            let disable = accesses
                .iter()
                .position(|access| {
                    EstimatorControl::of(core::slice::from_ref(access))
                        .iter()
                        .any(|write| {
                            let off = measured && !write.measurement;
                            measured |= write.measurement;
                            off
                        })
                })
                .expect("the estimator is disabled");
            assert_eq!(
                (
                    EstimatorReads::of(&accesses[..disable]).measurements,
                    EstimatorReads::of(&accesses[disable..]).measurements,
                ),
                (reads, 0),
                "{ready:?}"
            );
        }
    }

    /// `phy_rxiq_cover_mg_mp`: the estimator's control `1 << exponent` in
    /// 16 bits; two passes of the bounded coefficients written, gain then
    /// phase, and the mismatch measured, the gain moved by its correction
    /// and the phase against its own; the final bounded pair written last.
    #[test]
    fn the_cover_writes_bounded_coefficients_around_two_mismatches() {
        // The field holds the low fifteen bits: `1 << 15` writes zero.
        for (exponent, value) in [(13, 0x2000), (14, 0x4000), (15, 0)] {
            let (_, _, steps) = traced(
                estimating(0, SignalWords::Constant(words(259, 2))),
                |counter, registers, record| {
                    rx_iq_cover::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqCoverRequest {
                            identity: 0,
                            exponent,
                        },
                        record,
                        WaitSite::RxIqGain,
                    )
                },
            );
            let mut expected = estimate(value, 0);
            expected.extend(estimate(value, value));
            assert_eq!(estimator(&steps), expected, "{exponent}");
        }
        for (signal, coefficients, outcome) in [
            // Corrections 3 and 2 a pass.
            (
                words(259, 2),
                [(0, 0), (0, 0), (3, 0), (3, -2), (6, -2), (6, -4)],
                (6, -4),
            ),
            // Corrections 38 and 46: the second pass's gain is bounded to
            // 31 as it is written, the final phase to -63.
            (
                words(296, 40),
                [(0, 0), (0, 0), (31, 0), (31, -46), (31, -46), (31, -63)],
                (31, -63),
            ),
            // Corrections -41 and -33, the bounds from below and above.
            (
                words(216, -40),
                [(0, 0), (0, 0), (-31, 0), (-31, 33), (-31, 33), (-31, 63)],
                (-31, 63),
            ),
        ] {
            let (result, record, steps) = traced(
                estimating(0, SignalWords::Constant(signal)),
                |counter, registers, record| {
                    rx_iq_cover::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqCoverRequest {
                            identity: 4,
                            exponent: 14,
                        },
                        record,
                        WaitSite::RxIqGain,
                    )
                },
            );
            let result = result.expect("the cover ends");
            assert_eq!(
                (result.identity, result.gain, result.phase),
                (4, outcome.0, outcome.1)
            );
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(rx_coefficients(&steps), coefficients, "{signal:?}");
        }
    }

    /// The wide calibration tone at `step` with the selector 0x80: on, the
    /// stop's clear, both selectors, the first path armed; off, the same
    /// with the path disarmed and the stop's last value.
    fn tone(on: bool, step: u8) -> Vec<Step> {
        if !on {
            // SOURCE: ROM `phy_stop_tx_tone(1)`: the paths off, then the
            // stop field; no selector is written.
            return std::vec![
                path_0(false, 0x80, step),
                Step::Tx(TransmitEvent::ToneStop(3))
            ];
        }
        std::vec![
            Step::Tx(TransmitEvent::ToneStop(0)),
            Step::Tx(TransmitEvent::ToneSelectors {
                path_0: 0,
                path_1: 0,
            }),
            Step::Tx(TransmitEvent::ToneSelectors {
                path_0: 0,
                path_1: 0,
            }),
            path_0(on, 0x80, step),
        ]
    }

    /// ROM `phy_start_tx_tone_step(1, …)`'s tone words: the stop field
    /// zero, the DAC scale's two fields zero (the high, then the low, over
    /// `scale`), the compensation's two words zero, the paths armed.
    fn rom_start(scale: u8) -> [ToneEvent; 7] {
        [
            ToneEvent::Stop(0),
            ToneEvent::DacScale {
                high: 0,
                low: scale,
            },
            ToneEvent::DacScale { high: 0, low: 0 },
            ToneEvent::Compensation(0),
            ToneEvent::CompensationAux(0),
            ToneEvent::Path0 { armed: true },
            ToneEvent::Path1 { armed: false },
        ]
    }

    /// ROM `phy_stop_tx_tone(1)`'s: the paths off, the stop field three,
    /// the DAC scale's two fields 0xff; the compensation not written.
    const ROM_STOP: [ToneEvent; 5] = [
        ToneEvent::Path0 { armed: false },
        ToneEvent::Path1 { armed: false },
        ToneEvent::Stop(3),
        ToneEvent::DacScale { high: 0xff, low: 0 },
        ToneEvent::DacScale {
            high: 0xff,
            low: 0xff,
        },
    ];

    /// libphy `phy_start_tx_tone_step_new(1, …)`'s: the stop field zero,
    /// the compensation's two words zero, the paths armed; the DAC scale
    /// not written.
    const LIBRARY_START: [ToneEvent; 5] = [
        ToneEvent::Stop(0),
        ToneEvent::Compensation(0),
        ToneEvent::CompensationAux(0),
        ToneEvent::Path0 { armed: true },
        ToneEvent::Path1 { armed: false },
    ];

    /// libphy `phy_stop_tx_tone_new`'s: the paths off, the stop field
    /// three; neither the compensation nor the DAC scale written.
    const LIBRARY_STOP: [ToneEvent; 3] = [
        ToneEvent::Path0 { armed: false },
        ToneEvent::Path1 { armed: false },
        ToneEvent::Stop(3),
    ];

    /// `phy_rfcal_rxiq`'s tone is the ROM's start and stop pair, word for
    /// word, and so on every way out: a cover's fault takes it down with
    /// the same words. The compensation stays cleared after it.
    #[test]
    fn the_rf_calibration_s_tone_writes_the_rom_s_start_and_stop() {
        for answers in [
            estimating(0, SignalWords::Constant(words(259, 2))),
            estimating_when(
                EstimatorReady::Never,
                0,
                SignalWords::Constant(words(259, 2)),
            ),
        ] {
            let (_, _, events) = traced_tones(answers, |counter, registers, record| {
                rx_iq_rf_calibration::<RomShortDelay, _>(
                    counter,
                    registers,
                    PhyRxIqRfCalibrationRequest {
                        identity: 2,
                        selector: 0x80,
                        attenuation: 0x30,
                        exponent: 14,
                    },
                    record,
                    WaitSite::RxIqGain,
                )
            });
            let mut expected = rom_start(0).to_vec();
            expected.extend(ROM_STOP);
            assert_eq!(events, expected);
        }
    }

    /// `phy_set_rx_gain_cal_iq_new`: each pass's tone is the library's
    /// start and stop pair, and the data's two RF calibrations are the
    /// ROM's, the second's start over the first's stop's DAC scale. No
    /// write restores the compensation: its next writer is the
    /// registration's `ConfigureI2cTxRate`.
    #[test]
    fn the_gain_search_s_tones_write_the_library_s_and_the_rom_s_pairs() {
        for (accumulator, passes) in [(0x0008_0000, 1), (0x0007_ff80, 2)] {
            let (result, _, events) = traced_tones(
                estimating(accumulator, SignalWords::Constant(words(259, 2))),
                |counter, registers, record| {
                    rx_iq_gain::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqGainParameters {
                            pbus_rx_path_value: 0x21,
                            channel_6_dcode: [0x21, 0x1e],
                            loopback_tx_iq: LOOPBACK,
                        },
                        record,
                    )
                },
            );
            result.expect("the search ends");
            let mut expected = Vec::new();
            for _ in 0..passes {
                expected.extend(LIBRARY_START);
                expected.extend(LIBRARY_STOP);
            }
            expected.extend(rom_start(0));
            expected.extend(ROM_STOP);
            expected.extend(rom_start(0xff));
            expected.extend(ROM_STOP);
            assert_eq!(events, expected, "{accumulator:#x}");
        }
    }

    /// `phy_set_lb_txiq_new`: the loopback word's two fields written as
    /// they are, the gain then the phase, before the first tone, with no
    /// analog bus read anywhere in the search.
    #[test]
    fn the_gain_search_writes_the_loopback_word_and_reads_no_d_code() {
        for (word, written) in [
            (LOOPBACK, [(20, 0), (20, 53)]),
            // 0x3b is -5, 0x45 is -59.
            ((0x3b << 7) | 0x45, [(-5, 0), (-5, -59)]),
        ] {
            let (result, _, steps) = traced(
                estimating(0x0008_0000, SignalWords::Constant(words(259, 2))),
                |counter, registers, record| {
                    rx_iq_gain::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqGainParameters {
                            pbus_rx_path_value: 0x21,
                            channel_6_dcode: [0x21, 0x1e],
                            loopback_tx_iq: word,
                        },
                        record,
                    )
                },
            );
            result.expect("the search ends");
            assert_eq!(tx_coefficients(&steps), written, "{word:#x}");
            let first_tone = steps
                .iter()
                .position(|step| {
                    matches!(step, Step::Tx(TransmitEvent::TonePath0 { armed: true, .. }))
                })
                .expect("a tone");
            let last_coefficient = steps
                .iter()
                .rposition(|step| matches!(step, Step::Iq(IqEvent::TxCorrection { .. })))
                .expect("the coefficient is written");
            assert!(last_coefficient < first_tone, "{word:#x}");
            assert!(
                !steps
                    .iter()
                    .any(|step| matches!(step, Step::Analog(AnalogCommand { written: None, .. }))),
                "{word:#x}"
            );
        }
    }

    /// The tone's steps of `steps`.
    fn tones(steps: &[Step]) -> Vec<Step> {
        steps
            .iter()
            .filter(|step| {
                matches!(
                    step,
                    Step::Tx(
                        TransmitEvent::ToneStop(_)
                            | TransmitEvent::ToneSelectors { .. }
                            | TransmitEvent::TonePath0 { .. }
                    )
                )
            })
            .copied()
            .collect()
    }

    fn rf_calibration(
        answers: EstimatorAnswers<Rest>,
    ) -> (
        Result<crate::rx::iq::PhyRxIqRfCalibrationOutcome, PhyFault>,
        Vec<Step>,
    ) {
        let (result, _, steps) = traced(answers, |counter, registers, record| {
            rx_iq_rf_calibration::<RomShortDelay, _>(
                counter,
                registers,
                PhyRxIqRfCalibrationRequest {
                    identity: 2,
                    selector: 0x80,
                    attenuation: 0x30,
                    exponent: 14,
                },
                record,
                WaitSite::RxIqGain,
            )
        });
        (result, steps)
    }

    /// `phy_rfcal_rxiq`: the calibration mode first, then the wide tone
    /// on, the cover inside it, the tone off; a cover's fault turns the
    /// tone off all the same.
    #[test]
    fn the_rf_calibration_runs_the_cover_inside_the_tone() {
        let (result, steps) = rf_calibration(estimating(0, SignalWords::Constant(words(259, 2))));
        assert_eq!(result.map(|outcome| outcome.coefficient), Ok([6, -4]));
        assert_eq!(
            steps.first(),
            Some(&Step::Iq(IqEvent::RxCorrection {
                gain: 0,
                phase: 0,
                low: true,
                high: false,
            }))
        );
        let mut expected = tone(true, 0x30);
        expected.extend(tone(false, 0x30));
        assert_eq!(tones(&steps), expected);
        let on = steps
            .iter()
            .position(|step| *step == path_0(true, 0x80, 0x30))
            .expect("the tone is on");
        let off = steps
            .iter()
            .position(|step| *step == path_0(false, 0x80, 0x30))
            .expect("the tone is off");
        let inside = |step: &Step| {
            matches!(
                step,
                Step::Estimator(_) | Step::Iq(IqEvent::RxCorrection { .. })
            )
        };
        assert!(
            steps[1..on]
                .iter()
                .all(|step| !matches!(step, Step::Estimator(_)))
        );
        assert_eq!(steps[off..].iter().filter(|step| inside(step)).count(), 0);
        let (result, steps) = rf_calibration(estimating_when(
            EstimatorReady::Never,
            0,
            SignalWords::Constant(words(259, 2)),
        ));
        assert_eq!(result, Err(PhyFault::EstimatorReady));
        assert_eq!(tones(&steps), expected);
        assert_eq!(steps.last(), Some(&Step::Tx(TransmitEvent::ToneStop(3))));
    }

    /// `phy_get_rfcal_rxiq_data`: up to four RF calibrations at exponent
    /// 14 and the request's attenuation; two in a row within one of each
    /// other (a difference of 1, not of 2) end it with their rounded mean;
    /// otherwise the four's rounded mean, packed gain over phase.
    #[test]
    fn the_data_ends_at_two_calibrations_within_one_or_at_four() {
        let a = words(259, 2);
        let dip = |low| SignalWords::Dip {
            words: a,
            low,
            from: 3,
            count: 1,
        };
        for (signal, gain, phase, attempts, converged) in [
            // (6, -4) twice.
            (SignalWords::Constant(a), 6, -4, 2, true),
            // (6, -4), then (7, -4): the gain within one; (13 + 1) >> 1.
            (dip(words(260, 2)), 7, -4, 2, true),
            // (6, -4), then (6, -5): the phase within one; (-9 + 1) >> 1.
            (dip(words(259, 3)), 6, -4, 2, true),
            // (6, -4), (8, -4), (6, -4), (6, -4): a gain two apart goes on.
            (dip(words(261, 2)), 6, -4, 4, true),
            // (6, -4), (6, -6), (6, -4), (6, -4): a phase two apart too.
            (dip(words(259, 4)), 6, -4, 4, true),
            // (6, -4), (10, -4) in turn: (32 + 2) >> 2 and (-16 + 2) >> 2.
            (SignalWords::InPairs(a, words(261, 2)), 8, -4, 4, false),
            // (0, 0) twice: the first calibration is never near the zero
            // before it; the second is.
            (SignalWords::Constant(words(256, 0)), 0, 0, 2, true),
            // (6, -4), (10, -4), (8, -4), (6, -4): the gains' sum 30 rounds
            // up at the half, (30 + 2) >> 2.
            (
                SignalWords::Dip {
                    words: a,
                    low: words(261, 2),
                    from: 2,
                    count: 3,
                },
                8,
                -4,
                4,
                false,
            ),
        ] {
            let (result, record, steps) =
                traced(estimating(0, signal), |counter, registers, record| {
                    rx_iq_data::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqDataRequest {
                            selector: 0x80,
                            attenuation: 0x24,
                        },
                        record,
                        WaitSite::RxIqGain,
                    )
                });
            let outcome = result.expect("the data ends");
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(
                (
                    outcome.gain,
                    outcome.phase,
                    outcome.attempts,
                    outcome.converged
                ),
                (gain, phase, attempts, converged),
                "{signal:?}"
            );
            assert_eq!(
                outcome.coefficient,
                (u16::from(gain as u8) << 8) | u16::from(phase as u8)
            );
            let estimates = steps
                .iter()
                .filter(|step| {
                    matches!(
                        step,
                        Step::Estimator(EstimatorControl {
                            start: true,
                            measurement: true,
                            ..
                        })
                    )
                })
                .count();
            assert_eq!(estimates, 2 * usize::from(attempts));
            assert!(
                steps.iter().all(|step| match step {
                    Step::Estimator(write) => write.control == 0x4000 || write.control == 0,
                    Step::Tx(TransmitEvent::TonePath0 { step, .. }) => *step == 0x24,
                    _ => true,
                }),
                "{signal:?}"
            );
        }
    }

    /// The loopback TX-IQ word: the gain 20 over the phase 53.
    const LOOPBACK: u16 = 0x0a35;

    /// The loopback's seven gain forces of the receive search at the
    /// baseband gain `baseband`.
    fn loopback_gain(baseband: u16) -> [PbusCommand; 7] {
        [
            at(Selector::RftxA, PbusPath::Second, 1),
            at(Selector::RftxA, PbusPath::First, 0x83),
            at(Selector::RftxB, PbusPath::First, 0x1c0),
            at(Selector::Rfrx, PbusPath::First, 0x43),
            at(Selector::Rfrx, PbusPath::Second, 0x21),
            at(Selector::Bb, PbusPath::First, 0x1f9),
            at(Selector::Bb, PbusPath::Second, baseband),
        ]
    }

    /// `phy_set_rx_gain_cal_iq_new(0, …)`: the window's power is above 0xfff
    /// and at most 0x20000. Inside it one pass; below it a second pass
    /// 0x18 lower; above it a second pass at the baseband gain zero. The
    /// first pass alone writes channel six's D-codes and the loopback TX
    /// coefficient, gain then phase; every pass ends with the tone's two
    /// forces and the power inside the tone; the data follows at the
    /// search's attenuation.
    #[test]
    fn the_gain_search_takes_one_pass_inside_its_window_and_two_outside() {
        for (accumulator, passes, attenuation, baseband) in [
            // 0xfff.
            (0x0007_ff80, 2, 0x18, 0x20),
            // 0x1000.
            (0x0008_0000, 1, 0x30, 0x20),
            // 0x20000.
            (0x0100_0000, 1, 0x30, 0x20),
            // 0x20001.
            (0x0100_0080, 2, 0x30, 0),
        ] {
            let (result, record, steps) = traced(
                estimating(accumulator, SignalWords::Constant(words(259, 2))),
                |counter, registers, record| {
                    rx_iq_gain::<RomShortDelay, _>(
                        counter,
                        registers,
                        PhyRxIqGainParameters {
                            pbus_rx_path_value: 0x21,
                            channel_6_dcode: [0x21, 0x1e],
                            loopback_tx_iq: LOOPBACK,
                        },
                        record,
                    )
                },
            );
            let outcome = result.expect("the search ends");
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(
                (
                    outcome.attenuation,
                    outcome.baseband_gain,
                    outcome.rf_attempts
                ),
                (attenuation, baseband, 2),
                "{accumulator:#x}"
            );
            assert_eq!(outcome.coefficient, 0x06fc);
            // Run alone, outside the root's receive path, the forces leave
            // PBUS's debug bit as the journal's word begins: clear.
            let forces: Vec<PbusCommand> = forces(&steps)
                .into_iter()
                .map(|force| PbusCommand {
                    debug: true,
                    ..force
                })
                .collect();
            let mut expected = Vec::new();
            for pass in 0..passes {
                let gain = if pass == 0 { 0x20 } else { baseband };
                expected.extend(loopback_gain(u16::from(gain)));
            }
            let searched: Vec<PbusCommand> = forces
                .iter()
                .copied()
                .filter(|force| {
                    loopback_gain(0x20).contains(force) || loopback_gain(0).contains(force)
                })
                .filter(|force| *force != at(Selector::Bb, PbusPath::First, 0x1f9))
                .collect();
            expected.retain(|force| *force != at(Selector::Bb, PbusPath::First, 0x1f9));
            assert_eq!(searched, expected, "{accumulator:#x}");
            let tone_forces = forces
                .iter()
                .filter(|force| {
                    **force == at(Selector::Bb, PbusPath::First, 0)
                        || **force == at(Selector::Bb, PbusPath::First, 0x1f9)
                })
                .count();
            // A pass's loopback and its tone force 0x1f9, the tone's
            // first force zero.
            assert_eq!(tone_forces, 3 * passes, "{accumulator:#x}");
            let dcodes = steps
                .iter()
                .filter(|step| {
                    matches!(
                        step,
                        Step::Analog(AnalogCommand {
                            written: Some(0x61 | 0x5e),
                            ..
                        })
                    )
                })
                .count();
            assert_eq!(dcodes, 2);
            assert_eq!(tx_coefficients(&steps), [(20, 0), (20, 53)]);
            // The search's tones, then the data's two calibrations.
            let tones: Vec<u8> = steps
                .iter()
                .filter_map(|step| match step {
                    Step::Tx(TransmitEvent::TonePath0 {
                        armed: true, step, ..
                    }) => Some(*step),
                    _ => None,
                })
                .collect();
            let mut expected = std::vec![0x30];
            if passes == 2 {
                expected.push(if baseband == 0 { 0x30 } else { 0x18 });
            }
            expected.extend([attenuation, attenuation]);
            assert_eq!(tones, expected, "{accumulator:#x}");
            // Each pass's power at the estimator's control 0x3ff.
            let powers = steps
                .iter()
                .filter(|step| {
                    **step
                        == Step::Estimator(EstimatorControl {
                            control: 0x3ff,
                            start: true,
                            measurement: true,
                        })
                })
                .count();
            assert_eq!(powers, passes, "{accumulator:#x}");
        }
        // A zero D-code writes neither.
        let (_, _, steps) = traced(
            estimating(0x0008_0000, SignalWords::Constant(words(259, 2))),
            |counter, registers, record| {
                rx_iq_gain::<RomShortDelay, _>(
                    counter,
                    registers,
                    PhyRxIqGainParameters {
                        pbus_rx_path_value: 0x21,
                        channel_6_dcode: [0x21, 0],
                        loopback_tx_iq: LOOPBACK,
                    },
                    record,
                )
            },
        );
        assert!(!steps.iter().any(|step| matches!(
            step,
            Step::Analog(AnalogCommand {
                written: Some(0x61 | 0x40),
                ..
            })
        )));
    }

    /// The search's DC offset begins at I and Q 0x100, and the second
    /// pass's begins where the first pass's ended.
    #[test]
    fn the_gain_search_carries_its_dc_offset_into_its_second_pass() {
        let answers = EstimatorAnswers {
            // An I and a Q of (0x004e_2500 >> 6) / 0xfa1 = 20 and -20,
            // outside the offset's threshold.
            dc: [0x004e_2500, -0x004e_2500, 0x0007_ff80],
            ..estimating(0x0007_ff80, SignalWords::Constant(words(259, 2)))
        };
        let (result, record, steps) = traced(answers, |counter, registers, record| {
            rx_iq_gain::<RomShortDelay, _>(
                counter,
                registers,
                PhyRxIqGainParameters {
                    pbus_rx_path_value: 0x21,
                    channel_6_dcode: [0x21, 0x1e],
                    loopback_tx_iq: LOOPBACK,
                },
                record,
            )
        });
        result.expect("the search ends");
        assert_eq!(record, PhyRecord::Clean);
        let forces: Vec<PbusCommand> = forces(&steps)
            .into_iter()
            .map(|force| PbusCommand {
                debug: true,
                ..force
            })
            .collect();
        let is = |force: &PbusCommand, selector: Selector, path: PbusPath| {
            PbusCommand { value: 0, ..*force } == at(selector, path, 0)
        };
        // Each DC offset's set-up: its I and Q, then both second paths at
        // 0x100.
        let setups: Vec<usize> = (0..forces.len().saturating_sub(3))
            .filter(|&index| {
                forces[index + 2] == at(Selector::DcoA, PbusPath::Second, 0x100)
                    && forces[index + 3] == at(Selector::DcoB, PbusPath::Second, 0x100)
                    && is(&forces[index], Selector::DcoA, PbusPath::First)
            })
            .collect();
        let pair = |index: usize| (forces[index].value, forces[index + 1].value);
        let [first, second] = setups[..] else {
            panic!("two passes: {setups:?}");
        };
        assert_eq!(pair(first), (0x100, 0x100));
        // The first pass's twelve rounds move I down and Q up by 20 each:
        // the second pass begins at 256 - 240 and 256 + 240.
        assert_eq!(pair(second), (16, 496));
    }

    /// The steps that mark the root's levels: force tests, analog
    /// commands, clocks, PBUS's mode, and the correction words' writes
    /// that change their mode bits.
    fn levels(steps: &[Step]) -> Vec<Step> {
        let mut rx = None;
        let mut tx = None;
        steps
            .iter()
            .filter(|step| match step {
                Step::Force(_) | Step::Analog(_) | Step::Clocks(_) => true,
                Step::Tx(TransmitEvent::PbusMode { .. }) => true,
                Step::Iq(IqEvent::RxCorrection { low, high, .. }) => {
                    let changed = rx != Some((*low, *high));
                    rx = Some((*low, *high));
                    changed
                }
                Step::Iq(IqEvent::TxCorrection { low, high, .. }) => {
                    let changed = tx != Some((*low, *high));
                    tx = Some((*low, *high));
                    changed
                }
                _ => false,
            })
            .copied()
            .collect()
    }

    /// `phy_rxiq_cal_init(0, …, 0)`: the TX capacitance's third byte with
    /// its two top bits after the frequency; the root's status (the RX
    /// clock pair on); the receive path (PBUS's debug mode, its seven
    /// forces); the loopback (its field, its clocks); the correction mode;
    /// the search; then the correction mode's end, the loopback off, the
    /// transmit path's five forces, PBUS's work mode. The four
    /// coefficients, the first the search's, are converted: bits 8 to 13
    /// down to 7 to 12 over the low seven.
    #[test]
    fn the_root_nests_its_levels_and_converts_its_coefficients() {
        let (result, record, steps) = traced(
            estimating(0x0080_0000, SignalWords::Constant(words(259, 2))),
            |counter, registers, record| {
                rx_iq_init::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    PhyRxIqInitParameters {
                        crystal_selector: 0,
                        pbus_rx_path_value: 0x21,
                        capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
                        channel_6_dcode: [0x21, 0x1e],
                        loopback_tx_iq: LOOPBACK,
                        coefficients: [0, 0xffff, 0x0080, 0x007f],
                    },
                    record,
                )
            },
        );
        let outcome = result.expect("the root ends");
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(outcome.current_channel, 6);
        assert_eq!(outcome.gain.coefficient, 0x06fc);
        assert_eq!(outcome.coefficients, [0x037c, 0x1fff, 0, 0x7f]);
        let levels = levels(&steps);
        let begin = levels
            .iter()
            .position(|step| {
                matches!(
                    step,
                    Step::Analog(AnalogCommand {
                        written: Some(0xd3),
                        ..
                    })
                )
            })
            .expect("the capacitance's byte is written");
        let levels = &levels[begin..];
        use crate::analog::i2c::analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE;
        let loopback = TX_IQ_LOOPBACK_ENABLE.address();
        let mut set_up = std::vec![
            levels[0],
            Step::Clocks(ClockPairs {
                rx: None,
                tx: Some(PhyClockPair::Disabled),
            }),
            Step::Clocks(ClockPairs {
                rx: Some(PhyClockPair::Enabled),
                tx: Some(PhyClockPair::Disabled),
            }),
            Step::Tx(TransmitEvent::PbusMode { work: false }),
        ];
        set_up.extend(
            [
                at(Selector::RftxA, PbusPath::First, 0),
                at(Selector::RftxA, PbusPath::Second, 1),
                at(Selector::RftxB, PbusPath::First, 0),
                at(Selector::Rfrx, PbusPath::First, 0x40),
                at(Selector::Rfrx, PbusPath::Second, 0x21),
                at(Selector::Bb, PbusPath::First, 0x189),
                at(Selector::Bb, PbusPath::Second, 0),
            ]
            .map(Step::Force),
        );
        set_up.extend([
            Step::Analog(AnalogCommand {
                address: loopback,
                written: None,
            }),
            Step::Analog(AnalogCommand {
                address: loopback,
                written: Some(TX_IQ_LOOPBACK_ENABLE.insert_truncated(0, 1)),
            }),
            Step::Clocks(ClockPairs {
                rx: Some(PhyClockPair::Enabled),
                tx: Some(PhyClockPair::Enabled),
            }),
            Step::Clocks(ClockPairs {
                rx: Some(PhyClockPair::Enabled),
                tx: Some(PhyClockPair::Enabled),
            }),
            Step::Iq(IqEvent::RxCorrection {
                gain: 0,
                phase: 0,
                low: true,
                high: false,
            }),
            Step::Iq(IqEvent::TxCorrection {
                gain: 0,
                phase: 0,
                low: true,
                high: false,
            }),
        ]);
        assert_eq!(levels[..set_up.len()], set_up[..]);
        let mut take_down = std::vec![
            Step::Iq(IqEvent::RxCorrection {
                gain: 6,
                phase: -4,
                low: true,
                high: true,
            }),
            Step::Iq(IqEvent::TxCorrection {
                gain: 20,
                phase: 53,
                low: true,
                high: true,
            }),
            Step::Iq(IqEvent::RxCorrection {
                gain: 6,
                phase: -4,
                low: false,
                high: true,
            }),
            // The correction's end leaves the root status's RX clock pair.
            Step::Clocks(ClockPairs {
                rx: None,
                tx: Some(PhyClockPair::Enabled),
            }),
            Step::Analog(AnalogCommand {
                address: loopback,
                written: None,
            }),
            Step::Analog(AnalogCommand {
                address: loopback,
                written: Some(TX_IQ_LOOPBACK_ENABLE.insert_truncated(0, 0)),
            }),
            Step::Clocks(ClockPairs {
                rx: None,
                tx: Some(PhyClockPair::Disabled),
            }),
            Step::Clocks(ClockPairs {
                rx: Some(PhyClockPair::Disabled),
                tx: Some(PhyClockPair::Disabled),
            }),
        ];
        take_down.extend(
            [
                at(Selector::RftxA, PbusPath::First, 0),
                at(Selector::RftxB, PbusPath::First, 0),
                at(Selector::Bb, PbusPath::First, 0),
                at(Selector::Bb, PbusPath::Second, 0),
                at(Selector::Rfrx, PbusPath::First, 0),
            ]
            .map(Step::Force),
        );
        take_down.push(Step::Tx(TransmitEvent::PbusMode { work: true }));
        assert_eq!(levels[levels.len() - take_down.len()..], take_down[..]);
    }

    /// `phy_rxiq_cal_init` begins with the direct frequency 0x985, as the
    /// synthesizer's procedure alone writes it.
    #[test]
    fn the_root_begins_at_the_frequency_0x985() {
        let answers = || estimating(0x0080_0000, SignalWords::Constant(words(259, 2)));
        let (_, _, frequency) = traced(answers(), |counter, registers, record| {
            crate::analog::rfpll::set_frequency::<RomShortDelay, _>(
                counter,
                registers,
                crate::analog::rfpll::RfpllFrequencyRequest {
                    crystal_selector: 0,
                    frequency_code: 0x985,
                    offset: 0,
                },
                record,
                WaitSite::RxIqInitFrequency,
            )
        });
        let (result, record, steps) = traced(answers(), |counter, registers, record| {
            rx_iq_init::<RomShortDelay, _, _>(
                counter,
                registers,
                PhyRxIqInitParameters {
                    crystal_selector: 0,
                    pbus_rx_path_value: 0x21,
                    capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
                    channel_6_dcode: [0x21, 0x1e],
                    loopback_tx_iq: LOOPBACK,
                    coefficients: [0; 4],
                },
                record,
            )
        });
        result.expect("the root ends");
        assert_eq!(record, PhyRecord::Clean);
        assert!(!frequency.is_empty());
        assert_eq!(steps[..frequency.len()], frequency[..]);
    }

    /// The RX root's TX capacitance byte carries its two top bits set,
    /// whatever the parameter's third byte holds there.
    #[test]
    fn the_root_s_capacitance_byte_sets_its_two_top_bits() {
        use crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low;
        let (result, _, steps) = traced(
            estimating(0x0080_0000, SignalWords::Constant(words(259, 2))),
            |counter, registers, record| {
                rx_iq_init::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    PhyRxIqInitParameters {
                        crystal_selector: 0,
                        pbus_rx_path_value: 0x21,
                        capacitance: [0x11, 0x12, 0x93, 0x14, 0x15, 0x16],
                        channel_6_dcode: [0x21, 0x1e],
                        loopback_tx_iq: LOOPBACK,
                        coefficients: [0; 4],
                    },
                    record,
                )
            },
        );
        result.expect("the root ends");
        let written: Vec<Option<u8>> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Analog(command) if command.address == tx_capacitor_low::ADDRESS => {
                    Some(command.written)
                }
                _ => None,
            })
            .collect();
        assert_eq!(written, [Some(0xd3)]);
    }
}
