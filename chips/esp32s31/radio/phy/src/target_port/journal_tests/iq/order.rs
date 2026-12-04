//! Each IQ procedure on the journal by its own properties: the force
//! tests, the analog commands, the clocks, the tone, the SAR's and the
//! estimator's accesses, the correction words and the settles, in their
//! order, and each table and threshold from both sides, against what the
//! vendor's procedure does, written out here.

use core::cell::{Cell, RefCell};

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    AnalogCommand, ClockPairs, EstimatorControl, IqEvent, PbusCommand, ToneEvent, TransmitEvent,
};
use oer_portable_time::Instant;

use super::*;
use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

/// A settle, a hold or a poll's bound as a [`Marking`] counter was asked
/// for it: how many accesses the journal held then, and its limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Mark {
    at: usize,
    micros: u32,
}

/// A counter whose time moves a microsecond at each sample, marking each
/// limit it is asked for at its place in the journal.
struct Marking<'a> {
    micros: Cell<u64>,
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
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        crate::executor::test_clock::sample_at(Instant::from_micros(micros))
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
        micros: Cell::new(0),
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
        micros: Cell::new(0),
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

/// The count of SAR results `steps` read: the tone conversions.
fn conversions(steps: &[Step]) -> usize {
    steps
        .iter()
        .filter(|step| **step == Step::Tx(TransmitEvent::SarSample))
        .count()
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

/// One tone conversion ready at its first read, the tone's first path at
/// `step` with `selector`: the arm, 1 µs, the trigger's pulse, 2 µs, the
/// read, the arm cleared if `cleared`, and the result read.
fn conversion(selector: u16, step: u8, cleared: bool) -> Vec<Step> {
    let mut steps = std::vec![
        path_0(true, selector, step),
        Step::Settle(1),
        Step::Tx(TransmitEvent::SarTrigger(false)),
        Step::Tx(TransmitEvent::SarTrigger(true)),
        Step::Settle(2),
        Step::Tx(TransmitEvent::SarReady),
    ];
    if cleared {
        steps.push(path_0(false, selector, step));
    }
    steps.push(Step::Tx(TransmitEvent::SarSample));
    steps
}

/// The transmit path's answers, every conversion ready at its first
/// read, its sample as `sample` gives it by the conversions before.
fn sampled<S: Fn(u32) -> u16>(sample: S) -> SarAnswers<Rest, S> {
    SarAnswers {
        ready: ReadyAfter::After(0),
        sample,
        rest: rest(),
    }
}

/// The SAR sample whose linear power's pass, against [`REFERENCE_CODES`]
/// (a reference of 0x140), is `signal << 10 / 0x140`: the signal 39
/// below it.
const fn sample_of_signal(signal: u16) -> u16 {
    signal + 39
}

mod transmit {
    use super::*;
    use crate::tx::iq::{
        PhyTxIqCalibrationRequest, PhyTxIqCalibrationVariant, PhyTxIqCoverRequest,
        PhyTxIqInitParameters, PhyTxIqMisPowerRequest, tx_iq_calibration, tx_iq_cover, tx_iq_init,
        tx_iq_linear_power, tx_iq_loopback, tx_iq_mis_power,
    };
    use oer_chips_esp32s31_hal::types::TxIqMismatchPolarity;

    /// `phy_txtone_linear_pwr`: two passes of two conversions, each pass's
    /// signal over the reference `<< 10`, summed in 16 bits; a zero
    /// reference counts as one.
    #[test]
    fn the_linear_power_sums_two_passes_of_the_signal_over_the_reference() {
        for (codes, signal, power) in [
            // 40 << 10 / 0x140 = 128, two passes.
            (REFERENCE_CODES, 40, 256),
            // 45 << 10 / 0x140 = 144.
            (REFERENCE_CODES, 45, 288),
            // A zero reference is one: 61 << 10 = 62 464 keeps its low 16
            // bits, -3 072, and the two passes wrap to -6 144.
            ([0x40, 0x40], 61, -6144),
        ] {
            for cleared in [false, true] {
                let (result, record, steps) = traced(
                    sampled(|_| sample_of_signal(signal)),
                    |counter, registers, record| {
                        tx_iq_linear_power::<RomShortDelay, _>(
                            counter,
                            registers,
                            codes,
                            crate::tx::calibration::tone_arm(cleared),
                            record,
                            WaitSite::TxIq,
                        )
                    },
                );
                assert_eq!(result, Ok(power), "{codes:?} {signal}");
                assert_eq!(record, PhyRecord::Clean);
                assert_eq!(steps, conversion(0, 0, cleared).repeat(4));
            }
        }
    }

    fn mismatch(polarity: TxIqMismatchPolarity) -> PhyTxIqMisPowerRequest {
        PhyTxIqMisPowerRequest {
            identity: 5,
            polarity,
            attenuation: 0x2c,
            selector: 0x81,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    /// `phy_txiq_get_mis_pwr`: the first path armed at the attenuation
    /// with the mismatch mode 5 and the polarity's first image (4 inverted,
    /// 0 normal), the selectors' low bits, 2 µs, a linear power; then the
    /// polarity's second image (8 inverted, 1 normal), 2 µs, a linear
    /// power.
    #[test]
    fn the_mismatch_power_measures_each_polarity_image_after_two_microseconds() {
        for (polarity, first, second) in [
            (TxIqMismatchPolarity::Inverted, 4, 8),
            (TxIqMismatchPolarity::Normal, 0, 1),
        ] {
            let request = mismatch(polarity);
            let samples = |conversion: u32| sample_of_signal(if conversion < 4 { 40 } else { 45 });
            let (result, record, steps) = traced(sampled(samples), |counter, registers, record| {
                tx_iq_mis_power::<RomShortDelay, _>(
                    counter,
                    registers,
                    request,
                    record,
                    WaitSite::TxIq,
                )
            });
            assert_eq!(
                result.map(|outcome| outcome.power),
                Ok([256, 288]),
                "{polarity:?}"
            );
            assert_eq!(record, PhyRecord::Clean);
            let mut expected = std::vec![
                path_0(true, 0x81, 0x2c),
                Step::Iq(IqEvent::ToneMismatch {
                    mode: 5,
                    polarity: first,
                }),
                Step::Tx(TransmitEvent::ToneSelectors {
                    path_0: 1,
                    path_1: 0,
                }),
                Step::Settle(2),
            ];
            expected.extend(conversion(0x81, 0x2c, true).repeat(4));
            expected.extend([
                path_0(false, 0x81, 0x2c),
                Step::Iq(IqEvent::ToneMismatch {
                    mode: 5,
                    polarity: second,
                }),
                Step::Settle(2),
            ]);
            expected.extend(conversion(0x81, 0x2c, true).repeat(4));
            assert_eq!(steps, expected, "{polarity:?}");
        }
    }

    /// `phy_txiq_cover`: seven iterations; each writes the gain, then the
    /// phase, then measures the inverted polarity 12 below the attenuation
    /// and the normal at it. The first three move the coefficients by
    /// their corrections; the last four sum them, and their rounded
    /// quarter moves the coefficients last, bounded to ±31 and ±63.
    #[test]
    fn the_cover_moves_three_times_then_by_the_rounded_average_of_four() {
        // Each iteration's sixteen conversions: the inverted polarity's
        // pair 256, 288 (a gain correction of 8), then the normal's 288,
        // 256 (a phase correction of 15).
        let samples = |conversion: u32| {
            let signal = match conversion % 16 {
                0..=3 | 12..=15 => 40,
                _ => 45,
            };
            sample_of_signal(signal)
        };
        let request = PhyTxIqCoverRequest {
            identity: 1,
            attenuation: 0x30,
            selector: 0x80,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: false,
        };
        let (result, record, steps) = traced(sampled(samples), |counter, registers, record| {
            tx_iq_cover::<RomShortDelay, _>(counter, registers, request, record, WaitSite::TxIq)
        });
        let outcome = result.expect("the cover ends");
        // -24 less (4 × 8 + 2) >> 2 = 8 is -32, bounded to -31; -45 less
        // (4 × 15 + 2) >> 2 = 15 is -60.
        assert_eq!(
            (outcome.gain, outcome.phase, outcome.iterations),
            (-31, -60, 7)
        );
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(
            tx_coefficients(&steps),
            [
                (0, 0),
                (0, 0),
                (-8, 0),
                (-8, -15),
                (-16, -15),
                (-16, -30),
                (-24, -30),
                (-24, -45),
                (-24, -45),
                (-24, -45),
                (-24, -45),
                (-24, -45),
                (-24, -45),
                (-24, -45),
                (-31, -45),
                (-31, -60),
            ]
        );
        assert_eq!(conversions(&steps), 7 * 16);
        // Each iteration's two mismatch powers: the inverted 12 below.
        let attenuations: Vec<u8> = steps
            .iter()
            .zip(steps.iter().skip(1))
            .filter_map(|pair| match pair {
                (
                    Step::Tx(TransmitEvent::TonePath0 { step, .. }),
                    Step::Iq(IqEvent::ToneMismatch {
                        polarity: 4 | 0, ..
                    }),
                ) => Some(*step),
                _ => None,
            })
            .collect();
        assert_eq!(attenuations, [0x24, 0x30].repeat(7));
        // The gain's power is the inverted polarity's (first image 4), the
        // phase's the normal's (first image 0).
        let polarities: Vec<(u8, u8)> = steps
            .iter()
            .zip(steps.iter().skip(1))
            .filter_map(|pair| match pair {
                (
                    Step::Tx(TransmitEvent::TonePath0 { step, .. }),
                    Step::Iq(IqEvent::ToneMismatch {
                        polarity: polarity @ (4 | 0),
                        ..
                    }),
                ) => Some((*step, *polarity)),
                _ => None,
            })
            .collect();
        assert_eq!(polarities, [(0x24, 4), (0x30, 0)].repeat(7));
    }

    /// `phy_txiq_cover`'s average: the last four gain corrections 2, 0, 0,
    /// 0 sum to 2, whose rounded quarter `(2 + 2) >> 2` is 1; the first
    /// three move nothing.
    #[test]
    fn the_cover_rounds_its_average_at_the_half() {
        // Every image at the signal 40 (a power of 256) but the fourth
        // iteration's inverted second image, at 41 (262): a gain
        // correction of (6 * 0x800 / 256 + 0x10) >> 5 = 2.
        let samples = |conversion: u32| {
            sample_of_signal(if (52..56).contains(&conversion) {
                41
            } else {
                40
            })
        };
        let request = PhyTxIqCoverRequest {
            identity: 1,
            attenuation: 0x30,
            selector: 0x80,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: false,
        };
        let (result, record, _) = traced(sampled(samples), |counter, registers, record| {
            tx_iq_cover::<RomShortDelay, _>(counter, registers, request, record, WaitSite::TxIq)
        });
        let outcome = result.expect("the cover ends");
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!((outcome.gain, outcome.phase), (-1, 0));
    }

    /// `phy_loopback_mode_en`: the loopback's enable field, then the TX and
    /// the RX clock pairs in the same state.
    #[test]
    fn the_loopback_writes_its_field_then_both_clock_pairs() {
        use crate::analog::i2c::analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE;
        let address = TX_IQ_LOOPBACK_ENABLE.address();
        for state in [PhyClockPair::Enabled, PhyClockPair::Disabled] {
            let (result, _, steps) = traced(sampled(|_| 0), |counter, registers, record| {
                tx_iq_loopback(counter, registers, state, record, WaitSite::TxIqField)
            });
            assert_eq!(result, Ok(()));
            let write = steps
                .iter()
                .find_map(|step| match step {
                    Step::Analog(command) if command.written.is_some() => Some(*command),
                    _ => None,
                })
                .expect("the field is written");
            let enabled = write
                .written
                .map(|byte| TX_IQ_LOOPBACK_ENABLE.extract(byte) != 0);
            assert_eq!(enabled, Some(state == PhyClockPair::Enabled));
            assert_eq!(
                steps
                    .iter()
                    .filter(|step| !matches!(step, Step::Settle(_)))
                    .copied()
                    .collect::<Vec<_>>(),
                [
                    Step::Analog(AnalogCommand {
                        address,
                        written: None
                    }),
                    Step::Analog(write),
                    Step::Clocks(ClockPairs {
                        rx: Some(PhyClockPair::Disabled),
                        tx: Some(state),
                    }),
                    Step::Clocks(ClockPairs {
                        rx: Some(state),
                        tx: Some(state),
                    }),
                ],
                "{state:?}"
            );
        }
    }

    /// The steps of a run that mark its levels: force tests, analog
    /// commands, clocks, PBUS's mode, the tone word's read and the TX
    /// correction's mode changes.
    fn outline(steps: &[Step]) -> Vec<Step> {
        let mut modes = None;
        steps
            .iter()
            .filter(|step| match step {
                Step::Force(_) | Step::Analog(_) | Step::Clocks(_) | Step::ToneRead => true,
                Step::Tx(TransmitEvent::PbusMode { .. }) => true,
                Step::Iq(IqEvent::TxCorrection { low, high, .. }) => {
                    let changed = modes != Some((*low, *high));
                    modes = Some((*low, *high));
                    changed
                }
                _ => false,
            })
            .copied()
            .collect()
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

    /// The TX calibration environment's exit as the outline shows it, the
    /// RX clock pair `rx` as the loopback left it: the TX clock off, the
    /// seven work forces, PBUS in its work mode.
    fn exit(rx: PhyClockPair) -> Vec<Step> {
        let mut steps = std::vec![Step::Clocks(ClockPairs {
            rx: Some(rx),
            tx: Some(PhyClockPair::Disabled),
        })];
        steps.extend(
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
        steps.push(Step::Tx(TransmitEvent::PbusMode { work: true }));
        steps
    }

    /// The correction mode's begin and end: the TX word's low mode bit
    /// set and its high bit cleared, then both set.
    fn correction(begun: bool, gain: i8, phase: i8) -> Step {
        Step::Iq(IqEvent::TxCorrection {
            gain,
            phase,
            low: true,
            high: !begun,
        })
    }

    /// `phy_rfcal_txiq` in its Loopback form: the correction mode, the tone
    /// word read, PBUS's debug mode, the loopback (its field, its clocks),
    /// the loopback's seven gain forces; the measurement; the exit, the
    /// tone word written back, the loopback disabled, the correction mode
    /// left with the coefficients.
    #[test]
    fn the_loopback_form_nests_its_levels_in_the_vendor_s_order() {
        let (result, record, steps) = traced(
            sampled(|conversion| sample_of_signal(40 + (conversion % 7) as u16)),
            |counter, registers, record| {
                tx_iq_calibration::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    calibration(PhyTxIqCalibrationVariant::Loopback),
                    record,
                )
            },
        );
        let outcome = result.expect("the calibration ends");
        assert_eq!(record, PhyRecord::Clean);
        let (gain, phase) = (outcome.gain, outcome.phase);
        // SOURCE: libphy `phy_rfcal_txiq`: the gain's six bits over the
        // phase's seven.
        assert_eq!(
            outcome.coefficient,
            (u16::from(gain as u8 & 0x3f) << 7) | u16::from(phase as u8 & 0x7f)
        );
        let loopback = |enabled: bool| {
            use crate::analog::i2c::analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE;
            let address = TX_IQ_LOOPBACK_ENABLE.address();
            let state = if enabled {
                PhyClockPair::Enabled
            } else {
                PhyClockPair::Disabled
            };
            let other = if enabled {
                PhyClockPair::Disabled
            } else {
                PhyClockPair::Enabled
            };
            [
                Step::Analog(AnalogCommand {
                    address,
                    written: None,
                }),
                Step::Analog(AnalogCommand {
                    address,
                    written: Some(TX_IQ_LOOPBACK_ENABLE.insert_truncated(0, u8::from(enabled))),
                }),
                Step::Clocks(ClockPairs {
                    rx: Some(other),
                    tx: Some(state),
                }),
                Step::Clocks(ClockPairs {
                    rx: Some(state),
                    tx: Some(state),
                }),
            ]
        };
        let mut expected = std::vec![
            correction(true, 0, 0),
            Step::ToneRead,
            Step::Tx(TransmitEvent::PbusMode { work: false }),
        ];
        expected.extend(loopback(true));
        expected.extend(
            [
                at(Selector::RftxA, PbusPath::Second, 1),
                at(Selector::RftxA, PbusPath::First, 0x83),
                at(Selector::RftxB, PbusPath::First, 0x1df),
                at(Selector::Rfrx, PbusPath::First, 0),
                at(Selector::Rfrx, PbusPath::Second, 0x21),
                at(Selector::Bb, PbusPath::First, 0x1f9),
                at(Selector::Bb, PbusPath::Second, 0),
            ]
            .map(Step::Force),
        );
        expected.extend(exit(PhyClockPair::Enabled));
        expected.extend(loopback(false));
        expected.push(correction(false, gain, phase));
        assert_eq!(outline(&steps), expected);
        written_back_between(&steps);
        // The take-down in the vendor's order: the exit (its last write
        // PBUS's work mode), the tone word written back, the loopback
        // disabled.
        let [_, disable, ..] = loopback(false);
        let disabled = steps
            .iter()
            .rposition(|step| *step == disable)
            .expect("the loopback is disabled");
        let last_tone = steps
            .iter()
            .rposition(|step| matches!(step, Step::Tx(TransmitEvent::TonePath0 { .. })))
            .expect("the tone word is written");
        assert!(last_tone < disabled, "{last_tone} {disabled}");
    }

    /// The tone word's one capture is given back by the last write of the
    /// word, after PBUS is back in its work mode and before the correction
    /// mode's end.
    fn written_back_between(steps: &[Step]) {
        let last_tone = steps
            .iter()
            .rposition(|step| matches!(step, Step::Tx(TransmitEvent::TonePath0 { .. })))
            .expect("the tone word is written");
        let work = steps
            .iter()
            .rposition(|step| *step == Step::Tx(TransmitEvent::PbusMode { work: true }))
            .expect("PBUS leaves its debug mode");
        let end = steps
            .iter()
            .rposition(|step| matches!(step, Step::Iq(IqEvent::TxCorrection { high: true, .. })))
            .expect("the correction mode ends");
        assert!(
            work < last_tone && last_tone < end,
            "{work} {last_tone} {end}"
        );
        assert_eq!(
            steps.iter().filter(|step| **step == Step::ToneRead).count(),
            1
        );
    }

    /// `phy_rfcal_txiq` in its Initial form: the correction mode, the tone
    /// word read, the TX calibration's entry as its own procedure makes
    /// it; the measurement; the exit, the tone word written back, the
    /// correction mode left with the coefficients.
    #[test]
    fn the_initial_form_nests_its_levels_in_the_vendor_s_order() {
        let (result, record, steps) = traced(
            sampled(|conversion| sample_of_signal(40 + (conversion % 7) as u16)),
            |counter, registers, record| {
                tx_iq_calibration::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    calibration(PhyTxIqCalibrationVariant::Initial),
                    record,
                )
            },
        );
        let outcome = result.expect("the calibration ends");
        assert_eq!(record, PhyRecord::Clean);
        let (_, _, entered) = traced(sampled(|_| 0), |counter, registers, record| {
            crate::tx::calibration::enter_tx_calibration(
                counter,
                registers,
                ENVIRONMENT,
                record,
                WaitSite::TxCalibrationEnvironment,
            )
        });
        let mut expected = std::vec![correction(true, 0, 0), Step::ToneRead];
        expected.extend(outline(&entered));
        expected.extend(exit(PhyClockPair::Disabled));
        expected.push(correction(false, outcome.gain, outcome.phase));
        assert_eq!(outline(&steps), expected);
        written_back_between(&steps);
    }

    /// Section 11's difference 1: the word's one read comes before every
    /// write of the calibration's levels, where the vendor reads it at the
    /// end of its environment's set-up (the Loopback form: after the debug
    /// mode, the loopback's enable and the seven gain forces; the Initial
    /// form: after the TX calibration's entry). No write of the word lies
    /// between the two, so the read reads what the vendor's would.
    #[test]
    fn the_tone_word_is_read_first_and_nothing_writes_it_before_the_vendor_s_read() {
        let (_, _, entered) = traced(sampled(|_| 0), |counter, registers, record| {
            crate::tx::calibration::enter_tx_calibration(
                counter,
                registers,
                ENVIRONMENT,
                record,
                WaitSite::TxCalibrationEnvironment,
            )
        });
        for variant in [
            PhyTxIqCalibrationVariant::Initial,
            PhyTxIqCalibrationVariant::Loopback,
        ] {
            let (result, _, steps) = traced(
                sampled(|conversion| sample_of_signal(40 + (conversion % 7) as u16)),
                |counter, registers, record| {
                    tx_iq_calibration::<RomShortDelay, _, _>(
                        counter,
                        registers,
                        calibration(variant),
                        record,
                    )
                },
            );
            assert!(result.is_ok(), "{variant:?}");
            let read = steps
                .iter()
                .position(|step| *step == Step::ToneRead)
                .expect("the tone word is read");
            // Before the read only the correction mode's begin.
            assert_eq!(
                outline(&steps[..read]),
                std::vec![correction(true, 0, 0)],
                "{variant:?}"
            );
            let vendor_s_read = match variant {
                PhyTxIqCalibrationVariant::Initial => {
                    let end = read + 1 + entered.len();
                    assert_eq!(
                        steps[read + 1..end],
                        entered[..],
                        "the entry follows the read"
                    );
                    end
                }
                PhyTxIqCalibrationVariant::Loopback => {
                    let debug = steps
                        .iter()
                        .position(|step| *step == Step::Tx(TransmitEvent::PbusMode { work: false }))
                        .expect("PBUS enters its debug mode");
                    assert!(read < debug, "the read comes before the debug mode");
                    let last_gain = Step::Force(at(Selector::Bb, PbusPath::Second, 0));
                    read + steps[read..]
                        .iter()
                        .position(|step| *step == last_gain)
                        .expect("the seventh gain force")
                        + 1
                }
            };
            assert!(
                !steps[read..vendor_s_read]
                    .iter()
                    .any(|step| matches!(step, Step::Tx(TransmitEvent::TonePath0 { .. }))),
                "{variant:?}: a write of the tone word before the vendor's read"
            );
        }
    }

    fn parameters(initial_attenuation: i8, channel_6_dcode: [u8; 2]) -> PhyTxIqInitParameters {
        PhyTxIqInitParameters {
            already_calibrated: false,
            crystal_selector: 0,
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode,
            initial_attenuation,
            environment: ENVIRONMENT,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: true,
        }
    }

    /// The synthesizer's analog answers: locked at its first read, every
    /// other byte zero.
    fn locked(address: Address) -> Option<u8> {
        use crate::analog::i2c::analog_i2c::rfpll::lock_status::LOCK_STATUS;
        (address == LOCK_STATUS.address()).then(|| LOCK_STATUS.insert_truncated(0, 1))
    }

    /// The transmit path's answers of [`sampled`], the synthesizer locked.
    fn locking<S: Fn(u32) -> u16>(sample: S) -> SarAnswers<Rest, S> {
        SarAnswers {
            ready: ReadyAfter::After(0),
            sample,
            rest: PbusOver {
                pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
                rest: ReadyAtOnce::new(locked as fn(Address) -> Option<u8>),
            },
        }
    }

    /// The attenuation each phase's search begins at: the first armed
    /// write of the tone's first path after each begin of the correction
    /// mode (its high bit cleared where it was set).
    fn phase_attenuations(steps: &[Step]) -> Vec<u8> {
        let mut found = Vec::new();
        let mut high = None;
        let mut looking = false;
        for step in steps {
            match step {
                Step::Iq(IqEvent::TxCorrection { high: now, .. }) => {
                    looking |= !*now && high != Some(false);
                    high = Some(*now);
                }
                Step::Tx(TransmitEvent::TonePath0 {
                    armed: true, step, ..
                }) if looking => {
                    found.push(*step);
                    looking = false;
                }
                _ => {}
            }
        }
        found
    }

    /// `phy_txiq_cal_init`: nothing at all when already calibrated;
    /// otherwise the TX capacitance's third byte with its two top bits,
    /// channel six's D-codes with the external select when both are known
    /// (one zero writes none), the source and both codes read back, the
    /// Initial phase at the attenuation bounded to 0x78, the temperature,
    /// the Loopback phase 0x28 below it, saturating at zero.
    #[test]
    fn the_root_writes_its_bytes_and_runs_both_phases_at_their_attenuations() {
        let (result, _, steps) = traced(sampled(|_| 0), |counter, registers, record| {
            tx_iq_init::<RomShortDelay, _, _>(
                counter,
                registers,
                PhyTxIqInitParameters {
                    already_calibrated: true,
                    ..parameters(0x50, [0x21, 0x1e])
                },
                record,
            )
        });
        assert_eq!(steps, []);
        assert_eq!(
            result.map(|outcome| outcome.calibration_performed),
            Ok(false)
        );
        for (initial, dcode, attenuations, dcode_writes) in [
            (0x50, [0x21, 0x1e], [0x50, 0x28], std::vec![0x61, 0x5e]),
            // The signed attenuation bounded from both sides.
            (0x7f, [0x21, 0x1e], [0x78, 0x50], std::vec![0x61, 0x5e]),
            (0x78, [0x21, 0x1e], [0x78, 0x50], std::vec![0x61, 0x5e]),
            (-16, [0x21, 0x1e], [0, 0], std::vec![0x61, 0x5e]),
            // The Loopback phase saturates at zero.
            (0x10, [0x21, 0], [0x10, 0], std::vec![]),
            (0x28, [0x21, 0], [0x28, 0], std::vec![]),
            (0x29, [0x21, 0], [0x29, 1], std::vec![]),
            (0x50, [0, 0x1e], [0x50, 0x28], std::vec![]),
        ] {
            let (result, record, steps) = traced(
                locking(|conversion| sample_of_signal(40 + (conversion % 7) as u16)),
                |counter, registers, record| {
                    tx_iq_init::<RomShortDelay, _, _>(
                        counter,
                        registers,
                        parameters(initial, dcode),
                        record,
                    )
                },
            );
            let outcome = result.expect("the root ends");
            assert_eq!(record, PhyRecord::Clean);
            assert!(outcome.calibration_performed);
            assert!(outcome.temperature.is_some());
            assert_eq!(phase_attenuations(&steps), attenuations, "{initial:#x}");
            // The bytes between the frequency and the first phase: the
            // capacitance, the D-codes, the three reads.
            let begin = steps
                .iter()
                .position(|step| *step == correction(true, 0, 0))
                .expect("a phase begins");
            let commands: Vec<AnalogCommand> = steps[..begin]
                .iter()
                .filter_map(|step| match step {
                    Step::Analog(command) => Some(*command),
                    _ => None,
                })
                .collect();
            let tail = &commands[commands.len() - 4 - dcode_writes.len()..];
            assert_eq!(tail[0].written, Some(0x13 | 0xc0), "{initial:#x}");
            assert_eq!(
                tail[1..=dcode_writes.len()]
                    .iter()
                    .map(|command| command.written)
                    .collect::<Vec<_>>(),
                dcode_writes
                    .iter()
                    .map(|byte| Some(*byte))
                    .collect::<Vec<_>>(),
                "{dcode:?}"
            );
            // The first code to the first code's byte, the second to the
            // second's.
            {
                use crate::analog::i2c::analog_i2c::rfpll::{
                    dcode_0_source_select::EXTERNAL_DCODE_0,
                    dcode_1_source_select::EXTERNAL_DCODE_1,
                };
                let addresses: Vec<_> = tail[1..=dcode_writes.len()]
                    .iter()
                    .map(|command| command.address)
                    .collect();
                if !dcode_writes.is_empty() {
                    assert_eq!(
                        addresses,
                        [EXTERNAL_DCODE_0.address(), EXTERNAL_DCODE_1.address()],
                        "{dcode:?}"
                    );
                }
            }
            assert!(
                tail[1 + dcode_writes.len()..]
                    .iter()
                    .all(|command| command.written.is_none()),
                "{tail:?}"
            );
        }
    }

    /// The search of `phy_rfcal_txiq` aims at the power 0x40, and the
    /// cover runs at the attenuation the search found. A power within 3 of
    /// the target stops the search at once at its start; 0x44, one past,
    /// moves it, and the cover's mismatch powers stand at what it found,
    /// the inverted 12 below.
    #[test]
    fn the_calibration_aims_at_0x40_and_covers_at_the_attenuation_found() {
        // A constant sample and a power offset whose power is in `powers`.
        let at_power = |powers: core::ops::RangeInclusive<i16>| {
            (0..0x100_i16)
                .flat_map(|offset| (0..0x1000_u16).map(move |sample| (sample, offset)))
                .find(|(sample, offset)| {
                    powers.contains(
                        &(crate::tx::calibration::phy_tx_power_db(
                            *sample,
                            REFERENCE_CODES,
                            *offset,
                        ) >> 2),
                    )
                })
                .expect("a sample of that power")
        };
        for (powers, moved) in [(0x40 - 3..=0x40 + 3, false), (0x44..=0x44, true)] {
            let (sample, power_offset) = at_power(powers.clone());
            let (result, record, steps) =
                traced(sampled(move |_| sample), |counter, registers, record| {
                    tx_iq_calibration::<RomShortDelay, _, _>(
                        counter,
                        registers,
                        PhyTxIqCalibrationRequest {
                            power_offset,
                            ..calibration(PhyTxIqCalibrationVariant::Initial)
                        },
                        record,
                    )
                });
            let outcome = result.expect("the calibration ends");
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(outcome.attenuation != 0x40, moved, "{powers:?}");
            let found = outcome.attenuation;
            let attenuations: Vec<u8> = steps
                .iter()
                .zip(steps.iter().skip(1))
                .filter_map(|pair| match pair {
                    (
                        Step::Tx(TransmitEvent::TonePath0 { step, .. }),
                        Step::Iq(IqEvent::ToneMismatch {
                            polarity: 4 | 0, ..
                        }),
                    ) => Some(*step),
                    _ => None,
                })
                .collect();
            // The cover's seven pairs, then the tone word given back.
            assert_eq!(
                attenuations[..14],
                [found.saturating_sub(12), found].repeat(7),
                "{powers:?}"
            );
        }
    }

    /// The D-codes' source select names the codes read: set, the
    /// external codes beside it; clear, the internal ones.
    #[test]
    fn the_d_codes_are_read_from_the_source_their_select_names() {
        use crate::analog::i2c::analog_i2c::rfpll::{
            dcode_0_source_select::{DCODE_0_SOURCE_SELECT, EXTERNAL_DCODE_0},
            dcode_1_source_select::{DCODE_1_SOURCE_SELECT, EXTERNAL_DCODE_1},
            internal_dcode_0::INTERNAL_DCODE_0,
            internal_dcode_1::INTERNAL_DCODE_1,
        };
        for external in [true, false] {
            let select = u8::from(external);
            let bytes =
                move |address: Address| {
                    if address == EXTERNAL_DCODE_0.address() {
                        Some(EXTERNAL_DCODE_0.insert_truncated(
                            DCODE_0_SOURCE_SELECT.insert_truncated(0, select),
                            0x15,
                        ))
                    } else if address == EXTERNAL_DCODE_1.address() {
                        Some(EXTERNAL_DCODE_1.insert_truncated(
                            DCODE_1_SOURCE_SELECT.insert_truncated(0, select),
                            0x2a,
                        ))
                    } else if address == INTERNAL_DCODE_0.address() {
                        Some(INTERNAL_DCODE_0.insert_truncated(0, 0x0b))
                    } else if address == INTERNAL_DCODE_1.address() {
                        Some(INTERNAL_DCODE_1.insert_truncated(0, 0x31))
                    } else {
                        None
                    }
                };
            let answers = SarAnswers {
                ready: ReadyAfter::After(0),
                sample: |_| 0,
                rest: PbusOver {
                    pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
                    rest: ReadyAtOnce::new(bytes),
                },
            };
            let (result, record, _) = traced(answers, |counter, registers, record| {
                crate::tx::iq::read_dcodes(counter, registers, record, WaitSite::TxIqField)
            });
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(
                result,
                Ok(crate::tx::iq::Dcodes {
                    external,
                    codes: if external { [0x15, 0x2a] } else { [0x0b, 0x31] },
                }),
                "{external}"
            );
        }
    }

    /// `phy_txiq_cal_init`'s whole order: the direct frequency 0x985 first,
    /// as the synthesizer's procedure alone writes it; every tone at the
    /// selector 0x80; the Initial phase (no loopback), the temperature, the
    /// Loopback phase (the loopback's one enable); the outcome's
    /// coefficients the two phases' in that order, as each phase's end of
    /// the correction mode wrote them.
    #[test]
    fn the_root_runs_its_phases_in_order_at_0x985_and_the_selector_0x80() {
        use crate::analog::i2c::analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE;
        let samples = |conversion: u32| {
            // The first phase's images apart, the second's alike: the
            // phases' coefficients differ.
            let signal = if conversion < 120 && conversion % 16 >= 4 {
                45
            } else {
                40
            };
            sample_of_signal(signal)
        };
        let (_, _, frequency) = traced(locking(samples), |counter, registers, record| {
            crate::analog::rfpll::set_frequency::<RomShortDelay, _>(
                counter,
                registers,
                crate::analog::rfpll::RfpllFrequencyRequest {
                    crystal_selector: 0,
                    frequency_code: 0x985,
                    offset: 0,
                },
                record,
                WaitSite::TxIqInitFrequency,
            )
        });
        let (result, record, steps) = traced(locking(samples), |counter, registers, record| {
            tx_iq_init::<RomShortDelay, _, _>(
                counter,
                registers,
                parameters(0x50, [0x21, 0x1e]),
                record,
            )
        });
        let outcome = result.expect("the root ends");
        assert_eq!(record, PhyRecord::Clean);
        assert!(!frequency.is_empty());
        assert_eq!(steps[..frequency.len()], frequency[..]);
        // Every armed tone and every selectors' write at 0x80.
        for step in &steps {
            match step {
                Step::Tx(TransmitEvent::TonePath0 {
                    armed: true,
                    selector_high,
                    ..
                }) => assert_eq!(*selector_high, 0x80 / 4),
                Step::Tx(TransmitEvent::ToneSelectors { path_0, .. }) => {
                    assert_eq!(*path_0, 0x80 % 4)
                }
                _ => {}
            }
        }
        assert!(
            steps
                .iter()
                .any(|step| matches!(step, Step::Tx(TransmitEvent::ToneSelectors { .. })))
        );
        // The loopback is enabled once, in the second phase: after the
        // first phase's end of the correction mode.
        let enable = Step::Analog(AnalogCommand {
            address: TX_IQ_LOOPBACK_ENABLE.address(),
            written: Some(TX_IQ_LOOPBACK_ENABLE.insert_truncated(0, 1)),
        });
        let enables: Vec<usize> = steps
            .iter()
            .enumerate()
            .filter_map(|(index, step)| (*step == enable).then_some(index))
            .collect();
        // The ends of the correction mode: a TX correction's write with
        // both mode bits set after one with the high bit clear.
        let mut ends = Vec::new();
        let mut begun = false;
        for (index, step) in steps.iter().enumerate() {
            if let Step::Iq(IqEvent::TxCorrection {
                gain, phase, high, ..
            }) = step
            {
                if *high && begun {
                    ends.push((index, *gain, *phase));
                }
                begun = !*high;
            }
        }
        let [(first_end, gain_0, phase_0), (_, gain_1, phase_1)] = ends[..] else {
            panic!("two phases: {ends:?}");
        };
        assert_eq!(enables.len(), 1, "{enables:?}");
        assert!(first_end < enables[0], "{first_end} {enables:?}");
        let packed = |gain: i8, phase: i8| {
            (u16::from(gain as u8 & 0x3f) << 7) | u16::from(phase as u8 & 0x7f)
        };
        assert_ne!(packed(gain_0, phase_0), packed(gain_1, phase_1));
        assert_eq!(
            outcome.coefficient,
            [packed(gain_0, phase_0), packed(gain_1, phase_1)]
        );
    }

    /// The TX capacitance's byte carries its two top bits set, whatever
    /// the parameter's third byte holds there.
    #[test]
    fn the_root_s_capacitance_byte_sets_its_two_top_bits() {
        use crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low;
        let mut parameters = parameters(0x50, [0x21, 0x1e]);
        parameters.capacitance[2] = 0x93;
        let (result, _, steps) = traced(
            locking(|conversion| sample_of_signal(40 + (conversion % 7) as u16)),
            |counter, registers, record| {
                tx_iq_init::<RomShortDelay, _, _>(counter, registers, parameters, record)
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

    /// A temperature read between the phases that fails keeps the root's
    /// temperature site: a DAC outside the sensor's table.
    #[test]
    fn the_root_s_temperature_fault_keeps_its_site() {
        use crate::analog::i2c::analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;
        use crate::record::Transaction;
        fn answer(address: Address) -> Option<u8> {
            if address == I2C_SARADC_TSENS_DAC.address() {
                Some(I2C_SARADC_TSENS_DAC.insert_truncated(0, 1))
            } else {
                locked(address)
            }
        }
        let answers = SarAnswers {
            ready: ReadyAfter::After(0),
            sample: |conversion: u32| sample_of_signal(40 + (conversion % 7) as u16),
            rest: PbusOver {
                pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
                rest: ReadyAtOnce::new(answer as fn(Address) -> Option<u8>),
            },
        };
        let (result, record, _) = traced(answers, |counter, registers, record| {
            tx_iq_init::<RomShortDelay, _, _>(
                counter,
                registers,
                parameters(0x50, [0x21, 0x1e]),
                record,
            )
        });
        assert_eq!(result.map(|_| ()), Err(PhyFault::TemperatureDac));
        assert_eq!(
            record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::TxIqTemperature, Transaction::TemperatureDac(1)))
        );
    }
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
