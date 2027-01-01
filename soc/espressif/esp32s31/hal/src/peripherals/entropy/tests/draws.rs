//! A draw: the generator's start, its words, the look at its flag and its stop, over the journal of its registers
//! and a model of its tests.

use oer_soc_espressif_esp32s31_pac::instances;
use std::cell::{Cell, RefCell};
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, Shut, hook::Hooked};
use oer_portable_machine_model::{
    Access, Answers, BlockWords, Direction, JournalLog, Read, RunInstant, Write,
    host_idle::HostIdle,
};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_pac::{
    lp_peri_clkrst::{LpPericlkrstRngInit, rng_ctrl},
    trng::{self, crc_sync_data, debug_conf, int_raw},
};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::super::{
    Entropy, EntropyError, EntropyRegisters, Generator, PROFILE, READ_GAP, RngOpen,
};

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
    started: Cell<Option<RunInstant>>,
    /// When each word and the flag was read.
    words: RefCell<Vec<RunInstant>>,
    looks: RefCell<Vec<RunInstant>>,
}

impl Chip {
    fn new(flag: bool, bad_starts: u32, rises: Duration) -> Self {
        Self {
            flag: Cell::new(flag),
            bad_starts: Cell::new(bad_starts),
            rises,
            failing: Cell::new(None),
            starts: Cell::new(0),
            started: Cell::new(None),
            words: RefCell::new(Vec::new()),
            looks: RefCell::new(Vec::new()),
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
            self.started.set(Some(write.now));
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
                self.looks.borrow_mut().push(read.now);
                if let Some(at) = self.failing.get()
                    && HostIdle::AfterEachCommand(self.rises).idle(read.now, Some(at))
                {
                    self.flag.set(true);
                }
                block.set(read.offset, u32::from(self.flag.get()));
            }
            crc_sync_data::OFFSET => {
                self.words.borrow_mut().push(read.now);
                block.set(read.offset, WORD);
            }
            _ => {}
        }
    }
}

type Log = JournalLog<Chip>;

type Owner<'a> =
    Entropy<&'a Log, Hooked<'a, Log, instances::Trng>, Hooked<'a, Log, instances::LpPericlkrst>>;

/// `body` over a generator's owner, and the journal of its registers and its counter.
fn over<T>(chip: Chip, body: impl for<'a> FnOnce(&'a Log, Owner<'a>) -> T) -> T {
    let log = JournalLog::new(chip);
    let clock = LpPericlkrstRngInit::new(Block::hooked_at(&log, instances::LpPericlkrst));
    let (init, output) = trng::trng_divide(Block::hooked_at(&log, instances::Trng));
    let registers =
        EntropyRegisters::new(Shut::new(output), Generator::new(Shut::new(init), clock));
    body(&log, Entropy::new(registers, &log))
}

/// A generator whose tests pass.
fn good() -> Chip {
    Chip::new(false, 0, Duration::ZERO)
}

fn starts(log: &Log) -> u32 {
    log.answers().starts.get()
}

fn between(from: RunInstant, to: RunInstant) -> u64 {
    to.saturating_duration_since(from).as_micros()
}

/// Every store so far.
fn stores(log: &Log) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The stores of one start and one stop, whatever lies between.
fn start_and_stop() -> Vec<Access> {
    over(good(), |log, mut entropy| {
        let generator = &mut entropy.registers.generator;
        let open = generator.start(&PROFILE);
        generator.stop(&open);
        stores(log)
    })
}

/// A draw is one start, 80 us for the startup test, the words with their gap, the flag behind the last of them and
/// one stop; and the next draw is the same again.
#[test]
fn a_draw_starts_the_generator_reads_the_flag_last_and_stops_it() {
    over(good(), |log, mut entropy| {
        for draw in 1..=2 {
            let before = stores(log).len();
            log.answers().words.borrow_mut().clear();
            log.answers().looks.borrow_mut().clear();
            assert_eq!(entropy.random_bytes::<7>(), Ok([1, 2, 3, 4, 1, 2, 3]));
            assert_eq!(starts(log), draw);
            assert_eq!(stores(log).split_off(before), start_and_stop());
            let started = log.answers().started.get().unwrap();
            let (words, looks) = (log.answers().words.borrow(), log.answers().looks.borrow());
            let (&[first, second], &[look]) = (&words[..], &looks[..]) else {
                panic!("two words and one look: {words:?} {looks:?}")
            };
            let waited = between(started, first);
            assert!((80..100).contains(&waited), "{waited} us");
            assert!(between(first, second) >= READ_GAP.as_micros());
            assert!(look > second);
        }
    });
}

/// Nothing of the generator is touched for no octet, nor as its owner is made.
#[test]
fn a_draw_of_nothing_starts_nothing() {
    over(good(), |log, mut entropy| {
        assert_eq!(entropy.fill(&mut []), Ok(()));
        assert!(log.entries().is_empty());
    });
}

/// A flag that an earlier stage's generator left is no failure of a draw: its start begins with the reset.
#[test]
fn a_flag_of_the_past_refuses_nothing() {
    over(Chip::new(true, 0, Duration::ZERO), |_, mut entropy| {
        assert_eq!(entropy.random(), Ok(WORD));
        assert_eq!(entropy.failures(), 0);
    });
}

/// A test that fails refuses its draw, whenever it does until the last word, and leaves no octet of it. The
/// generator is stopped as behind any draw, no second start is made, and the next draw is whole.
#[test]
fn a_failed_test_refuses_its_draw_alone_and_the_generator_is_stopped() {
    let late = Duration::from_micros(82);
    for rises in [Duration::ZERO, STARTUP_TEST, late] {
        over(Chip::new(false, 2, rises), |log, mut entropy| {
            for draw in 1..=2 {
                let before = stores(log).len();
                let mut bytes = [0xff; 15];
                assert_eq!(entropy.fill(&mut bytes), Err(EntropyError::HealthTest));
                assert_eq!(bytes, [0; 15]);
                assert_eq!((starts(log), entropy.failures()), (draw, draw));
                assert_eq!(stores(log).split_off(before), start_and_stop());
            }
            assert_eq!(entropy.random(), Ok(WORD));
            assert_eq!(entropy.failures(), 2);
        });
    }
}

/// The start and the stop against the atoms that each is made of. The stop ends the tests before it
/// takes what feeds them, and the bus clock, by which the other words are reached, last.
#[test]
fn the_generator_starts_behind_its_reset_and_its_stop_closes_the_bus_clock_last() {
    let made = |step: fn(&mut Generator<Hooked<'_, Log, _>, Hooked<'_, Log, _>>)| {
        over(good(), |log, mut entropy| {
            step(&mut entropy.registers.generator);
            stores(log)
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
        generator.close_bus_clock();
    });
    assert_eq!(made(|generator| generator.stop(&RngOpen(()))), stopped);
}
