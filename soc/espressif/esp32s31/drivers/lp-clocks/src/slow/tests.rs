//! The measurement over the register journal: timer group zero's
//! frequency counter answered by a model of its count, the target's word
//! as written. Each test reads the order of the stores from the journal.

use core::cell::Cell;
use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_ip_espressif_timg_block::registers::{Calibration, rtccalicfg, rtccalicfg1, rtccalicfg2};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Probe, Read, RunInstant, Unmarked, Write, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstTimg0Calibration;
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};

/// The counter's three words, for its model.
const CONFIGURATION: Offset = offset!(rtccalicfg::OFFSET);
const VALUE: Offset = offset!(rtccalicfg1::OFFSET);
const TIMEOUT: Offset = offset!(rtccalicfg2::OFFSET);

use super::*;

/// The S31's profile: 1024 cycles against 40 MHz, a 1 ms and a 27 ms wait.
const PROFILE: Profile = Profile::new(
    match Hertz::new(40_000_000) {
        Some(rate) => rate,
        None => panic!("the crystal runs"),
    },
    CountedCycles(U32::constant::<1024>()),
    Hertz::constant::<600_000>(),
    match BootWait::new("rc-slow-end-periodic", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    },
    match BootWait::new("rc-slow-runs", Duration::from_micros(7_530)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    },
    match BootWait::new("rc-slow-count", Duration::from_millis(27)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    },
);

/// How a count started by the rising edge of the start ends. Its length is its own number: it counts
/// the crystal's cycles.
#[derive(Clone, Copy)]
enum Ends {
    /// Ready once so many of the crystal's cycles were counted.
    Ready(CrystalCycles),
    /// By the counter's own timeout, once the crystal ran the threshold's cycles: a slow clock that
    /// stands.
    TimedOut,
    /// Never.
    Never,
}

/// The crystal's cycles in a microsecond.
const CYCLES_A_MICRO: u64 = 40;

/// A count of `cycles`.
const fn cycles(cycles: u32) -> CrystalCycles {
    match U32::new(cycles) {
        Ok(cycles) => CrystalCycles(cycles),
        Err(_) => panic!("the field holds the count"),
    }
}

/// The periodic calculation as the earlier stage left it.
#[derive(Clone, Copy, PartialEq)]
enum Periodic {
    /// None runs.
    Off,
    /// One runs and ends at the next sample after the threshold of one.
    Ends,
    /// One runs and never ends.
    Never,
}

/// A model of timer group zero's count: the periodic calculation as
/// `periodic` says, and a started count that ends as `ends` says.
struct Counter {
    cycling: Cell<bool>,
    ending: Cell<bool>,
    periodic: Periodic,
    /// When the count started; none while its start stands clear.
    started: Cell<Option<RunInstant>>,
    ends: Ends,
    /// What the count before gave. It stands until the slow clock has run some cycles of the next.
    before: Option<CrystalCycles>,
}

impl Counter {
    fn new(periodic: Periodic, ends: Ends) -> Self {
        Self {
            cycling: Cell::new(periodic != Periodic::Off),
            ending: Cell::new(false),
            periodic,
            started: Cell::new(None),
            ends,
            before: None,
        }
    }

    /// Whether the crystal has run `cycles` by `now` since the count's start.
    fn has_run(&self, cycles: u32, now: RunInstant) -> bool {
        self.started.get().is_some_and(|at| {
            now.checked_duration_since(at)
                .is_some_and(|passed| passed.as_micros() * CYCLES_A_MICRO >= u64::from(cycles))
        })
    }

    fn ready(&self, now: RunInstant) -> Option<u32> {
        if let Some(CrystalCycles(before)) = self.before.filter(|_| !self.has_run(4_000, now)) {
            return Some(before.get());
        }
        match self.ends {
            Ends::Ready(CrystalCycles(cycles)) => {
                self.has_run(cycles.get(), now).then_some(cycles.get())
            }
            Ends::TimedOut | Ends::Never => None,
        }
    }

    /// Whether the timeout's flag stands at `now`, its threshold in `word`.
    fn timed_out(&self, word: u32, now: RunInstant) -> bool {
        let count = matches!(self.ends, Ends::TimedOut) && self.has_run(threshold(word), now);
        let periodic =
            self.ending.get() && self.periodic == Periodic::Ends && self.started.get().is_none();
        count || periodic
    }
}

/// Whether the configuration's word holds the periodic calculation's bit.
const fn cycling(word: u32) -> bool {
    use rtccalicfg::{RTC_CALI_START_CYCLING_START, RTC_CALI_START_CYCLING_WIDTH};
    U32::<RTC_CALI_START_CYCLING_WIDTH>::field::<RTC_CALI_START_CYCLING_START>(word).get() != 0
}

