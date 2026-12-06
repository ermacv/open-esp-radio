//! Each transmit procedure on the journal by its own properties: the
//! force tests, the analog commands, the TX clock, the tone, the SAR's and
//! the TX DC measurement's accesses and the settles, in their order,
//! against what the vendor's procedure does, written out here.

use core::cell::RefCell;

use oer_chips_esp32s31_hal::radio::phy::{
    i2c::Address,
    registers::journal::{
        AnalogCommand, ClockPairs, PbusAnswers, PbusCommand, PbusOver, ReadyAfter, ReadyAtOnce,
        SarAnswers, TransmitEvent, TxDcAnswers,
    },
};
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Access, Answers, JournalLog};

use super::*;

// The answers this file's runs read; they leave with its migration to the
// device models.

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
use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
use crate::record::ExhaustedWait;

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
    marks: RefCell<std::vec::Vec<Mark>>,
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
    /// A write of the TX clock pair.
    TxClock(Option<oer_chips_esp32s31_hal::types::PhyClockPair>),
    /// A channel switch to the frequency table's index: MHz above 2 400.
    Channel(u8),
    /// An access of the transmit calibration's words.
    Tx(TransmitEvent),
    /// A settle, a hold or a poll's bound, of these microseconds.
    Settle(u32),
}

/// The steps of a run, in their order.
fn timeline(accesses: &[Access], marks: &[Mark]) -> std::vec::Vec<Step> {
    let mut steps = std::vec::Vec::new();
    let mut marks = marks.iter().peekable();
    for (index, access) in accesses.iter().enumerate() {
        while let Some(mark) = marks.next_if(|mark| mark.at <= index) {
            steps.push(Step::Settle(mark.micros));
        }
        let one = core::slice::from_ref(access);
        steps.extend(PbusCommand::of(one).into_iter().map(Step::Force));
        steps.extend(AnalogCommand::of(one).into_iter().map(Step::Analog));
        steps.extend(
            ClockPairs::of(one)
                .into_iter()
                .map(|pairs| Step::TxClock(pairs.tx)),
        );
        steps.extend(TransmitEvent::of(one).into_iter().map(Step::Tx));
        steps.extend(
            oer_chips_esp32s31_hal::radio::phy::registers::journal::channel_switches(one)
                .into_iter()
                .map(Step::Channel),
        );
    }
    steps.extend(marks.map(|mark| Step::Settle(mark.micros)));
    steps
}

/// `run` over the chip's blocks on a fresh journal of `answers`, TSENS
/// acquired: its result, its record and its steps.
fn traced<A: Answers, T>(
    answers: A,
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, PhyRecord, std::vec::Vec<Step>) {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let length = || log.accesses().len();
    let counter = Marking {
        time: log.time(),
        length: &length,
        marks: RefCell::new(std::vec::Vec::new()),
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

/// The force test of `value` at `selector` on `path` as published.
fn at(selector: Selector, path: PbusPath, value: u16) -> PbusCommand {
    PbusCommand::from(ForceTest::new(PbusPoint::new(selector, path), value))
}

/// The force tests of `steps`.
fn forces(steps: &[Step]) -> std::vec::Vec<PbusCommand> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Force(command) => Some(*command),
            _ => None,
        })
        .collect()
}

/// The transmit path's answers with the SAR's samples `sample` gives,
/// by the conversions before.
fn sampled<S: Fn(u32) -> u16>(
    ready: ReadyAfter,
    pbus: PbusAnswers,
    sample: S,
) -> SarAnswers<TxDcAnswers<Rest>, S> {
    let answers = answers(ready, pbus);
    SarAnswers {
        ready: answers.ready,
        sample,
        rest: answers.rest,
    }
}

/// The transmit path's answers with the TX DC comparators `comparators`
/// gives, by the reads of their word before.
fn compared<C: Fn(u32) -> [bool; 2]>(
    ready: ReadyAfter,
    pbus: PbusAnswers,
    comparators: C,
) -> SarAnswers<TxDcAnswers<Rest, C>> {
    let answers = answers(ready, pbus);
    SarAnswers {
        ready: answers.ready,
        sample: answers.sample,
        rest: TxDcAnswers {
            ready: answers.rest.ready,
            comparators,
            rest: answers.rest.rest,
        },
    }
}

/// A force test as published: its command, then its observation
/// settle's bound.
fn forced(command: PbusCommand) -> [Step; 2] {
    [Step::Force(command), Step::Settle(20)]
}

