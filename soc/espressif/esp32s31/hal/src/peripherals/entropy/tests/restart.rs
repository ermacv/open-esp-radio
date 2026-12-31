//! The generator's stop at a failed health test and its start by the next draw, over the
//! journal of its registers and a model of its tests.

use oer_soc_espressif_esp32s31_pac::instances;
use std::cell::Cell;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, Shut, hook::Hooked};
use oer_portable_machine_model::{
    Access, Answers, BlockWords, Direction, JournalLog, Read, RunInstant, Write,
    host_idle::HostIdle,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    lp_peri_clkrst::{LpPericlkrstRngInit, rng_ctrl},
    trng::{self, crc_sync_data, debug_conf, int_raw},
};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::super::{
    Entropy, EntropyError, EntropyRegisters, EntropyStatus, Gate, Generator, PROFILE, RngOpen,
};
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;

const WORD: u32 = 0x0403_0201;

/// The longest that the startup test of 1 024 samples took on a board.
///
/// SOURCE: HW_S31_TRNG_STARTUP_TEST_LENGTH_20261227 (32 to 37 us).
const STARTUP_TEST: Duration = Duration::from_micros(37);

/// A generator whose flag stands until its reset, whatever is written to it.
struct Chip {
    flag: Cell<bool>,
    /// How many of the next starts fail their startup test.
    bad_starts: Cell<u32>,
    /// How long behind such a start the flag rises.
    rises: Duration,
    /// When the last such start was made; none before one and behind a reset.
    failing: Cell<Option<RunInstant>>,
    starts: Cell<u32>,
}

impl Chip {
    fn new(flag: bool, bad_starts: u32, rises: Duration) -> Self {
        Self {
            flag: Cell::new(flag),
            bad_starts: Cell::new(bad_starts),
            rises,
            failing: Cell::new(None),
            starts: Cell::new(0),
        }
    }
}

impl Answers for Chip {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        let at = usize::try_from(write.offset.get()).expect("an offset fits");
        if write.region == regions::lp_periclkrst::REGION
            && at == rng_ctrl::OFFSET
            && write.value & rng_ctrl::LP_RNG_RST_EN_MASK != 0
        {
            self.flag.set(false);
            self.failing.set(None);
        }
        if write.region == regions::trng::REGION
            && at == debug_conf::OFFSET
            && write.value & debug_conf::STARTUP_TEST_START_MASK != 0
        {
            self.starts.set(self.starts.get() + 1);
            if let Some(left) = self.bad_starts.get().checked_sub(1) {
                self.bad_starts.set(left);
                self.failing.set(Some(write.now));
            }
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != regions::trng::REGION {
            return;
        }
        match usize::try_from(read.offset.get()).expect("an offset fits") {
            int_raw::OFFSET => {
                if let Some(at) = self.failing.get()
                    && HostIdle::AfterEachCommand(self.rises).idle(read.now, Some(at))
                {
                    self.flag.set(true);
                }
                block.set(read.offset, u32::from(self.flag.get()));
            }
            crc_sync_data::OFFSET => block.set(read.offset, WORD),
            _ => {}
        }
    }
}

type Log = JournalLog<Chip>;

type Owner<'a> =
    Entropy<&'a Log, Hooked<'a, Log, instances::Trng>, Hooked<'a, Log, instances::LpPericlkrst>>;

/// `body` over a generator's owner, the journal of its registers and its counter: the generator as the bootstrap
/// left it, its bus clock open.
fn over<T>(chip: Chip, body: impl for<'a> FnOnce(&'a Log, Owner<'a>) -> T) -> T {
    found(chip, ClockGate::Enabled, Gate::Open, body)
}