/// Whether the configuration's word holds the start bit.
const fn started(word: u32) -> bool {
    use rtccalicfg::{RTC_CALI_START_START, RTC_CALI_START_WIDTH};
    U32::<RTC_CALI_START_WIDTH>::field::<RTC_CALI_START_START>(word).get() != 0
}

/// The timeout's threshold in its word.
const fn threshold(word: u32) -> u32 {
    use rtccalicfg2::{RTC_CALI_TIMEOUT_THRES_START, RTC_CALI_TIMEOUT_THRES_WIDTH};
    U32::<RTC_CALI_TIMEOUT_THRES_WIDTH>::field::<RTC_CALI_TIMEOUT_THRES_START>(word).get()
}

impl Answers for Counter {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        if write.region != regions::timg0::REGION {
            return;
        }
        if write.offset == CONFIGURATION {
            self.cycling.set(cycling(write.word));
            self.started
                .set(match (started(write.word), self.started.get()) {
                    (false, _) => None,
                    (true, None) => Some(write.now),
                    (true, since) => since,
                });
        } else if write.offset == TIMEOUT {
            if threshold(write.word) == 1 && self.cycling.get() {
                self.ending.set(true);
            }
        } else {
            // The value word is the counter's own: a store there holds nothing.
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != regions::timg0::REGION {
            return;
        }
        let word = if read.offset == CONFIGURATION {
            use rtccalicfg::{
                RTC_CALI_RDY_START, RTC_CALI_RDY_WIDTH, RTC_CALI_START_CYCLING_START,
                RTC_CALI_START_CYCLING_WIDTH,
            };
            let word = if self.cycling.get() {
                U32::<RTC_CALI_START_CYCLING_WIDTH>::ONES
            } else {
                U32::<RTC_CALI_START_CYCLING_WIDTH>::ZERO
            }
            .place::<RTC_CALI_START_CYCLING_START>(read.word);
            if self.ready(read.now).is_some() {
                U32::<RTC_CALI_RDY_WIDTH>::ONES
            } else {
                U32::<RTC_CALI_RDY_WIDTH>::ZERO
            }
            .place::<RTC_CALI_RDY_START>(word)
        } else if read.offset == VALUE {
            use rtccalicfg1::{RTC_CALI_VALUE_START, RTC_CALI_VALUE_WIDTH};
            // The counted cycles' low bits that the field holds, in a word
            // of nothing else.
            U32::<RTC_CALI_VALUE_WIDTH>::field::<0>(self.ready(read.now).unwrap_or(0))
                .place::<RTC_CALI_VALUE_START>(0)
        } else if read.offset == TIMEOUT {
            use rtccalicfg2::{RTC_CALI_TIMEOUT_START, RTC_CALI_TIMEOUT_WIDTH};
            if self.timed_out(read.word, read.now) {
                U32::<RTC_CALI_TIMEOUT_WIDTH>::ONES
            } else {
                U32::<RTC_CALI_TIMEOUT_WIDTH>::ZERO
            }
            .place::<RTC_CALI_TIMEOUT_START>(read.word)
        } else {
            read.word
        };
        block.set(read.offset, word);
    }
}

type Log = JournalLog<Counter, Unmarked>;

/// The measurement on a journal answered by `counter`, the target's word
/// filled with `target`.
fn run(counter: Counter, target: u32) -> (Log, Result<SlowClockRate, MeasureFailure>) {
    let log = JournalLog::new(counter);
    assert!(log.block(regions::hp_sys_clkrst::REGION, target).is_some());
    let outcome = {
        let log = &log;
        let mut counter =
            FrequencyCounter::new(Calibration::new(Block::hooked_at(log, instances::Timg0)));
        let mut clock = CalibrationClock::new(HpSysClkrstTimg0Calibration::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        )));
        let ticking = log.read_time();
        let budget = BootBudget::below(Duration::from_secs(1), Duration::from_secs(9))
            .expect("the budget lies below the watchdog");
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget);
        measure(&mut counter, &mut clock, &PROFILE, &deadline)
    };
    (log, outcome)
}

/// The stores the journal shows, by word: what the fake of the family's
/// tests logged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A store of the target's word.
    Target,
    /// A store of the count's configuration, its start bit as stored.
    Configuration { start: bool },
    /// A store of the counter's timeout, its threshold as stored.
    Threshold(u32),
}