/// A force test the record keeps at `site`.
fn ran_out(site: WaitSite, selector: Selector, path: PbusPath, value: u16) -> ExhaustedWait {
    ExhaustedWait {
        site,
        transaction: Transaction::Pbus(ForceTest::new(PbusPoint::new(selector, path), value)),
    }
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

/// The two writes of the tone selectors' word: the first path's lower two
/// bits `selector`'s, the second path's 0.
fn selectors(selector: u16) -> [Step; 2] {
    let event = Step::Tx(TransmitEvent::ToneSelectors {
        path_0: (selector % 4) as u8,
        path_1: 0,
    });
    [event, event]
}

/// One tone conversion whose poll read `reads` times, the tone's first
/// path at `step` with `selector`: the arm, 1 µs, the trigger's pulse,
/// 2 µs, the reads with a hold of 1 µs between, then when ready the arm
/// cleared if `cleared` and the result read.
fn conversion(
    selector: u16,
    step: u8,
    reads: u16,
    ready: bool,
    cleared: bool,
) -> std::vec::Vec<Step> {
    let mut steps = std::vec![
        path_0(true, selector, step),
        Step::Settle(1),
        Step::Tx(TransmitEvent::SarTrigger(false)),
        Step::Tx(TransmitEvent::SarTrigger(true)),
        Step::Settle(2),
    ];
    for read in 1..=reads {
        steps.push(Step::Tx(TransmitEvent::SarReady));
        if read < reads && !(ready && read == reads) {
            steps.push(Step::Settle(1));
        }
    }
    if ready {
        if cleared {
            steps.push(path_0(false, selector, step));
        }
        steps.push(Step::Tx(TransmitEvent::SarSample));
    }
    steps
}

mod sar {
    use super::*;
    use crate::tx::sar::{ReadyPoll, ToneArm, Unwatched, convert, tone_sar};

    /// `phy_pwdet_tone_start`: the arm, 1 µs, the trigger, 2 µs, then up to
    /// forty reads of the ready status with 1 µs between; ready, the arm
    /// cleared as asked and the result read. Ready at the fortieth read is
    /// in time; never, a fault at the site with no result read.
    #[test]
    fn a_tone_conversion_arms_triggers_polls_forty_reads_and_reads_its_result() {
        let last = u32::from(crate::tx::sar::READY_SAMPLES);
        for (ready, reads) in [
            (ReadyAfter::After(0), Some(1)),
            (ReadyAfter::After(3), Some(4)),
            (ReadyAfter::After(last - 1), Some(40)),
            (ReadyAfter::After(last), None),
            (ReadyAfter::Never, None),
        ] {
            for (arm, cleared) in [(ToneArm::Kept, false), (ToneArm::Cleared, true)] {
                let (result, record, steps) =
                    traced(answers(ready, IDLE), |counter, registers, record| {
                        convert::<RomShortDelay, _, _>(
                            counter,
                            registers,
                            ReadyPoll::Tone,
                            arm,
                            &mut Unwatched,
                            record,
                            WaitSite::TxCap,
                        )
                    });
                assert_eq!(
                    steps,
                    conversion(0, 0, reads.unwrap_or(40), reads.is_some(), cleared),
                    "{ready:?} {arm:?}"
                );
                match reads {
                    Some(_) => {
                        assert_eq!(result, Ok(moving_sample(0)));
                        assert_eq!(record, PhyRecord::Clean);
                    }
                    None => {
                        assert_eq!(result, Err(PhyFault::SarReady));
                        assert_eq!(
                            record.last(),
                            Some(ExhaustedWait {
                                site: WaitSite::TxCap,
                                transaction: Transaction::SarReady,
                            })
                        );
                        assert_eq!(record.count(), 1);
                    }
                }
            }
        }
    }

    /// A watcher is told a conversion's poll from the trigger's settle's
    /// end: on a clock a microsecond a read, ready at the first read is one
    /// microsecond, whatever came before it.
    #[test]
    fn a_watcher_is_told_the_poll_from_the_trigger_s_settle() {
        struct Seen(std::vec::Vec<crate::tx::sar::Readiness>);
        impl crate::tx::sar::Watch for Seen {
            const WATCHES: bool = true;
            fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
                self.0.push(readiness);
            }
        }
        let mut seen = Seen(std::vec::Vec::new());
        let (result, _, _) = traced(
            answers(ReadyAfter::After(0), IDLE),
            |counter, registers, record| {
                convert::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    ReadyPoll::Tone,
                    ToneArm::Kept,
                    &mut seen,
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Ok(moving_sample(0)));
        assert_eq!(
            seen.0,
            std::vec![crate::tx::sar::Readiness {
                elapsed_micros: 1,
                observations: 1,
                ready: true,
            }]
        );
    }

    /// The power detector's reference conversion polls by one observation
    /// settle: its bound, then reads until ready.
    #[test]
    fn a_reference_conversion_polls_by_one_observation_settle() {
        for (ready, reads) in [
            (ReadyAfter::After(0), Some(1)),
            (ReadyAfter::After(6), Some(7)),
        ] {
            let (result, _, steps) = traced(answers(ready, IDLE), |counter, registers, record| {
                convert::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    ReadyPoll::Reference,
                    ToneArm::Kept,
                    &mut Unwatched,
                    record,
                    WaitSite::TxPowerDetector,
                )
            });
            let mut expected = conversion(0, 0, 0, false, false);
            expected.push(Step::Settle(20));
            expected.extend((0..reads.unwrap_or(0)).map(|_| Step::Tx(TransmitEvent::SarReady)));
            expected.push(Step::Tx(TransmitEvent::SarSample));
            assert_eq!(steps, expected, "{ready:?}");
            assert_eq!(result, Ok(moving_sample(0)));
        }
        let (result, record, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                convert::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    ReadyPoll::Reference,
                    ToneArm::Cleared,
                    &mut Unwatched,
                    record,
                    WaitSite::TxPowerDetector,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        assert!(!steps.contains(&Step::Tx(TransmitEvent::SarSample)));
        assert!(!steps.contains(&path_0(false, 0, 0)));
    }

    /// `phy_get_tone_sar_dout_`: the sum of its conversions over their
    /// count, rounded down; a conversion that never reads ready ends the
    /// average with no conversion after it.
    #[test]
    fn the_tone_s_average_is_its_conversions_sum_over_their_count_rounded_down() {
        let samples = |conversion: u32| [0x101_u16, 0x102, 0x104, 0x108][conversion as usize % 4];
        for (count, average) in [(1, 0x101), (2, 0x101), (3, 0x102), (4, 0x103)] {
            let (result, _, steps) = traced(
                sampled(ReadyAfter::After(0), IDLE, samples),
                |counter, registers, record| {
                    tone_sar::<RomShortDelay, _>(
                        counter,
                        registers,
                        core::num::NonZeroU8::new(count).expect("a count"),
                        ReadyPoll::Tone,
                        ToneArm::Kept,
                        record,
                        WaitSite::TxPower,
                    )
                },
            );
            assert_eq!(result, Ok(average), "{count}");
            let one = conversion(0, 0, 1, true, false);
            assert_eq!(steps, one.repeat(usize::from(count)), "{count}");
        }
        let (result, _, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                tone_sar::<RomShortDelay, _>(
                    counter,
                    registers,
                    core::num::NonZeroU8::new(4).expect("a count"),
                    ReadyPoll::Tone,
                    ToneArm::Kept,
                    record,
                    WaitSite::TxPower,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(steps, conversion(0, 0, 40, false, false));
    }
}

/// The vendor's TX calibration entry's fifteen force tests, its
/// `phy_txcal_debuge_mode_`, with the environment's paths and codes.
fn debug_forces(environment: PhyTxCalibrationParameters) -> [PbusCommand; 15] {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    let [a, b, c, d] = environment.dco;
    [
        at(Rfrx, First, 0x80),
        at(Rfrx, Second, 0),
        at(RftxA, Second, 0),
        at(Bb, First, 0x7c),
        at(DcoA, First, 0x100),
        at(DcoB, First, 0x100),
        at(DcoA, Second, 0x100),
        at(DcoB, Second, 0x100),
        at(Bb, Second, 0),
        at(RftxA, First, 0x0b),
        at(
            RftxB,
            First,
            u16::from(environment.pbus_tx_path_value) + 0x1c0,
        ),
        at(DcoA, First, a),
        at(DcoB, First, b),
        at(DcoA, Second, c),
        at(DcoB, Second, d),
    ]
}

/// The vendor's TX calibration exit's seven force tests, its
/// `phy_txcal_work_mode`, with the environment's RX path.
fn work_forces(rx_path_value: u8) -> [PbusCommand; 7] {
    use PbusPath::{First, Second};
    use Selector::{Bb, Rfrx, RftxA, RftxB};
    [
        at(RftxA, First, 0),
        at(RftxA, Second, 1),
        at(RftxB, First, 0),
        at(Rfrx, First, 0x40),
        at(Rfrx, Second, u16::from(rx_path_value)),
        at(Bb, First, 0x189),
        at(Bb, Second, 0),
    ]
}

/// The HAL's `configure_enabled` (`phy_en_pwdet`) as the timeline reads
/// it: three writes of the power detector's control with the trigger
/// clear, two reads of its status, and its reference 0x16a.
fn power_detector_enabled() -> [Step; 7] {
    [
        Step::Tx(TransmitEvent::SarTrigger(false)),
        Step::Tx(TransmitEvent::SarTrigger(false)),
        Step::Tx(TransmitEvent::SarTrigger(false)),
        Step::Tx(TransmitEvent::SarReady),
        Step::Tx(TransmitEvent::SarReady),
        Step::Tx(TransmitEvent::Reference(0x16a)),
        Step::Tx(TransmitEvent::PowerDetectorCircuit(4)),
    ]
}

/// The environment's entry: PBUS in its debug mode, its force tests, the
/// TX clock on, the power detector on and its circuit in the calibration
/// mode (2).
fn entry(environment: PhyTxCalibrationParameters) -> std::vec::Vec<Step> {
    let mut steps = std::vec![Step::Tx(TransmitEvent::PbusMode { work: false })];
    steps.extend(debug_forces(environment).into_iter().flat_map(forced));
    steps.push(Step::TxClock(Some(
        oer_chips_esp32s31_hal::types::PhyClockPair::Enabled,
    )));
    steps.extend(power_detector_enabled());
    steps.push(Step::Tx(TransmitEvent::PowerDetectorCircuit(2)));
    steps
}

/// The tone stopped, its first path left at `step` with `selector`.
fn tone_stopped(selector: u16, step: u8) -> [Step; 2] {
    [
        path_0(false, selector, step),
        Step::Tx(TransmitEvent::ToneStop(3)),
    ]
}

/// The environment's exit, the tone's first path left at `step` with
/// `selector`: the tone stopped, the TX clock off, its force tests and
/// PBUS back in its work mode.
fn exit(environment: PhyTxCalibrationParameters, selector: u16, step: u8) -> std::vec::Vec<Step> {
    let mut steps = tone_stopped(selector, step).to_vec();
    steps.push(Step::TxClock(Some(
        oer_chips_esp32s31_hal::types::PhyClockPair::Disabled,
    )));
    steps.extend(
        work_forces(environment.pbus_rx_path_value)
            .into_iter()
            .flat_map(forced),
    );
    steps.push(Step::Tx(TransmitEvent::PbusMode { work: true }));
    steps
}

mod environment {
    use super::*;
    use crate::tx::calibration::{enter_tx_calibration, exit_tx_calibration};

    const SITE: WaitSite = WaitSite::TxCalibrationEnvironment;

    #[test]
    fn the_environment_enters_and_leaves_in_the_vendor_s_order() {
        let (result, record, steps) = traced(
            answers(ReadyAfter::After(0), IDLE),
            |counter, registers, record| {
                (
                    enter_tx_calibration(counter, registers, ENVIRONMENT, record, SITE),
                    exit_tx_calibration::<RomShortDelay, _>(
                        counter,
                        registers,
                        ENVIRONMENT,
                        record,
                        SITE,
                    ),
                )
            },
        );
        assert_eq!(result, (Ok(()), None));
        assert_eq!(record, PhyRecord::Clean);
        let mut expected = entry(ENVIRONMENT);
        expected.extend(exit(ENVIRONMENT, 0, 0));
        assert_eq!(steps, expected);
    }

    /// A force test of the entry that runs out ends it there: no force
    /// test after it, the path not turned on, the command at the site.
    #[test]
    fn a_force_test_that_runs_out_ends_the_entry_there() {
        let all = debug_forces(ENVIRONMENT);
        for stuck in 0..all.len() {
            let (result, record, steps) = traced(
                answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)),
                |counter, registers, record| {
                    enter_tx_calibration(counter, registers, ENVIRONMENT, record, SITE)
                },
            );
            assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
            assert_eq!(forces(&steps), all[..=stuck], "{stuck}");
            assert!(
                !steps.iter().any(|step| matches!(step, Step::TxClock(_))),
                "{stuck}"
            );
            assert_eq!(record.count(), 1, "{stuck}");
        }
    }

    /// The exit runs every write: a force test that runs out leaves the
    /// ones after it published and PBUS back in its work mode; its answer
    /// is the first fault, every one at the site.
    #[test]
    fn the_exit_runs_every_write_and_answers_its_first_fault() {
        let all = work_forces(ENVIRONMENT.pbus_rx_path_value);
        for stuck in 0..all.len() {
            let (result, record, steps) = traced(
                answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)),
                |counter, registers, record| {
                    exit_tx_calibration::<RomShortDelay, _>(
                        counter,
                        registers,
                        ENVIRONMENT,
                        record,
                        SITE,
                    )
                },
            );
            assert_eq!(result, Some(PhyFault::Pbus), "{stuck}");
            // Alone, the exit finds PBUS out of its debug mode; the work
            // mode's clear of the debug mode rewrites the command word, whose
            // last transaction never ended.
            let mut published = all
                .map(|command| PbusCommand {
                    debug: false,
                    ..command
                })
                .to_vec();
            published.push(published[all.len() - 1]);
            assert_eq!(forces(&steps), published, "{stuck}");
            assert_eq!(
                steps.last(),
                Some(&Step::Tx(TransmitEvent::PbusMode { work: true })),
                "{stuck}"
            );
            assert_eq!(usize::from(record.count()), all.len() - stuck, "{stuck}");
            assert_eq!(
                record.last(),
                Some(ran_out(SITE, Selector::Bb, PbusPath::Second, 0)),
                "{stuck}"
            );
        }
    }
}

/// The tone at an attenuation as the power control's tone sets it
/// (`phy_start_tx_tone_step`'s original leaf): its stop field cleared,
/// its selectors, then its first path armed at the step.
fn tone_at(selector: u16, step: u8) -> [Step; 4] {
    let [first, second] = selectors(selector);
    [
        Step::Tx(TransmitEvent::ToneStop(0)),
        first,
        second,
        path_0(true, selector, step),
    ]
}

/// A SAR sample whose power, with [`REFERENCE_CODES`] and an offset of 3,
/// is `power` in the attenuation's quarter units: the vendor's
/// `phy_tx_power_db` read back.
fn sample_of(power: i16) -> u16 {
    (0..0x2000)
        .find(|&sample| {
            crate::tx::calibration::phy_tx_power_db(sample, REFERENCE_CODES, 3) >> 2 == power
        })
        .expect("a sample of that power")
}

mod power_attenuation {
    use super::*;
    use crate::tx::calibration::{PhyPowerAttenuationOutcome, PhyPowerAttenuationRequest};

    fn request(initial_attenuation: u8) -> PhyPowerAttenuationRequest {
        PhyPowerAttenuationRequest {
            tone_selector: 0x80,
            initial_attenuation,
            target_power: 0,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
        }
    }