/// The same over a bus clock that the start finds as `clock`, which it tells as `gate`.
fn found<T>(
    chip: Chip,
    clock: ClockGate,
    gate: Gate,
    body: impl for<'a> FnOnce(&'a Log, Owner<'a>) -> T,
) -> T {
    let log = JournalLog::new(chip);
    let word = || LpPericlkrstRngInit::new(Block::hooked_at(&log, instances::LpPericlkrst));
    word().modify_rng_ctrl(|w| {
        w.set_lp_rng_clk_en(clock);
    });
    let before = log.entries().len();
    let (init, output) = trng::trng_divide(Block::hooked_at(&log, instances::Trng));
    let (registers, told) =
        EntropyRegisters::taken(Shut::new(output), Generator::new(Shut::new(init), word()));
    assert_eq!(told, gate);
    assert_eq!(
        log.entries().len(),
        before + 1,
        "one read of the clock's word"
    );
    body(&log, Entropy::new(registers, &log))
}

/// A generator whose bus clock the bootstrap left shut is a stopped one: no word of it is reached, and the first
/// draw starts it.
#[test]
fn a_generator_found_with_its_clock_shut_is_stopped_and_the_first_draw_starts_it() {
    found(
        Chip::new(false, 0, Duration::ZERO),
        ClockGate::Disabled,
        Gate::Shut,
        |log, mut entropy| {
            let before = log.entries().len();
            assert_eq!(entropy.status(), EntropyStatus::Unclocked);
            assert_eq!(log.entries().len(), before);
            assert_eq!(entropy.random(), Ok(WORD));
            assert_eq!(starts(log), 1);
            assert!(entropy.status().is_healthy());
        },
    );
}

/// The run's microseconds since `from`.
fn passed(log: &Log, from: RunInstant) -> u64 {
    log.time().now().saturating_duration_since(from).as_micros()
}

fn starts(log: &Log) -> u32 {
    log.answers().starts.get()
}

/// Every store so far.
fn stores(log: &Log) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

#[test]
fn a_failed_test_costs_one_draw_and_the_next_one_starts_the_generator_again() {
    over(Chip::new(true, 0, Duration::ZERO), |log, mut entropy| {
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        assert_eq!(starts(log), 0, "the refused draw starts nothing");
        assert!(!entropy.status().is_healthy());
        for _ in 0..3 {
            assert_eq!(entropy.random(), Ok(WORD));
        }
        assert_eq!(starts(log), 1, "and one start serves the draws behind it");
        assert!(entropy.status().is_healthy());
    });
}

/// The refused draw leaves the generator stopped: its last stores are the family's stop.
#[test]
fn a_refused_draw_stops_the_generator() {
    over(Chip::new(true, 0, Duration::ZERO), |log, mut entropy| {
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        let refused = stores(log);
        // The stop alone, of a generator that runs.
        over(Chip::new(false, 0, Duration::ZERO), |log, mut entropy| {
            entropy.generator.stop(RngOpen(()));
            assert_eq!(refused, stores(log), "the stop, whole, and nothing else");
        });
    });
}

/// The start and the stop against the atoms that each is made of. The stop ends the tests before it
/// takes what feeds them, and the bus clock, by which the other words are reached, last.
#[test]
fn the_generator_starts_behind_its_reset_and_its_stop_closes_the_bus_clock_last() {
    let made = |step: fn(&mut Generator<Hooked<'_, Log, _>, Hooked<'_, Log, _>>)| {
        over(Chip::new(false, 0, Duration::ZERO), |log, mut entropy| {
            let before = stores(log).len();
            step(&mut entropy.generator);
            stores(log).split_off(before)
        })
    };
    let started = made(|generator| {
        let open = generator.open_bus_clock();
        generator.open_clock(&open);
        generator.assert_reset();
        generator.release_reset();
        generator.configure_noise(&open, &PROFILE);
        generator.configure_health_test(&open, PROFILE.startup_samples);
        generator.enable_sampling(&open);
        generator.start_health_test(&open);
    });
    assert_eq!(
        made(|generator| {
            let _: RngOpen = generator.start(&PROFILE);
        }),
        started
    );
    let stopped = made(|generator| {
        let open = RngOpen(());
        generator.end_health_tests(&open);
        generator.disable_sampling(&open);
        generator.close_clock(&open);
        generator.close_bus_clock(open);
    });
    assert_eq!(made(|generator| generator.stop(RngOpen(()))), stopped);
}