fn steps(log: &Log) -> Vec<Step> {
    fn counter(at: &Probe) -> Calibration<Hooked<'_, Probe, instances::Timg0>> {
        Calibration::new(Block::hooked(at))
    }
    let told = log.told(&[
        |at| {
            HpSysClkrstTimg0Calibration::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
                Block::hooked(at),
            )
            .read_timergrp0_tgrt_ctrl0();
            Step::Target
        },
        |at| Step::Configuration {
            start: counter(at).read_rtccalicfg().rtc_cali_start(),
        },
        |at| {
            Step::Threshold(
                counter(at)
                    .read_rtccalicfg2()
                    .rtc_cali_timeout_thres()
                    .get(),
            )
        },
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// A periodic calculation's end: the threshold of one.
const END_PERIODIC: Step = Step::Threshold(1);

/// The stores of a count from its selection to its take-down: the target
/// and the divider; the periodic bit, the cycles, the timeout, the start's
/// rising edge; the start cleared; the divider and the target.
const COUNT: [Step; 10] = [
    Step::Target,
    Step::Target,
    Step::Configuration { start: false },
    Step::Configuration { start: false },
    Step::Threshold(1024 << 10),
    Step::Configuration { start: false },
    Step::Configuration { start: true },
    Step::Configuration { start: false },
    Step::Target,
    Step::Target,
];

#[test]
fn a_ready_count_is_the_rate_of_the_crystal_cycles_it_counted() {
    // 1024 cycles of a 136 kHz clock: 301 176 crystal cycles.
    let (log, outcome) = run(Counter::new(Periodic::Off, Ends::Ready(cycles(301_176))), 0);
    let rate = outcome.expect("a rate");
    assert_eq!(rate.rate().get(), 136_000);
    assert_eq!(rate.slow_cycles(), 1024);
    assert_eq!(rate.crystal_cycles(), 301_176);
    assert_eq!(steps(&log), COUNT);
}

/// The end and the value of the count before stand behind the start of the next: they are not taken for its own.
#[test]
fn a_count_is_not_answered_by_the_one_before_it() {
    let counter = Counter {
        before: Some(cycles(9_412)),
        ..Counter::new(Periodic::Off, Ends::Ready(cycles(301_176)))
    };
    let (_, outcome) = run(counter, 0);
    assert_eq!(outcome.expect("a rate").rate().get(), 136_000);
}

#[test]
fn a_running_periodic_calculation_ends_before_the_clock_is_selected() {
    let (log, outcome) = run(
        Counter::new(Periodic::Ends, Ends::Ready(cycles(301_176))),
        0,
    );
    assert!(outcome.is_ok());
    let steps = steps(&log);
    assert_eq!(steps.first(), Some(&END_PERIODIC));
    assert_eq!(steps.get(1..), Some(&COUNT[..]));
}

#[test]
fn a_periodic_calculation_that_never_ends_is_refused_before_any_count() {
    // The target's word is left as found: a code no source names.
    let (log, outcome) = run(Counter::new(Periodic::Never, Ends::Never), u32::MAX);
    assert_eq!(
        outcome,
        Err(MeasureFailure::Wait(WaitFailure::TimedOut(
            "rc-slow-end-periodic"
        )))
    );
    assert_eq!(steps(&log), [END_PERIODIC]);
}

#[test]
fn every_end_of_a_count_takes_the_count_then_the_selection_down() {
    for (ends, failure) in [
        (
            Ends::TimedOut,
            MeasureFailure::Count(SlowClockFailure::Timeout),
        ),
        (
            Ends::Never,
            MeasureFailure::Wait(WaitFailure::TimedOut("rc-slow-count")),
        ),
        (
            Ends::Ready(cycles(0)),
            MeasureFailure::Count(SlowClockFailure::NoCount),
        ),
        // 600 005 Hz, the first count above the profile's highest.
        (
            Ends::Ready(cycles(68_266)),
            MeasureFailure::Count(SlowClockFailure::RateOutOfRange),
        ),
    ] {
        let (log, outcome) = run(Counter::new(Periodic::Off, ends), 0);
        assert_eq!(outcome, Err(failure));
        assert_eq!(steps(&log), COUNT);
    }
}

#[test]
fn the_highest_rate_is_one() {
    let (_, outcome) = run(Counter::new(Periodic::Off, Ends::Ready(cycles(68_267))), 0);
    assert_eq!(outcome.map(|rate| rate.rate().get()), Ok(599_997));
}

#[test]
fn the_profile_s_timeout_is_its_cycles_shifted_by_ten() {
    assert_eq!(PROFILE.cycles().0.get(), 1024);
    assert_eq!(PROFILE.timeout().0.get(), 1024 << 10);
    let most = Profile::new(
        PROFILE.crystal,
        CountedCycles(U32::constant::<{ (1 << 15) - 1 }>()),
        PROFILE.highest,
        PROFILE.end_periodic,
        PROFILE.runs,
        PROFILE.count,
    );
    assert_eq!(most.timeout().0.get(), ((1 << 15) - 1) << 10);
}