    /// The run over iterations whose measured powers are `powers`, the
    /// last repeated: its outcome and the steps each tone was set at.
    fn attenuate(
        initial: u8,
        powers: &'static [i16],
    ) -> (
        Result<PhyPowerAttenuationOutcome, PhyFault>,
        std::vec::Vec<u8>,
    ) {
        let samples: std::vec::Vec<u16> = powers.iter().map(|&power| sample_of(power)).collect();
        let last = samples.len() - 1;
        let (result, _, steps) = traced(
            sampled(ReadyAfter::After(0), IDLE, move |conversion| {
                samples[(conversion as usize / 2).min(last)]
            }),
            |counter, registers, record| {
                crate::tx::calibration::power_attenuation::<RomShortDelay, _>(
                    counter,
                    registers,
                    request(initial),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        // Each iteration: the tone at its attenuation, then two
        // conversions with the arm kept.
        let tones: std::vec::Vec<u8> = steps
            .chunks(4 + 2 * conversion(0x80, 0, 1, true, false).len())
            .map(|iteration| match iteration {
                [
                    Step::Tx(TransmitEvent::ToneStop(0)),
                    _,
                    _,
                    Step::Tx(TransmitEvent::TonePath0 {
                        armed: true, step, ..
                    }),
                    ..,
                ] => {
                    let mut expected = tone_at(0x80, *step).to_vec();
                    expected.extend(conversion(0x80, *step, 1, true, false).repeat(2));
                    assert_eq!(iteration, expected);
                    *step
                }
                other => panic!("an iteration of the tone and two conversions: {other:?}"),
            })
            .collect();
        (result, tones)
    }

    fn ended(attenuation: u8, iterations: u8) -> Result<PhyPowerAttenuationOutcome, PhyFault> {
        Ok(PhyPowerAttenuationOutcome {
            attenuation,
            iterations,
        })
    }

    /// `phy_get_power_atten`'s window: an error within ±3 ends at once, at
    /// the attenuation measured.
    #[test]
    fn an_error_within_three_ends_at_once() {
        for error in [-3, 0, 3] {
            let powers: &'static [i16] = std::vec![error].leak();
            assert_eq!(
                attenuate(40, powers),
                (ended(40, 1), std::vec![40]),
                "{error}"
            );
        }
    }

    /// Outside it, a positive error moves the attenuation by itself and a
    /// negative one by three quarters of it, toward zero.
    #[test]
    fn an_error_past_three_moves_the_attenuation() {
        for (error, next) in [(4, 44), (5, 45), (-4, 37), (-5, 37), (-8, 34)] {
            let powers: &'static [i16] = std::vec![error, 0].leak();
            assert_eq!(
                attenuate(40, powers),
                (ended(next, 2), std::vec![40, next]),
                "{error}"
            );
        }
    }

    /// The attenuation stays within 0 and 120.
    #[test]
    fn the_attenuation_stays_within_zero_and_one_hundred_twenty() {
        assert_eq!(
            attenuate(118, &[10, 0]),
            (ended(120, 2), std::vec![118, 120])
        );
        assert_eq!(attenuate(2, &[-10, 0]), (ended(0, 2), std::vec![2, 0]));
    }

    /// A power that rose while the attenuation rose sends the attenuation
    /// 20 below the one before.
    #[test]
    fn a_power_rising_with_the_attenuation_steps_back_twenty_below_the_last() {
        assert_eq!(
            attenuate(40, &[4, 5, 0]),
            (ended(25, 3), std::vec![40, 44, 25])
        );
        // A power that did not rise keeps the attenuation measured.
        assert_eq!(
            attenuate(40, &[4, 4, 0]),
            (ended(48, 3), std::vec![40, 44, 48])
        );
        // An attenuation held at its limit did not rise: a rising power
        // keeps it.
        assert_eq!(
            attenuate(120, &[10, 11, 0]),
            (ended(120, 3), std::vec![120, 120, 120])
        );
    }

    /// Six iterations at most: the attenuation the last one moved to.
    #[test]
    fn six_iterations_at_most_end_at_the_last_move() {
        let expected: std::vec::Vec<u8> = (0..6).map(|iteration| 40 + 4 * iteration).collect();
        assert_eq!(attenuate(40, &[4]), (ended(64, 6), expected));
    }

    #[test]
    fn a_conversion_that_never_reads_ready_is_the_attenuation_s_fault() {
        let (result, record, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::calibration::power_attenuation::<RomShortDelay, _>(
                    counter,
                    registers,
                    request(40),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let mut expected = tone_at(0x80, 40).to_vec();
        expected.extend(conversion(0x80, 40, 40, false, false));
        assert_eq!(steps, expected);
    }
}

/// The steps `run` makes alone over hardware that answers at once: a
/// child procedure's own, for a parent's order to be read against.
fn alone(
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, SarAnswers<TxDcAnswers<Rest>>>, &mut PhyRecord),
) -> std::vec::Vec<Step> {
    traced(answers(ReadyAfter::After(0), IDLE), run).2
}

/// A field's write alone: its byte read, then written.
fn field(value: crate::analog::i2c::FieldValue) -> std::vec::Vec<Step> {
    alone(|counter, registers, record| {
        crate::analog::i2c::write_field(
            counter,
            registers,
            value,
            record,
            WaitSite::TxCalibrationField,
        )
        .expect("the host answers at once");
    })
}

/// A capacitance field of `bank` (0, the low; 1, the high) at `value`.
fn capacitance(bank: u8, value: u8) -> crate::analog::i2c::FieldValue {
    use crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::{
        TX_CAPACITOR_HIGH, TX_CAPACITOR_LOW,
    };
    oer_chips_esp32s31_hal::peripherals::analog_bus::routed_field(if bank == 0 {
        TX_CAPACITOR_LOW
    } else {
        TX_CAPACITOR_HIGH
    })
    .and_then(|field| field.place(value))
    .expect("a capacitance of four bits")
}

/// The table frequency of channel `code` set alone.
fn channel(code: u16) -> std::vec::Vec<Step> {
    alone(|counter, registers, record| {
        crate::analog::rfpll::set_table_frequency::<RomShortDelay, _>(
            counter,
            registers,
            crate::analog::rfpll::TableFrequency::new(code).expect("a channel of the table"),
            record,
            WaitSite::TxCapFrequency,
        )
        .expect("the synthesizer answers at once");
    })
}

/// A table frequency switches to its own index: channels 1, 6 and 11 are
/// 2 412, 2 437 and 2 462 MHz.
#[test]
fn a_table_frequency_switches_to_its_own_index() {
    for (code, index) in [(1, 12), (6, 37), (11, 62)] {
        let steps = channel(code);
        assert_eq!(
            steps
                .iter()
                .filter(|step| matches!(step, Step::Channel(_)))
                .collect::<std::vec::Vec<_>>(),
            [&Step::Channel(index)],
            "{code}"
        );
    }
}

/// The answers of the transmit path over the analog master `host`.
fn over_host<H: Answers>(
    ready: ReadyAfter,
    pbus: PbusAnswers,
    host: H,
) -> SarAnswers<TxDcAnswers<PbusOver<H>>> {
    SarAnswers {
        ready,
        sample: moving_sample,
        rest: TxDcAnswers {
            ready,
            comparators: moving_comparators,
            rest: PbusOver { pbus, rest: host },
        },
    }
}

mod tx_cap {
    use super::*;
    use crate::tx::calibration::{
        PhyTxCapOutcome, PhyTxCapParameters, PhyTxCapSearchOutcome, PhyTxCapSearchRequest,
    };

    const ATTENUATION: u8 = 40;

    fn request(clear_tone_after_ready: bool) -> PhyTxCapSearchRequest {
        PhyTxCapSearchRequest {
            tone_selector: 0x80,
            attenuation: ATTENUATION,
            clear_tone_after_ready,
        }
    }

    /// The search's steps with the bests `best`: the tone at its
    /// attenuation; each bank's candidates from its largest, 7 and 13, down
    /// to 0, each written and measured by one conversion; its best written;
    /// then the tone stopped.
    fn searched(step: u8, cleared: bool, best: [u8; 2]) -> std::vec::Vec<Step> {
        let mut steps = tone_at(0x80, step).to_vec();
        for (bank, largest) in [(0, 7), (1, 13)] {
            for value in (0..=largest).rev() {
                steps.extend(field(capacitance(bank, value)));
                steps.extend(conversion(0x80, step, 1, true, cleared));
            }
            steps.extend(field(capacitance(bank, best[usize::from(bank)])));
        }
        steps.extend(tone_stopped(0x80, step));
        steps
    }

    /// The search over conversions sampled by `sample`.
    fn search<S: Fn(u32) -> u16>(
        sample: S,
        clear: bool,
    ) -> (Result<PhyTxCapSearchOutcome, PhyFault>, std::vec::Vec<Step>) {
        let (result, _, steps) = traced(
            sampled(ReadyAfter::After(0), IDLE, sample),
            |counter, registers, record| {
                crate::tx::calibration::tx_cap_search::<RomShortDelay, _>(
                    counter,
                    registers,
                    request(clear),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        (result, steps)
    }

    /// Each bank's best is the candidate of its largest sample; the first
    /// of equal samples, the larger candidate, stays.
    #[test]
    fn each_bank_s_best_is_its_largest_sample_s_candidate() {
        // Conversions 0 to 7 measure the low bank's 7 down to 0, 8 to 21
        // the high bank's 13 down to 0.
        for (peaks, best) in [
            (&[(5, 9), (12, 9)][..], [2, 9]),
            (&[(0, 9), (8, 9)][..], [7, 13]),
            (&[(7, 9), (21, 9)][..], [0, 0]),
            (&[(3, 9), (4, 9), (10, 9), (11, 9)][..], [4, 11]),
            (&[][..], [7, 13]),
        ] {
            for clear in [false, true] {
                let (result, steps) = search(
                    |conversion| {
                        peaks
                            .iter()
                            .find(|(at, _)| *at == conversion)
                            .map_or(0x100, |(_, sample)| 0x100 + sample)
                    },
                    clear,
                );
                assert_eq!(
                    result,
                    Ok(PhyTxCapSearchOutcome { capacitance: best }),
                    "{peaks:?}"
                );
                assert_eq!(
                    steps,
                    searched(ATTENUATION, clear, best),
                    "{peaks:?} {clear}"
                );
            }
        }
    }

    /// A conversion that never reads ready, or a field's write whose host
    /// never answers, ends the search there: the tone stays for the
    /// environment's take-down.
    #[test]
    fn a_fault_ends_the_search_where_it_happened() {
        let (result, record, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::calibration::tx_cap_search::<RomShortDelay, _>(
                    counter,
                    registers,
                    request(true),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let mut expected = tone_at(0x80, ATTENUATION).to_vec();
        expected.extend(field(capacitance(0, 7)));
        expected.extend(conversion(0x80, ATTENUATION, 40, false, true));
        assert_eq!(steps, expected);
        for stuck in [0, 1, 2, 15, 16, 17] {
            let (result, record, steps) = traced(
                over_host(
                    ReadyAfter::After(0),
                    IDLE,
                    oer_chips_esp32s31_hal::radio::phy::registers::journal::HostAnswers::stuck_from(
                        stuck, no_analog,
                    ),
                ),
                |counter, registers, record| {
                    crate::tx::calibration::tx_cap_search::<RomShortDelay, _>(
                        counter,
                        registers,
                        request(true),
                        record,
                        WaitSite::TxCap,
                    )
                },
            );
            assert_eq!(result, Err(PhyFault::AnalogBus), "{stuck}");
            assert_eq!(record.count(), 1, "{stuck}");
            assert_eq!(
                record.last().map(|wait| wait.site),
                Some(WaitSite::TxCalibrationField),
                "{stuck}"
            );
            let conversions = steps
                .iter()
                .filter(|step| **step == Step::Tx(TransmitEvent::SarSample))
                .count();
            // Two commands a write: a stuck command is its write's.
            assert_eq!(conversions, stuck / 2, "{stuck}");
            assert!(
                !steps.contains(&Step::Tx(TransmitEvent::ToneStop(3))),
                "{stuck}"
            );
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

    /// `phy_tx_cap_init`: in the environment, for channels 1, 6 and 11 the
    /// table frequency, both fields at their largest, on the first the
    /// power attenuation, then the search at the attenuation found; the
    /// environment left at the end.
    #[test]
    fn the_capacitance_visits_its_three_channels_in_the_environment() {
        for clear in [false, true] {
            // Every sample alike: the attenuation's first measurement is
            // within its window, and each bank keeps its largest.
            let target = sample_of(0x28);
            let (result, record, steps) = traced(
                sampled(ReadyAfter::After(0), IDLE, move |_| target),
                |counter, registers, record| {
                    crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                        counter,
                        registers,
                        parameters(clear),
                        record,
                        WaitSite::TxCap,
                    )
                },
            );
            assert_eq!(
                result,
                Ok(PhyTxCapOutcome {
                    capacitance: [7, 13, 7, 13, 7, 13],
                    attenuation: 40,
                }),
                "{clear}"
            );
            assert_eq!(record, PhyRecord::Clean);
            let mut expected = entry(ENVIRONMENT);
            for (index, code) in [1, 6, 11].into_iter().enumerate() {
                expected.extend(channel(code));
                expected.extend(field(capacitance(0, 7)));
                expected.extend(field(capacitance(1, 13)));
                if index == 0 {
                    expected.extend(tone_at(0x80, 40));
                    expected.extend(conversion(0x80, 40, 1, true, false).repeat(2));
                }
                expected.extend(searched(40, clear, [7, 13]));
            }
            expected.extend(exit(ENVIRONMENT, 0x80, 40));
            assert_eq!(steps, expected, "{clear}");
        }
    }

    /// The capacitance over a power alike at every attenuation: its
    /// outcome and the steps of its searches' tone.
    fn at_power(power: i16) -> (Result<PhyTxCapOutcome, PhyFault>, std::vec::Vec<u8>) {
        let sample = sample_of(power);
        let (result, _, steps) = traced(
            sampled(ReadyAfter::After(0), IDLE, move |_| sample),
            |counter, registers, record| {
                crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters(true),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        let tones = steps
            .iter()
            .filter_map(|step| match step {
                Step::Tx(TransmitEvent::TonePath0 {
                    armed: true, step, ..
                }) => Some(*step),
                _ => None,
            })
            .collect();
        (result, tones)
    }

    /// `phy_tx_cap_init`'s attenuation aims at 0x28: a power three from
    /// it on either side ends the attenuation at once, four below moves
    /// it.
    #[test]
    fn the_attenuation_aims_at_forty() {
        for power in [0x25, 0x2b] {
            let (result, _) = at_power(power);
            assert_eq!(result.map(|outcome| outcome.attenuation), Ok(40), "{power}");
        }
        let (result, _) = at_power(0x24);
        assert_ne!(result.map(|outcome| outcome.attenuation), Ok(40));
    }

    /// The attenuation found is every search's: each tone after the
    /// attenuation's own is at it.
    #[test]
    fn the_searches_run_at_the_attenuation_found() {
        let (result, tones) = at_power(0x10);
        let attenuation = result.expect("the capacitance ends").attenuation;
        assert_ne!(attenuation, 40);
        // Each search's tone: armed at its first conversion, at the end.
        let searches = &tones[tones.len() - 3..];
        assert_eq!(searches, [attenuation; 3]);
    }

    /// A frequency never ready is the capacitance's fault at its frequency
    /// site.
    #[test]
    fn a_frequency_never_ready_is_the_fault_at_its_site() {
        let (result, record, _) = traced(
            oer_chips_esp32s31_hal::radio::phy::registers::journal::FrequencyAnswers {
                ready:
                    oer_chips_esp32s31_hal::radio::phy::registers::journal::FrequencyReady::Never,
                rest: answers(ReadyAfter::After(0), IDLE),
            },
            |counter, registers, record| {
                crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters(true),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::FrequencyReady));
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxCapFrequency,
                transaction: Transaction::FrequencyReady,
            })
        );
    }

    /// The environment is left on every way out: a force test of its
    /// entry that runs out, a conversion that never reads ready.
    #[test]
    fn the_environment_is_left_on_every_way_out() {
        let (result, _, steps) = traced(
            answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(3)),
            |counter, registers, record| {
                crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters(true),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::Pbus));
        let mut published = debug_forces(ENVIRONMENT)[..4].to_vec();
        published.extend(work_forces(ENVIRONMENT.pbus_rx_path_value));
        // The work mode's clear of the debug mode rewrites the command
        // word, whose last transaction never ended.
        published.push(PbusCommand {
            debug: false,
            ..published[published.len() - 1]
        });
        assert_eq!(forces(&steps), published);
        assert!(!steps.contains(&Step::TxClock(Some(
            oer_chips_esp32s31_hal::types::PhyClockPair::Enabled
        ))));
        assert_eq!(
            steps.last(),
            Some(&Step::Tx(TransmitEvent::PbusMode { work: true }))
        );

        let (result, record, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters(true),
                    record,
                    WaitSite::TxCap,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let tail = exit(ENVIRONMENT, 0x80, 40);
        assert_eq!(steps[steps.len() - tail.len()..], tail);
    }
}

/// A SAR sample two of whose measurements a point averages to `level`
/// with [`REFERENCE_CODES`] and an offset of 3: `phy_rfcal_pwrctrl`'s
/// average of two `phy_tx_power_db` values, read back.
fn sample_of_level(level: i16) -> u16 {
    (0..0x2000)
        .find(|&sample| {
            let db = crate::tx::calibration::phy_tx_power_db(sample, REFERENCE_CODES, 3);
            (db.wrapping_mul(2).wrapping_add(4) >> 3).max(0) == level
        })
        .expect("a sample of that level")
}

mod power_control_point {
    use super::*;
    use crate::tx::power::{PhyPowerControlPointOutcome, PhyPowerControlPointRequest};

    const TARGET: i16 = 20;

    fn request(base: i16, serial: i16, clear: bool) -> PhyPowerControlPointRequest {
        PhyPowerControlPointRequest {
            identity: 1,
            target: TARGET,
            tone_selector: 0x80,
            base_attenuation: base,
            initial_serial_error: serial,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: clear,
        }
    }

    /// The point over iterations whose errors are `errors`, the last
    /// repeated: its outcome and the attenuation of each iteration's tone.
    fn point(
        base: i16,
        serial: i16,
        errors: &[i16],
    ) -> (
        Result<PhyPowerControlPointOutcome, PhyFault>,
        std::vec::Vec<u8>,
    ) {
        let mut outcome = None;
        let mut tones = std::vec::Vec::new();
        for clear in [false, true] {
            let samples: std::vec::Vec<u16> = errors
                .iter()
                .map(|&error| sample_of_level(TARGET + error))
                .collect();
            let last = samples.len() - 1;
            let (result, record, steps) = traced(
                sampled(ReadyAfter::After(0), IDLE, move |conversion| {
                    samples[(conversion as usize / 4).min(last)]
                }),
                |counter, registers, record| {
                    crate::tx::power::power_control_point::<RomShortDelay, _>(
                        counter,
                        registers,
                        request(base, serial, clear),
                        record,
                        WaitSite::TxPower,
                    )
                },
            );
            assert_eq!(record, PhyRecord::Clean);
            // Each iteration: the tone at its attenuation and two
            // measurements of two conversions; then the tone stopped.
            let iteration = 4 + 4 * conversion(0x80, 0, 1, true, clear).len();
            let (body, stop) = steps.split_at(steps.len() - 2);
            let these: std::vec::Vec<u8> = body
                .chunks(iteration)
                .map(|chunk| match chunk {
                    [_, _, _, Step::Tx(TransmitEvent::TonePath0 { step, .. }), ..] => {
                        let mut expected = tone_at(0x80, *step).to_vec();
                        expected.extend(conversion(0x80, *step, 1, true, clear).repeat(4));
                        assert_eq!(chunk, expected);
                        *step
                    }
                    other => panic!("an iteration: {other:?}"),
                })
                .collect();
            assert_eq!(
                stop,
                tone_stopped(0x80, *these.last().expect("an iteration"))
            );
            assert!(outcome.is_none_or(|outcome| outcome == result));
            outcome = Some(result);
            tones = these;
        }
        (outcome.expect("a run"), tones)
    }

    fn ended(
        base: i16,
        attenuation: u8,
        iterations: u8,
    ) -> Result<PhyPowerControlPointOutcome, PhyFault> {
        Ok(PhyPowerControlPointOutcome {
            identity: 1,
            correction: (i16::from(attenuation) - base).max(-24) as i8,
            attenuation,
            iterations,
        })
    }

    /// No error converges from the second iteration on, not at the first.
    #[test]
    fn no_error_converges_from_the_second_iteration() {
        assert_eq!(point(20, 4, &[0]), (ended(20, 24, 2), std::vec![24, 24]));
    }

    /// An error moves the serial error by itself and, outside ±2, back by
    /// a quarter of it, rounded down.
    #[test]
    fn an_error_moves_the_serial_error_by_itself_and_past_two_back_by_a_quarter() {
        for (error, next) in [(2, 26), (-2, 22), (3, 27), (-3, 22), (8, 30), (-8, 18)] {
            assert_eq!(
                point(20, 4, &[error, 0]),
                (ended(20, next, 2), std::vec![24, next]),
                "{error}"
            );
        }
    }

    /// An error is held within ±24.
    #[test]
    fn an_error_is_held_within_twenty_four() {
        // 30 is held at 24: 4 + 24 - 6.
        assert_eq!(
            point(20, 4, &[30, 0]),
            (ended(20, 42, 2), std::vec![24, 42])
        );
    }

    /// One below after one above converges at once.
    #[test]
    fn minus_one_after_one_converges() {
        assert_eq!(
            point(20, 4, &[1, -1]),
            (ended(20, 25, 2), std::vec![24, 25])
        );
        // The first error is measured against 2: minus one does not stop it.
        assert_eq!(
            point(20, 4, &[-1, 0]),
            (ended(20, 23, 2), std::vec![24, 23])
        );
    }

    /// An attenuation of 0 with a negative error, or of 100 with a
    /// positive one, ends the point.
    #[test]
    fn the_attenuation_s_limits_end_the_point() {
        assert_eq!(point(0, 0, &[-5]), (ended(0, 0, 1), std::vec![0]));
        assert_eq!(point(90, 10, &[5]), (ended(90, 100, 1), std::vec![100]));
        // The limit with an error toward it goes on, and so does the
        // limit with no error at the first iteration.
        assert_eq!(point(0, 0, &[5, 0]), (ended(0, 4, 2), std::vec![0, 4]));
        assert_eq!(point(0, 0, &[0]), (ended(0, 0, 2), std::vec![0, 0]));
        assert_eq!(
            point(90, 10, &[0]),
            (ended(90, 100, 2), std::vec![100, 100])
        );
    }

    /// The serial error is ROM's i16: a base of 100 and a serial error of
    /// 130 ask for 100, held, not a wrapped byte.
    #[test]
    fn the_serial_error_is_sixteen_bits_wide() {
        assert_eq!(
            point(100, 130, &[0]),
            (ended(100, 100, 2), std::vec![100, 100])
        );
    }

    /// Ten iterations at most; the correction is held at -24 from below.
    #[test]
    fn ten_iterations_at_most_and_a_correction_held_at_minus_twenty_four() {
        let tones: std::vec::Vec<u8> = (0..10).map(|iteration| 24 + 3 * iteration).collect();
        assert_eq!(point(20, 4, &[3]), (ended(20, 51, 10), tones));
        assert_eq!(point(50, -40, &[0]), (ended(50, 10, 2), std::vec![10, 10]));
    }

    #[test]
    fn a_conversion_that_never_reads_ready_leaves_the_tone() {
        let (result, record, steps) = traced(
            answers(ReadyAfter::Never, IDLE),
            |counter, registers, record| {
                crate::tx::power::power_control_point::<RomShortDelay, _>(
                    counter,
                    registers,
                    request(20, 4, true),
                    record,
                    WaitSite::TxPower,
                )
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let mut expected = tone_at(0x80, 24).to_vec();
        expected.extend(conversion(0x80, 24, 40, false, true));
        assert_eq!(steps, expected);
    }
}

/// The TX capacitance's byte written whole, alone.
fn capacitance_byte(value: u8) -> std::vec::Vec<Step> {
    alone(|counter, registers, record| {
        crate::analog::i2c::write_byte(
            counter,
            registers,
            routed_byte!(crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::ADDRESS),
            value,
            record,
            WaitSite::TxCalibrationField,
        )
        .expect("the host answers at once");
    })
}

mod tx_power {
    use super::*;
    use crate::tx::power::{PhyTxPowerMode, PhyTxPowerOutcome, PhyTxPowerParameters};

    const CAPACITANCE: [u8; 6] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15];

    fn parameters(already_calibrated: bool, clear: bool) -> PhyTxPowerParameters {
        PhyTxPowerParameters {
            already_calibrated,
            crystal_selector: 0,
            environment: ENVIRONMENT,
            capacitance: CAPACITANCE,
            target_adjustment: 4,
            power_offset: 3,
            initial_attenuation: 40,
            clear_tone_after_ready: clear,
            reference_codes: REFERENCE_CODES,
        }
    }

    /// The run in `mode`: every point's measurement at its target (52),
    /// the reference codes, the conversions before the points in Wi-Fi's
    /// graph, measured at [`REFERENCE_CODES`].
    fn run(
        mode: PhyTxPowerMode,
        already: bool,
        clear: bool,
        ready: ReadyAfter,
        pbus: PbusAnswers,
    ) -> (
        Result<PhyTxPowerOutcome, PhyFault>,
        PhyRecord,
        std::vec::Vec<Step>,
    ) {
        let level = sample_of_level(52);
        let references = match mode {
            PhyTxPowerMode::Wifi => 8,
            PhyTxPowerMode::Bluetooth { .. } => 0,
        };
        traced(
            sampled(ready, pbus, move |conversion| {
                if conversion < references {
                    REFERENCE_CODES[conversion as usize / 4] as u16
                } else {
                    level
                }
            }),
            |counter, registers, record| {
                crate::tx::power::tx_power::<RomShortDelay, _>(
                    counter,
                    registers,
                    parameters(already, clear),
                    mode,
                    record,
                    WaitSite::TxPower,
                )
            },
        )
    }

    /// A frequency never ready is the TX power's fault at its frequency
    /// site, in either mode.
    #[test]
    fn a_frequency_never_ready_is_the_fault_at_its_site() {
        for mode in [
            PhyTxPowerMode::Wifi,
            PhyTxPowerMode::Bluetooth {
                tone_selector: 0x40,
            },
        ] {
            let (result, record, _) = traced(
                oer_chips_esp32s31_hal::radio::phy::registers::journal::FrequencyAnswers {
                    ready: oer_chips_esp32s31_hal::radio::phy::registers::journal::FrequencyReady::Never,
                    rest: answers(ReadyAfter::After(0), IDLE),
                },
                |counter, registers, record| {
                    crate::tx::power::tx_power::<RomShortDelay, _>(
                        counter,
                        registers,
                        parameters(false, true),
                        mode,
                        record,
                        WaitSite::TxPower,
                    )
                },
            );
            assert_eq!(result, Err(PhyFault::FrequencyReady), "{mode:?}");
            assert_eq!(
                record.last(),
                Some(ExhaustedWait {
                    site: WaitSite::TxPowerFrequency,
                    transaction: Transaction::FrequencyReady,
                }),
                "{mode:?}"
            );
        }
    }

    /// A point that converges at its second iteration at `attenuation`,
    /// its tone at `selector`.
    fn converged(selector: u16, attenuation: u8) -> std::vec::Vec<Step> {
        let mut steps = std::vec::Vec::new();
        for _ in 0..2 {
            steps.extend(tone_at(selector, attenuation));
            steps.extend(conversion(selector, attenuation, 1, true, true).repeat(4));
        }
        steps.extend(tone_stopped(selector, attenuation));
        steps
    }

    /// `phy_tx_pwctrl_init_cal_new` in Wi-Fi's graph: in the environment,
    /// for channels 1, 6 and 11 the table frequency and the capacitance's
    /// byte (the channel's low bank, its top two bits set); on the first,
    /// the reference tone and the two reference codes of four conversions
    /// each with their controls 0, 0x5555, then 0xaaaa; then the point.
    #[test]
    fn wi_fi_s_graph_visits_its_three_channels_in_the_environment() {
        for clear in [false, true] {
            let (result, record, steps) = run(
                PhyTxPowerMode::Wifi,
                false,
                clear,
                ReadyAfter::After(0),
                IDLE,
            );
            assert_eq!(record, PhyRecord::Clean);
            // The points: -12 at 40; -12 at 40, +2 on the second; -10 at 42.
            // The first lies below 0..=16: every point shifts by its distance
            // from 12, -24.
            assert_eq!(
                result,
                Ok(PhyTxPowerOutcome {
                    reference_codes: REFERENCE_CODES,
                    power_curve: [12, 14, 14],
                    point_corrections: [-12, -12, -10],
                    power_adjustment: 28,
                    final_attenuation: 42,
                    current_channel: 11,
                    calibration_performed: true,
                }),
                "{clear}"
            );
            let mut expected = entry(ENVIRONMENT);
            for (index, (code, byte, attenuation)) in [(1, 0xd0, 40), (6, 0xd2, 40), (11, 0xd4, 42)]
                .into_iter()
                .enumerate()
            {
                expected.extend(channel(code));
                expected.extend(capacitance_byte(byte));
                if index == 0 {
                    expected.extend(tone_at(0x80, 0x50));
                    for control in [0, 0x5555] {
                        expected.push(Step::Tx(TransmitEvent::Reference(control)));
                        expected.extend(conversion(0x80, 0x50, 1, true, clear).repeat(4));
                    }
                    expected.push(Step::Tx(TransmitEvent::Reference(0xaaaa)));
                }
                expected.extend(converged(0x80, attenuation));
            }
            expected.extend(exit(ENVIRONMENT, 0x80, 42));
            assert_eq!(steps, expected, "{clear}");
        }
    }

    /// Bluetooth's graph in its parent's environment: channel six's
    /// capacitance, then for each channel its table frequency and its
    /// point at Bluetooth's tone, base 8; the reference codes are the
    /// parameters'.
    #[test]
    fn bluetooth_s_graph_writes_channel_six_s_capacitance_then_its_points() {
        let mode = PhyTxPowerMode::Bluetooth {
            tone_selector: 0x40,
        };
        let (result, record, steps) = run(mode, false, true, ReadyAfter::After(0), IDLE);
        assert_eq!(record, PhyRecord::Clean);
        // The points: 32 at 40; 32 at 40, +2; 34 at 42. The first lies
        // above 0..=22: every point shifts by its distance from 10, 22.
        assert_eq!(
            result,
            Ok(PhyTxPowerOutcome {
                reference_codes: REFERENCE_CODES,
                power_curve: [10, 12, 12],
                point_corrections: [32, 32, 34],
                power_adjustment: 74,
                final_attenuation: 42,
                current_channel: 0,
                calibration_performed: true,
            })
        );
        let mut expected = capacitance_byte(0xd2);
        for (code, attenuation) in [(1, 40), (6, 40), (11, 42)] {
            expected.extend(channel(code));
            expected.extend(converged(0x40, attenuation));
        }
        assert_eq!(steps, expected);
    }

    /// `phy_bt_tx_gain_init`'s capacitance: channel six's, the low bank's
    /// third entry with its top two bits set, written whole; a host that
    /// never answers is the bus's fault at the field's site.
    #[test]
    fn bluetooth_s_capacitance_is_channel_six_s_byte() {
        let (result, record, steps) = traced(
            answers(ReadyAfter::After(0), IDLE),
            |counter, registers, record| {
                crate::tx::power::bluetooth_tx_cap(counter, registers, CAPACITANCE, record)
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(steps, capacitance_byte(0xd2));
        let (result, record, _) = traced(
            over_host(
                ReadyAfter::After(0),
                IDLE,
                oer_chips_esp32s31_hal::radio::phy::registers::journal::HostAnswers::stuck_from(
                    0, no_analog,
                ),
            ),
            |counter, registers, record| {
                crate::tx::power::bluetooth_tx_cap(counter, registers, CAPACITANCE, record)
            },
        );
        assert_eq!(result, Err(PhyFault::AnalogBus));
        assert_eq!(
            record.last().map(|wait| wait.site),
            Some(WaitSite::TxCalibrationField)
        );
    }

    /// Calibrated already: no access, the parameters' codes and attenuation.
    #[test]
    fn calibrated_already_makes_no_access() {
        for mode in [
            PhyTxPowerMode::Wifi,
            PhyTxPowerMode::Bluetooth {
                tone_selector: 0x40,
            },
        ] {
            let (result, _, steps) = run(mode, true, true, ReadyAfter::After(0), IDLE);
            assert_eq!(steps, []);
            assert_eq!(
                result,
                Ok(PhyTxPowerOutcome {
                    reference_codes: REFERENCE_CODES,
                    power_curve: [0; 3],
                    point_corrections: [0; 3],
                    power_adjustment: 0,
                    final_attenuation: 40,
                    current_channel: 0,
                    calibration_performed: false,
                })
            );
        }
    }

    /// Wi-Fi's environment is left on every way out; Bluetooth's graph
    /// leaves its parent's.
    #[test]
    fn wi_fi_s_environment_is_left_on_every_way_out() {
        for (ready, pbus, fault) in [
            (ReadyAfter::Never, IDLE, PhyFault::SarReady),
            (
                ReadyAfter::After(0),
                PbusAnswers::StuckFrom(0),
                PhyFault::Pbus,
            ),
        ] {
            let (result, _, steps) = run(PhyTxPowerMode::Wifi, false, true, ready, pbus);
            assert_eq!(result, Err(fault));
            assert_eq!(
                steps.last(),
                Some(&Step::Tx(TransmitEvent::PbusMode { work: true }))
            );
        }
        let (result, _, steps) = run(
            PhyTxPowerMode::Bluetooth {
                tone_selector: 0x40,
            },
            false,
            true,
            ReadyAfter::Never,
            IDLE,
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert!(!steps.iter().any(|step| matches!(
            step,
            Step::Force(_) | Step::Tx(TransmitEvent::PbusMode { .. })
        )));
    }
}

/// A reference conversion ready at its `reads`th read: the tone's arm,
/// trigger and settles, the one observation settle, the reads, the arm
/// cleared as asked and the result read.
fn reference_conversion(selector: u16, step: u8, reads: u16, cleared: bool) -> std::vec::Vec<Step> {
    let mut steps = conversion(selector, step, 0, false, false);
    steps.push(Step::Settle(20));
    steps.extend((0..reads).map(|_| Step::Tx(TransmitEvent::SarReady)));
    if cleared {
        steps.push(path_0(false, selector, step));
    }
    steps.push(Step::Tx(TransmitEvent::SarSample));
    steps
}

mod pwdet {
    use super::*;
    use crate::tx::power_detector::{PhyPwdetOutcome, PhyPwdetParameters};

    fn parameters(already_calibrated: bool, clear: bool) -> PhyPwdetParameters {
        PhyPwdetParameters {
            already_calibrated,
            pbus_tx_path_value: ENVIRONMENT.pbus_tx_path_value,
            pbus_rx_path_value: ENVIRONMENT.pbus_rx_path_value,
            dco: ENVIRONMENT.dco,
            clear_tone_after_ready: clear,
            reference_codes: REFERENCE_CODES,
        }
    }

    fn run(
        answers: SarAnswers<TxDcAnswers<Rest>>,
        already: bool,
        clear: bool,
    ) -> (
        Result<PhyPwdetOutcome, PhyFault>,
        PhyRecord,
        std::vec::Vec<Step>,
    ) {
        traced(answers, |counter, registers, record| {
            crate::tx::power_detector::pwdet::<RomShortDelay, _>(
                counter,
                registers,
                parameters(already, clear),
                record,
                WaitSite::TxPowerDetector,
            )
        })
    }

    /// `phy_pwdet_code_cal`: PBUS's debug mode with the entry's force
    /// tests, the calibration path, the reference tone at 0x50; the
    /// controls 0 and 0x5555, each before four reference conversions whose
    /// average is its code, then 0xaaaa; the tone stopped, the path down,
    /// the exit's force tests and the work mode.
    #[test]
    fn the_codes_are_measured_between_their_controls_in_the_environment() {
        let samples = |conversion: u32| {
            [0x120_u16, 0x121, 0x122, 0x125][conversion as usize % 4]
                + 0x40 * (conversion as u16 / 4)
        };
        for clear in [false, true] {
            for (ready, reads) in [(0, 1), (1, 2)] {
                let (result, record, steps) = run(
                    sampled(ReadyAfter::After(ready), IDLE, samples),
                    false,
                    clear,
                );
                assert_eq!(
                    result,
                    Ok(PhyPwdetOutcome {
                        reference_codes: [0x122, 0x162],
                        calibrated: true,
                        measurement_performed: true,
                    }),
                    "{clear} {ready}"
                );
                assert_eq!(record, PhyRecord::Clean);
                let mut expected = entry(ENVIRONMENT);
                expected.extend(tone_at(0x80, 0x50));
                for control in [0, 0x5555] {
                    expected.push(Step::Tx(TransmitEvent::Reference(control)));
                    for _ in 0..4 {
                        expected.extend(reference_conversion(0x80, 0x50, reads, clear));
                    }
                }
                expected.push(Step::Tx(TransmitEvent::Reference(0xaaaa)));
                expected.extend(exit(ENVIRONMENT, 0x80, 0x50));
                assert_eq!(steps, expected, "{clear} {ready}");
            }
        }
    }

    #[test]
    fn calibrated_already_makes_no_access() {
        let (result, _, steps) = run(answers(ReadyAfter::After(0), IDLE), true, true);
        assert_eq!(steps, []);
        assert_eq!(
            result,
            Ok(PhyPwdetOutcome {
                reference_codes: REFERENCE_CODES,
                calibrated: true,
                measurement_performed: false,
            })
        );
    }

    /// A force test of the entry that runs out takes down the work mode
    /// alone: no force test after it, the path never turned on nor off,
    /// PBUS back in its work mode, whose clear of the debug mode rewrites
    /// the command word of the transaction that never ended.
    #[test]
    fn an_entry_that_runs_out_takes_down_the_work_mode_alone() {
        let all = debug_forces(ENVIRONMENT);
        for stuck in 0..all.len() {
            let (result, record, steps) = run(
                answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)),
                false,
                true,
            );
            assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
            let mut published = all[..=stuck].to_vec();
            published.push(PbusCommand {
                debug: false,
                ..all[stuck]
            });
            assert_eq!(forces(&steps), published, "{stuck}");
            assert_eq!(record.count(), 1, "{stuck}");
            assert!(
                !steps.iter().any(|step| matches!(step, Step::TxClock(_))),
                "{stuck}"
            );
            assert!(
                !steps.contains(&Step::Tx(TransmitEvent::ToneStop(3))),
                "{stuck}"
            );
            assert_eq!(
                steps.last(),
                Some(&Step::Tx(TransmitEvent::PbusMode { work: true }))
            );
            // The record keeps the command that ran out, at the site.
            assert!(
                matches!(
                    record.last(),
                    Some(ExhaustedWait {
                        site: WaitSite::TxPowerDetector,
                        transaction: Transaction::Pbus(_),
                    })
                ),
                "{stuck}"
            );
        }
    }

    /// A conversion that never reads ready ends the codes there: the tone
    /// stopped, the path down, then the work mode, all of it.
    #[test]
    fn a_conversion_that_never_reads_ready_takes_everything_down() {
        let (result, record, steps) = run(answers(ReadyAfter::Never, IDLE), false, true);
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let mut expected = entry(ENVIRONMENT);
        expected.extend(tone_at(0x80, 0x50));
        expected.push(Step::Tx(TransmitEvent::Reference(0)));
        let mut first = conversion(0x80, 0x50, 0, false, false);
        first.push(Step::Settle(20));
        expected.extend(first);
        let tail = exit(ENVIRONMENT, 0x80, 0x50);
        assert_eq!(steps[..expected.len()], expected);
        assert_eq!(steps[steps.len() - tail.len()..], tail);
        assert!(!steps.contains(&Step::Tx(TransmitEvent::SarSample)));
        assert!(!steps.contains(&Step::Tx(TransmitEvent::Reference(0x5555))));
    }
}

/// `steps` equal to `expected`; else a failure naming where they part.
fn same(steps: &[Step], expected: &[Step]) {
    let parted = steps
        .iter()
        .zip(expected)
        .position(|(step, wanted)| step != wanted)
        .unwrap_or(steps.len().min(expected.len()));
    let window = |all: &[Step]| all[parted.saturating_sub(2)..(parted + 4).min(all.len())].to_vec();
    assert!(
        steps == expected,
        "parted at {parted} of {} and {}: {:?} against {:?}",
        steps.len(),
        expected.len(),
        window(steps),
        window(expected)
    );
}

mod tx_dc {
    use super::*;
    use crate::tx::dc_offset::{PhyTxDcMode, PhyTxDcOutcome, PhyTxDcParameters};
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::BasebandFirstResult;
    use oer_chips_esp32s31_hal::types::PhyClockPair;

    const RX_PATH: u8 = 0x21;
    const PARAMETERS: PhyTxDcParameters = PhyTxDcParameters {
        pbus_rx_path_value: RX_PATH,
    };
    const BLUETOOTH: PhyTxDcMode = PhyTxDcMode::Bluetooth { tx_path_value: 5 };
    /// The TX DC word's reads of one iteration over hardware ready at once:
    /// three of the trigger's, one of the ready poll's, two of the
    /// comparators'; and the two of a gain's clear.
    const READS: u32 = 6;
    const GAIN_READS: u32 = 12 * READS + 2;

    /// `phy_txdc_cal`'s eleven entry force tests.
    fn entry_forces() -> [PbusCommand; 11] {
        [
            at(Rfrx, First, 0x80),
            at(Rfrx, Second, 0),
            at(RftxA, Second, 0),
            at(Bb, First, 0x7c),
            at(DcoA, First, 0x100),
            at(DcoB, First, 0x100),
            at(DcoA, Second, 0x100),
            at(DcoB, Second, 0x100),
            at(Bb, Second, 0),
            at(RftxA, First, 0x0b),
            at(RftxB, First, 0x1cf),
        ]
    }

    /// One iteration: its codes forced, Q then I, 2 µs, the trigger's
    /// three read-modify-writes (enable, start clear, start), the ready
    /// poll's observation settle and its read, and the comparators' two
    /// reads.
    fn iteration(first: bool, q: u16, i: u16) -> std::vec::Vec<Step> {
        let mut steps = forced(at(DcoB, First, q)).to_vec();
        steps.extend(forced(at(DcoA, First, i)));
        steps.push(Step::Settle(2));
        for (enable, start) in [(true, !first), (true, false), (true, true)] {
            steps.push(Step::Tx(TransmitEvent::TxDcRead));
            steps.push(Step::Tx(TransmitEvent::TxDcMeasure { enable, start }));
        }
        steps.push(Step::Settle(20));
        steps.extend([Step::Tx(TransmitEvent::TxDcRead); 3]);
        steps
    }

    /// One gain: its force tests, the TX clock, the tone at 600 and 120,
    /// the iterations at `codes` (Q and I alike unless `split`), the found
    /// codes forced, the measurement cleared, then the tone's take-down.
    fn gain(gain: u16, codes: [[u16; 12]; 2], found: [u16; 2]) -> std::vec::Vec<Step> {
        let mut steps = forced(at(Bb, Second, gain)).to_vec();
        steps.extend(forced(at(DcoA, Second, 0x100)));
        steps.extend(forced(at(DcoB, Second, 0x100)));
        steps.push(Step::TxClock(Some(PhyClockPair::Enabled)));
        steps.extend(tone_at(600, 120));
        let [i, q] = codes;
        for k in 0..12 {
            steps.extend(iteration(k == 0, q[k], i[k]));
        }
        steps.extend(forced(at(DcoB, First, found[1])));
        steps.extend(forced(at(DcoA, First, found[0])));
        for start in [true, false] {
            steps.push(Step::Tx(TransmitEvent::TxDcRead));
            steps.push(Step::Tx(TransmitEvent::TxDcMeasure {
                enable: false,
                start,
            }));
        }
        steps.push(Step::Tx(TransmitEvent::ToneStop(0)));
        steps.extend(selectors(600));
        steps.extend(tone_stopped(600, 120));
        steps.extend(tone_stopped(600, 120));
        steps.push(Step::Settle(5));
        steps
    }

    /// The exit's force tests, then PBUS's work mode.
    fn exit_steps() -> std::vec::Vec<Step> {
        let mut steps: std::vec::Vec<Step> =
            work_forces(RX_PATH).into_iter().flat_map(forced).collect();
        steps.push(Step::Tx(TransmitEvent::PbusMode { work: true }));
        steps
    }

    fn run<A: Answers>(
        answers: A,
        mode: PhyTxDcMode,
    ) -> (
        Result<PhyTxDcOutcome, PhyFault>,
        PhyRecord,
        std::vec::Vec<Step>,
    ) {
        traced(answers, |counter, registers, record| {
            crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
                counter,
                registers,
                PARAMETERS,
                mode,
                record,
                WaitSite::TxDcOffset,
            )
        })
    }

    /// Each iteration's comparators as `high` gives them from the
    /// iteration's index in its gain.
    fn by_iteration(
        high: fn(u32) -> [bool; 2],
    ) -> SarAnswers<TxDcAnswers<Rest, impl Fn(u32) -> [bool; 2]>> {
        compared(ReadyAfter::After(0), IDLE, move |earlier| {
            high(earlier % GAIN_READS / READS)
        })
    }

    /// A code's twelve iterations whose comparators all read high: the
    /// steps 124, 63, 32, 17, 9, 5, 3, 2, then 1, subtracted and held at 0.
    const DOWN: [u16; 12] = [256, 132, 69, 37, 20, 11, 6, 3, 1, 0, 0, 0];
    /// All low: added and held at 511.
    const UP: [u16; 12] = [256, 380, 443, 475, 492, 501, 506, 509, 511, 511, 511, 511];

    /// `phy_txdc_cal` in Wi-Fi's graph: the entry's force tests, then for
    /// each of the gains 0, 128, 256, 32 and 160 its twelve iterations; a
    /// code whose comparators read high goes down to 0, low up to 511, and
    /// its found code is the average of its last four.
    #[test]
    fn wi_fi_s_graph_searches_its_five_gains_between_the_entry_and_the_exit() {
        let (result, record, steps) = run(by_iteration(|_| [true, false]), PhyTxDcMode::Wifi);
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(
            result,
            Ok(PhyTxDcOutcome {
                dco: [[0, 511, 256, 256]; 5]
            })
        );
        let mut expected = std::vec![Step::Tx(TransmitEvent::PbusMode { work: false })];
        expected.extend(entry_forces().into_iter().flat_map(forced));
        for code in [0, 128, 256, 32, 160] {
            expected.extend(gain(code, [DOWN, UP], [0, 511]));
        }
        expected.extend(exit_steps());
        same(&steps, &expected);
    }

    /// The found code sums the codes the last four iterations moved to,
    /// rounded to the nearest by its 2: down to 1, then up by one each.
    #[test]
    fn the_found_code_averages_the_last_four_iterations_results() {
        let (result, _, steps) = run(
            by_iteration(|iteration| [iteration < 8, iteration >= 8]),
            PhyTxDcMode::Wifi,
        );
        // I: 2, 3, 4, 5 after the iterations 8 to 11, (14 + 2) / 4.
        // Q: 510, 509, 508, 507, (2034 + 2) / 4.
        assert_eq!(
            result,
            Ok(PhyTxDcOutcome {
                dco: [[4, 509, 256, 256]; 5]
            })
        );
        let i = [256, 132, 69, 37, 20, 11, 6, 3, 1, 2, 3, 4];
        let q = [256, 380, 443, 475, 492, 501, 506, 509, 511, 510, 509, 508];
        let mut expected = std::vec![Step::Tx(TransmitEvent::PbusMode { work: false })];
        expected.extend(entry_forces().into_iter().flat_map(forced));
        expected.extend(gain(0, [i, q], [4, 509]));
        same(&steps[..expected.len()], &expected);
    }

    /// Bluetooth's graph: after the entry, the baseband's first path read
    /// and forced with its bit 1 set, and the TX path forced; three gains,
    /// 0, 128 and 256; the others keep their initial codes.
    #[test]
    fn bluetooth_s_graph_prepares_its_path_and_searches_three_gains() {
        // The baseband's first result with its bit 1 set, as it is set.
        for first in [0x81, 0x83] {
            bluetooth_s_graph_over(first);
        }
    }

    fn bluetooth_s_graph_over(first: u16) {
        let answers = BasebandFirstResult {
            first,
            rest: by_iteration(|_| [false, true]),
        };
        let (result, record, steps) = run(answers, BLUETOOTH);
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(
            result,
            Ok(PhyTxDcOutcome {
                dco: [
                    [511, 0, 256, 256],
                    [511, 0, 256, 256],
                    [511, 0, 256, 256],
                    [256; 4],
                    [256; 4],
                ]
            })
        );
        let mut expected = std::vec![Step::Tx(TransmitEvent::PbusMode { work: false })];
        expected.extend(entry_forces().into_iter().flat_map(forced));
        expected.extend(forced(at(Bb, First, 0x83)));
        expected.extend(forced(at(RftxA, Second, 0x28)));
        for code in [0, 128, 256] {
            expected.extend(gain(code, [UP, DOWN], [511, 0]));
        }
        expected.extend(exit_steps());
        same(&steps, &expected);
    }

    /// A force test of the entry that runs out takes down the work mode
    /// alone; one after it, the exit's force tests too.
    #[test]
    fn a_force_test_that_runs_out_ends_the_search_and_takes_its_levels_down() {
        let entry = entry_forces();
        for mode in [PhyTxDcMode::Wifi, BLUETOOTH] {
            let prefix = match mode {
                PhyTxDcMode::Wifi => 0,
                PhyTxDcMode::Bluetooth { .. } => 2,
            };
            for stuck in 0..entry.len() + prefix {
                let (result, record, steps) = run(
                    answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)),
                    mode,
                );
                assert_eq!(result, Err(PhyFault::Pbus), "{mode:?} {stuck}");
                assert_eq!(record.count(), 1, "{mode:?} {stuck}");
                let published = forces(&steps);
                assert_eq!(published.len(), stuck + 2, "{mode:?} {stuck}");
                assert!(!steps.iter().any(|step| matches!(step, Step::TxClock(_))));
                assert_eq!(
                    steps.last(),
                    Some(&Step::Tx(TransmitEvent::PbusMode { work: true }))
                );
            }
            // The first gain's first force test: the exit's seven follow.
            let stuck = entry.len() + prefix;
            let (result, _, steps) = run(
                answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)),
                mode,
            );
            assert_eq!(result, Err(PhyFault::Pbus), "{mode:?}");
            let published = forces(&steps);
            assert_eq!(published[stuck], at(Bb, Second, 0), "{mode:?}");
            assert_eq!(
                published[stuck + 1..stuck + 8],
                work_forces(RX_PATH),
                "{mode:?}"
            );
            assert!(!steps.iter().any(|step| matches!(step, Step::TxClock(_))));
        }
    }

    /// Comparators that never read ready end the gain: the tone taken
    /// down, the exit's force tests, the work mode; nothing measured after.
    #[test]
    fn comparators_that_never_read_ready_take_every_level_down() {
        let (result, record, steps) = run(answers(ReadyAfter::Never, IDLE), PhyTxDcMode::Wifi);
        assert_eq!(result, Err(PhyFault::TxDcReady));
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxDcOffset,
                transaction: Transaction::TxDcReady,
            })
        );
        let mut tail = std::vec![Step::Tx(TransmitEvent::ToneStop(0))];
        tail.extend(selectors(600));
        tail.extend(tone_stopped(600, 120));
        tail.extend(tone_stopped(600, 120));
        tail.push(Step::Settle(5));
        tail.extend(exit_steps());
        assert_eq!(steps[steps.len() - tail.len()..], tail);
        assert_eq!(
            steps
                .iter()
                .filter(|step| matches!(
                    step,
                    Step::Tx(TransmitEvent::TxDcMeasure {
                        start: true,
                        enable: true
                    })
                ))
                .count(),
            1
        );
    }
}

mod tx_dc_pwdet {
    use super::*;
    use crate::tx::dc_power_detector::{
        PhyTxDcPwdetMode, PhyTxDcPwdetOutcome, PhyTxDcPwdetParameters, PhyTxDcPwdetSearchOutcome,
        PhyTxDcPwdetSearchRequest,
    };
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::{BasebandFirstResult, DcoSamples};
    use oer_chips_esp32s31_hal::types::PhyClockPair;

    const INITIAL: [u16; 4] = [0x100; 4];

    /// The four DCO force tests of `word`, in the archive's order.
    fn dco(word: [u16; 4]) -> std::vec::Vec<Step> {
        let [a_first, b_first, a_second, b_second] = word;
        [
            at(DcoA, First, a_first),
            at(DcoB, First, b_first),
            at(DcoA, Second, a_second),
            at(DcoB, Second, b_second),
        ]
        .into_iter()
        .flat_map(forced)
        .collect()
    }

    /// One measurement of `word`: its force tests, 10 µs, two tone
    /// conversions with the arm cleared, the tone at `step` with
    /// `selector`.
    fn measurement(word: [u16; 4], selector: u16, step: u8) -> std::vec::Vec<Step> {
        let mut steps = dco(word);
        steps.push(Step::Settle(10));
        steps.extend(conversion(selector, step, 1, true, true).repeat(2));
        steps
    }

    /// The search's steps through the measured words `first`, its first
    /// component's codes over the initial word, and `second`, its second's
    /// over the first's result, then the found word forced.
    fn searched(
        first: &[u16],
        found: u16,
        second: &[u16],
        end: u16,
        (selector, step): (u16, u8),
    ) -> std::vec::Vec<Step> {
        let mut steps = std::vec::Vec::new();
        for &code in first {
            steps.extend(measurement([0x100, 0x100, code, 0x100], selector, step));
        }
        for &code in second {
            steps.extend(measurement([0x100, 0x100, found, code], selector, step));
        }
        steps.extend(dco([0x100, 0x100, found, end]));
        steps
    }

    /// `steps` as a run outside PBUS's debug mode publishes them: alone, the
    /// search finds the mode off.
    fn alone_of(steps: std::vec::Vec<Step>) -> std::vec::Vec<Step> {
        steps
            .into_iter()
            .map(|step| match step {
                Step::Force(command) => Step::Force(PbusCommand {
                    debug: false,
                    ..command
                }),
                other => other,
            })
            .collect()
    }

    fn search<A: Answers>(
        answers: A,
    ) -> (
        Result<PhyTxDcPwdetSearchOutcome, PhyFault>,
        PhyRecord,
        std::vec::Vec<Step>,
    ) {
        traced(answers, |counter, registers, record| {
            crate::tx::dc_power_detector::tx_dc_pwdet_search::<RomShortDelay, _, _>(
                counter,
                registers,
                PhyTxDcPwdetSearchRequest {
                    identity: 1,
                    initial: INITIAL,
                    clear_tone_after_ready: true,
                },
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetectorSearch,
            )
        })
    }

    /// A conversion's result of a power whose minimum lies at the codes
    /// 0x108 and 0xf9: four a code away from each.
    fn valley([a, b]: [u16; 2]) -> u16 {
        100 + 4 * a.abs_diff(0x108) + 4 * b.abs_diff(0xf9)
    }

    /// `phy_txdc_cal_pwdet_new` over a valley: for each component, the
    /// prechecks at ten above and below narrow the side whose power is
    /// lower than the other's by more than 15, by five a time, twice at
    /// most; the scan goes up from the upper step until, from its seventh
    /// point on, a power lies 30 above the least, then down the same way;
    /// the component's result is the middle of the codes near the least.
    /// Only the two components move, the second over the first's result,
    /// and the found word is forced last.
    #[test]
    fn the_search_finds_each_component_s_least_power_in_turn() {
        let (result, record, steps) = search(DcoSamples {
            sample: valley,
            rest: answers(ReadyAfter::After(0), IDLE),
        });
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetSearchOutcome {
                identity: 1,
                dco: [0x100, 0x100, 0x108, 0xf9],
                measurements: 44,
            })
        );
        // The first: below lies higher, its step 10, 5, then 0; the scan
        // up from 0x10a to 0x112, down from 0x100 to 0xf8.
        let mut first = std::vec![0x10a, 0xf6, 0x10a, 0xfb];
        first.extend(0x10a..=0x112);
        first.extend((0xf8..=0x100).rev());
        // The second: above lies higher; up from 0x100 to 0x108, down from
        // 0xf6 to 0xee.
        let mut second = std::vec![0x10a, 0xf6, 0x105, 0xf6];
        second.extend(0x100..=0x108);
        second.extend((0xee..=0xf6).rev());
        same(
            &steps,
            &alone_of(searched(&first, 0x108, &second, 0xf9, (0, 0))),
        );
    }

    /// A flat power: the first precheck ends the prechecks, each scan
    /// runs its fifty points, and the middle is the initial code.
    #[test]
    fn a_flat_power_scans_fifty_points_each_way_and_keeps_the_initial_word() {
        let (result, _, steps) = search(DcoSamples {
            sample: |_| 100,
            rest: answers(ReadyAfter::After(0), IDLE),
        });
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetSearchOutcome {
                identity: 1,
                dco: INITIAL,
                measurements: 204,
            })
        );
        same(&steps, &alone_of(flat((0, 0))));
    }

    /// A precheck narrows a step only past 15: a power 15 above on the
    /// upper side of the first component, or on the lower side of the
    /// second, ends the prechecks at their first, as a flat power does.
    #[test]
    fn a_precheck_difference_of_fifteen_narrows_no_step() {
        let (result, _, _) = search(DcoSamples {
            sample: |[a, b]: [u16; 2]| 100 + 15 * u16::from(a == 0x10a) + 15 * u16::from(b == 0xf6),
            rest: answers(ReadyAfter::After(0), IDLE),
        });
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetSearchOutcome {
                identity: 1,
                dco: INITIAL,
                measurements: 204,
            })
        );
    }

    /// A precheck difference of 16 narrows its side's step: above on the
    /// upper side of the first component, or on the lower side of the
    /// second, a second precheck follows at the step of five.
    #[test]
    fn a_precheck_difference_of_sixteen_narrows_its_side() {
        let upper = |[a, _]: [u16; 2]| 100 + 16 * u16::from(a == 0x10a);
        let lower = |[_, b]: [u16; 2]| 100 + 16 * u16::from(b == 0xf6);
        for (side, sample) in [("upper", upper as fn([u16; 2]) -> u16), ("lower", lower)] {
            let (result, _, steps) = search(DcoSamples {
                sample,
                rest: answers(ReadyAfter::After(0), IDLE),
            });
            // One precheck more than a flat power's 204 measurements.
            assert_eq!(
                result.map(|outcome| outcome.measurements),
                Ok(206),
                "{side}"
            );
            let narrowed = match side {
                "upper" => [0x100, 0x100, 0x105, 0x100],
                _ => [0x100, 0x100, 0x100, 0xfb],
            };
            // Alone, the search's force tests are out of the debug mode.
            let values = |commands: std::vec::Vec<PbusCommand>| -> std::vec::Vec<u16> {
                commands.into_iter().map(|command| command.value).collect()
            };
            let forced = values(forces(&dco(narrowed)));
            assert!(
                values(forces(&steps))
                    .windows(forced.len())
                    .any(|window| window == forced.as_slice()),
                "{side}"
            );
        }
    }

    /// A scan ends at a power more than 30 above its least, from its
    /// seventh point on; 30 above goes on. The boundary is the upward
    /// scan's last point, its result the middle of the codes within 20 of
    /// the least.
    #[test]
    fn a_scan_ends_past_thirty_above_its_least_and_its_upward_end_is_the_boundary() {
        let (result, _, _) = search(DcoSamples {
            // Up from 0x10a: six at the least, then 30 above, then 31;
            // down from 0xf6: three at the least, three 25 above, then 31.
            sample: |[a, _]: [u16; 2]| match a {
                0x110 => 130,
                0x111 | 0xf0 => 131,
                0xf1..=0xf3 => 125,
                _ => 100,
            },
            rest: answers(ReadyAfter::After(0), IDLE),
        });
        // The first: eight up, seven down; the codes within the band reach
        // 0x10f up and 0xf4 down, their middle 0x102. The second is flat.
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetSearchOutcome {
                identity: 1,
                dco: [0x100, 0x100, 0x102, 0x100],
                measurements: 2 + 8 + 7 + 2 + 100,
            })
        );
    }

    /// The steps of a search over a flat power, the tone with the
    /// selector and at the step of `tone`.
    fn flat(tone: (u16, u8)) -> std::vec::Vec<Step> {
        let mut codes = std::vec![0x10a, 0xf6];
        codes.extend(0x10a..0x10a + 50);
        codes.extend((0xf6 - 49..=0xf6).rev());
        searched(&codes, 0x100, &codes, 0x100, tone)
    }

    /// A fault ends the search where it happened: no force test or
    /// conversion after it.
    #[test]
    fn a_fault_ends_the_search_where_it_happened() {
        let (result, record, steps) = search(answers(ReadyAfter::Never, IDLE));
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
        let mut expected = dco([0x100, 0x100, 0x10a, 0x100]);
        expected.push(Step::Settle(10));
        expected.extend(conversion(0, 0, 40, false, true));
        same(&steps, &alone_of(expected));
        for stuck in [0, 3, 4] {
            let (result, record, steps) =
                search(answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(stuck)));
            assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
            assert_eq!(record.count(), 1, "{stuck}");
            assert_eq!(forces(&steps).len(), stuck + 1, "{stuck}");
            let measured = steps
                .iter()
                .filter(|step| **step == Step::Tx(TransmitEvent::SarSample))
                .count();
            assert_eq!(measured, if stuck < 4 { 0 } else { 2 }, "{stuck}");
        }
    }

    /// The path's set-up: the TX clock, the power detector, PBUS's debug
    /// mode.
    fn path_up() -> std::vec::Vec<Step> {
        let mut steps = std::vec![Step::TxClock(Some(PhyClockPair::Enabled))];
        steps.extend(power_detector_enabled());
        steps.push(Step::Tx(TransmitEvent::PbusMode { work: false }));
        steps
    }

    fn tx_off() -> [PbusCommand; 5] {
        [
            at(RftxA, First, 0),
            at(RftxB, First, 0),
            at(Bb, First, 0),
            at(Bb, Second, 0),
            at(Rfrx, First, 0),
        ]
    }

    /// The path's take-down: the default codes, TX off, the wide tone
    /// off, the work mode, the TX clock off.
    fn path_down() -> std::vec::Vec<Step> {
        let mut steps = dco(INITIAL);
        steps.extend(tx_off().into_iter().flat_map(forced));
        steps.push(Step::Tx(TransmitEvent::ToneStop(0)));
        steps.extend(selectors(0x80));
        steps.extend(tone_stopped(0x80, 120));
        steps.push(Step::Tx(TransmitEvent::PbusMode { work: true }));
        steps.push(Step::TxClock(Some(PhyClockPair::Disabled)));
        steps
    }

    /// The body's entry: TX and RX off, the wide tone at 120, 1 µs, TX on;
    /// in Bluetooth's use its path.
    fn body_entry(bluetooth: bool) -> std::vec::Vec<Step> {
        let mut forces: std::vec::Vec<PbusCommand> = tx_off().to_vec();
        forces.extend([at(Rfrx, First, 0), at(Bb, First, 0), at(Bb, Second, 0)]);
        let mut steps: std::vec::Vec<Step> = forces.into_iter().flat_map(forced).collect();
        steps.push(Step::Tx(TransmitEvent::ToneStop(0)));
        steps.extend(selectors(0x200));
        steps.push(path_0(true, 0x200, 120));
        steps.push(Step::Settle(1));
        steps.extend(
            [
                at(Rfrx, First, 0x80),
                at(Rfrx, Second, 0),
                at(RftxA, Second, 0),
                at(Bb, First, 0x7c),
                at(DcoA, First, 0x100),
                at(DcoB, First, 0x100),
                at(DcoA, Second, 0x100),
                at(DcoB, Second, 0x100),
                at(Bb, Second, 0),
                at(RftxA, First, 0x0b),
                at(RftxB, First, 0x1cf),
            ]
            .into_iter()
            .flat_map(forced),
        );
        if bluetooth {
            steps.extend(forced(at(Bb, First, 0x83)));
            steps.extend(forced(at(RftxA, Second, 0x28)));
        }
        // The SAR's TX DC mode: its status read.
        steps.push(Step::Tx(TransmitEvent::SarReady));
        steps
    }

    fn run<A: Answers>(
        answers: A,
        mode: PhyTxDcPwdetMode,
    ) -> (
        Result<PhyTxDcPwdetOutcome, PhyFault>,
        PhyRecord,
        std::vec::Vec<Step>,
    ) {
        traced(answers, |counter, registers, record| {
            crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                counter,
                registers,
                PhyTxDcPwdetParameters {
                    dco: [INITIAL; 3],
                    clear_tone_after_ready: true,
                },
                mode,
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetector,
            )
        })
    }

    /// `phy_txdc_cal_pwdet_init`: in its path, the body's entry, then for
    /// the rows of gains 0, 0x80 and 0x100 the TX path (0x1ef, the last
    /// 0x1e7) and the gain forced, then the row's search.
    #[test]
    fn the_rows_are_searched_in_their_path() {
        // Bluetooth's baseband first result with its bit 1 set, as it is
        // set.
        for (mode, bluetooth, first) in [
            (PhyTxDcPwdetMode::Wifi, false, 0x81),
            (PhyTxDcPwdetMode::Bluetooth { tx_path_value: 5 }, true, 0x81),
            (PhyTxDcPwdetMode::Bluetooth { tx_path_value: 5 }, true, 0x83),
        ] {
            let flat = DcoSamples {
                sample: |_| 100,
                rest: answers(ReadyAfter::After(0), IDLE),
            };
            let (result, record, steps) = run(BasebandFirstResult { first, rest: flat }, mode);
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(
                result,
                Ok(PhyTxDcPwdetOutcome {
                    dco: [INITIAL; 3],
                    total_measurements: 612,
                })
            );
            let mut expected = path_up();
            expected.extend(body_entry(bluetooth));
            for (path, gain) in [(0x1ef, 0), (0x1ef, 0x80), (0x1e7, 0x100)] {
                expected.extend(forced(at(RftxB, First, path)));
                expected.extend(forced(at(Bb, Second, gain)));
                expected.extend(self::flat((0x200, 120)));
            }
            expected.extend(path_down());
            same(&steps, &expected);
        }
    }

    /// Each row's search starts from the row's own word: over a flat
    /// power every row keeps it.
    #[test]
    fn each_row_is_searched_from_its_own_word() {
        let rows = [
            [0x100; 4],
            [0x101, 0x0ff, 0x102, 0x0fe],
            [0x0f8, 0x108, 0x0f9, 0x107],
        ];
        let (result, record, _) = traced(
            DcoSamples {
                sample: |_| 100,
                rest: answers(ReadyAfter::After(0), IDLE),
            },
            |counter, registers, record| {
                crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                    counter,
                    registers,
                    PhyTxDcPwdetParameters {
                        dco: rows,
                        clear_tone_after_ready: true,
                    },
                    PhyTxDcPwdetMode::Wifi,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxDcPowerDetector,
                )
            },
        );
        assert_eq!(record, PhyRecord::Clean);
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetOutcome {
                dco: rows,
                total_measurements: 612,
            })
        );
    }

    /// A force test of the body that runs out ends it; the take-down tries
    /// every force test of its own, each running out at the site, and the
    /// body's fault is the answer.
    #[test]
    fn the_take_down_tries_every_force_test_after_the_body_s_fault() {
        let (result, record, steps) = run(
            answers(ReadyAfter::After(0), PbusAnswers::StuckFrom(0)),
            PhyTxDcPwdetMode::Wifi,
        );
        assert_eq!(result, Err(PhyFault::Pbus));
        assert_eq!(record.count(), 10);
        let mut published = std::vec![at(RftxA, First, 0)];
        published.extend(forces(&dco(INITIAL)));
        published.extend(tx_off());
        // The work mode's clear of the debug mode rewrites the last command
        // word, whose transaction never ended.
        published.push(PbusCommand {
            debug: false,
            ..at(Rfrx, First, 0)
        });
        assert_eq!(forces(&steps), published);
        assert_eq!(steps[..path_up().len()], path_up());
        let tail = [
            Step::Tx(TransmitEvent::PbusMode { work: true }),
            Step::TxClock(Some(PhyClockPair::Disabled)),
        ];
        assert_eq!(steps[steps.len() - 2..], tail);
    }

    /// A search's conversion that never reads ready ends the rows: the
    /// whole take-down follows, the fault at the search's site.
    #[test]
    fn a_search_s_fault_takes_the_path_down() {
        let (result, record, steps) = run(answers(ReadyAfter::Never, IDLE), PhyTxDcPwdetMode::Wifi);
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxDcPowerDetectorSearch,
                transaction: Transaction::SarReady,
            })
        );
        let mut expected = path_up();
        expected.extend(body_entry(false));
        expected.extend(forced(at(RftxB, First, 0x1ef)));
        expected.extend(forced(at(Bb, Second, 0)));
        expected.extend(dco([0x100, 0x100, 0x10a, 0x100]));
        expected.push(Step::Settle(10));
        expected.extend(conversion(0x200, 120, 40, false, true));
        expected.extend(path_down());
        same(&steps, &expected);
    }
}