/// The draw's start is the bootstrap's: the same stores in the same order.
#[test]
fn the_next_draw_starts_by_the_bootstrap_s_set_up() {
    over(Chip::new(true, 0, Duration::ZERO), |log, mut entropy| {
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        let before = stores(log).len();
        assert_eq!(entropy.random(), Ok(WORD));
        let drawn = stores(log).split_off(before);
        entropy.generator.stop(RngOpen(()));
        let before = stores(log).len();
        entropy.generator.start(&PROFILE);
        assert_eq!(drawn, stores(log).split_off(before));
    });
}

/// A startup test that fails is seen by the draw that started it, at the first look or a late
/// one, and the generator is stopped for the draw behind it.
#[test]
fn a_startup_test_that_fails_refuses_its_draw_and_the_next_starts_anew() {
    for rises in [Duration::ZERO, STARTUP_TEST] {
        over(Chip::new(true, 2, rises), |log, mut entropy| {
            for draw in 0..3 {
                let from = log.time().now();
                assert_eq!(entropy.random(), Err(EntropyError::HealthTest), "{draw}");
                let took = passed(log, from);
                assert!(took < 80, "the flag ends the wait: {took} us");
                assert_eq!(starts(log), draw);
            }
            assert_eq!(entropy.random(), Ok(WORD));
            assert_eq!(starts(log), 3);
        });
    }
}

/// A failure that rises behind the looks is lost to nobody: the word read then is refused.
#[test]
fn a_test_longer_than_the_looks_is_seen_by_the_read_behind_them() {
    over(Chip::new(true, 0, Duration::ZERO), |log, mut entropy| {
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        assert_eq!(entropy.random(), Ok(WORD));
        log.answers().flag.set(true);
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
    });
}

/// The draw behind a refusal waits out our 80 us, and the one behind it the gap alone.
#[test]
fn only_the_draw_that_starts_the_generator_waits_for_its_test() {
    over(Chip::new(true, 0, Duration::ZERO), |log, mut entropy| {
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        let from = log.time().now();
        assert_eq!(entropy.random(), Ok(WORD));
        let first = passed(log, from);
        assert!((80..100).contains(&first), "{first} us");
        let from = log.time().now();
        assert_eq!(entropy.random(), Ok(WORD));
        assert!(passed(log, from) < 10);
    });
}

/// A failure in the middle of a buffer leaves none of it.
#[test]
fn a_buffer_filled_from_a_failing_generator_is_zero_and_the_next_is_whole() {
    over(Chip::new(false, 0, Duration::ZERO), |log, mut entropy| {
        let mut bytes = [0xff; 7];
        assert_eq!(entropy.fill(&mut bytes), Ok(()));
        assert_eq!(bytes, [1, 2, 3, 4, 1, 2, 3]);
        log.answers().flag.set(true);
        assert_eq!(entropy.fill(&mut bytes), Err(EntropyError::HealthTest));
        assert_eq!(bytes, [0; 7]);
        assert_eq!(entropy.fill(&mut bytes), Ok(()));
        assert_eq!(bytes, [1, 2, 3, 4, 1, 2, 3]);
    });
}

/// The cutoffs a new start writes are the profile's, over whatever stood there.
#[test]
fn a_start_writes_the_profile_s_cutoffs_over_what_stood() {
    over(Chip::new(true, 0, Duration::ZERO), |_, mut entropy| {
        entropy
            .generator
            .words
            .opened(&RngOpen(()))
            .modify_conf(|w| {
                w.set_repetition_value_c(U32::constant::<1>());
            });
        assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
        assert_eq!(entropy.random(), Ok(WORD));
        let conf = entropy.trng.opened(&RngOpen(())).read_conf();
        assert_eq!(conf.repetition_value_c(), PROFILE.repetition_cutoff);
    });
}
