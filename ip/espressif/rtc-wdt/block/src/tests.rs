//! The watchdogs' atoms over the journal, answered by a model of the
//! block's two write protections: a store to a guarded word lands only
//! while its write-protect word holds the key.

use std::vec::Vec;

use oer_ip_espressif_testing_words::RTC_WDT as FACTS;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, JournalLog, Probe, Read, Region, Unmarked, Write, offset,
};
use oer_portable_values_address_space::Offset;

use super::*;
use crate::registers::{
    SIZE, SuperWatchdog as SuperWords, Watchdog as Words, config0, config1, config2, swd_config,
    swd_wprotect, wprotect,
};

/// The tests' instance of the block.
struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}
const REGION: Region = Region::of::<Unit>();

const KEY: Offset = offset!(wprotect::OFFSET);
const CONFIG0: Offset = offset!(config0::OFFSET);
const CONFIG1: Offset = offset!(config1::OFFSET);
const CONFIG2: Offset = offset!(config2::OFFSET);
const SWD_KEY: Offset = offset!(swd_wprotect::OFFSET);
const SWD_CONFIG: Offset = offset!(swd_config::OFFSET);
/// The key of both protections.
const UNLOCK: u32 = WdtWkey::Unlock.bits().get();

/// The block's two protections: each key's word with the words that it guards.
struct Protection;

impl Answers for Protection {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == REGION).then_some(&FACTS)
    }

    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        let locked = |key: Offset, guarded: &[Offset]| {
            guarded.contains(&write.offset) && block.word(key) != UNLOCK
        };
        if locked(KEY, &[CONFIG0, CONFIG1, CONFIG2]) || locked(SWD_KEY, &[SWD_CONFIG]) {
            // The hardware drops a store to a locked word.
            block.set(write.offset, write.before);
        }
    }
}

type Log = JournalLog<Protection, Unmarked>;

fn journal(fill: u32) -> Log {
    let log = JournalLog::new(Protection);
    log.fill(fill);
    log
}

fn rtc(log: &Log) -> Words<Hooked<'_, Log, Unit>> {
    Words::new(Block::hooked_at(log, Unit))
}

/// What a store did, word by word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Key(u32),
    Hold(u32),
    NextHold(u32),
    /// A store of `CONFIG0`: both stages' actions, the enable and the flash
    /// boot protection as stored, and whether a sleep pauses it.
    Config {
        pauses: bool,
        stage0: u32,
        stage1: u32,
        enabled: bool,
        flash_boot: bool,
    },
    Feed,
    SuperKey(u32),
    AutoFeed(bool),
}

fn steps(log: &Log) -> Vec<Step> {
    type At<'p> = Hooked<'p, Probe, Unit>;
    fn rtc(at: &Probe) -> Words<At<'_>> {
        Words::new(Block::hooked(at))
    }
    fn swd(at: &Probe) -> SuperWords<At<'_>> {
        SuperWords::new(Block::hooked(at))
    }
    let told = log.told(&[
        |at| Step::Key(rtc(at).read_wprotect().wdt_wkey()),
        |at| Step::Hold(rtc(at).read_config1().wdt_stg0_hold()),
        |at| Step::NextHold(rtc(at).read_config2().wdt_stg1_hold()),
        |at| {
            let word = rtc(at).read_config0();
            Step::Config {
                pauses: word.wdt_pause_in_slp() == WatchdogPause::Paused,
                stage0: word.wdt_stg0().get(),
                stage1: word.wdt_stg1().get(),
                enabled: word.wdt_en(),
                flash_boot: word.wdt_flashboot_mod_en(),
            }
        },
        |at| {
            rtc(at).trigger_feed_feed();
            Step::Feed
        },
        |at| Step::SuperKey(swd(at).read_swd_wprotect().swd_wkey()),
        |at| Step::AutoFeed(swd(at).read_swd_config().swd_auto_feed_en()),
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// A hold of 1 365 795 ticks: nine seconds at 151 755 Hz.
const HOLD: Stage0Hold = match Stage0Hold::of(SlowTicks::new(1_365_795)) {
    Some(hold) => hold,
    None => panic!("the word carries it"),
};

const ONE: Stage0 = Stage0 {
    hold: HOLD,
    action: StageAction::ResetRtc,
};

const NEXT: Stage1 = Stage1 {
    hold: match Stage1Hold::of(SlowTicks::new(544_001)) {
        Some(hold) => hold,
        None => panic!("the word carries it"),
    },
    action: StageAction::ResetRtc,
};

#[test]
fn a_second_stage_has_its_hold_as_it_is_and_one_that_was_on_goes_off_without_it() {
    let log = journal(0);
    let armed = RtcWatchdog::new(rtc(&log)).arm(ONE, Some(NEXT));
    assert_eq!(
        steps(&log)[1..4],
        [
            Step::Hold(1_365_795 >> 1),
            Step::NextHold(544_001),
            Step::Config {
                pauses: true,
                stage0: 4,
                stage1: 4,
                enabled: false,
                flash_boot: false
            },
        ]
    );
    let _again = armed.disarm().arm(ONE, None);
    assert_eq!(rtc(&log).read_config0().wdt_stg1().get(), 0);
}

#[test]
fn an_arm_writes_the_hold_and_the_action_before_the_feed_and_the_enable_last() {
    let log = journal(0);
    let _armed = RtcWatchdog::new(rtc(&log)).arm(ONE, None);
    assert_eq!(
        steps(&log),
        [
            Step::Key(UNLOCK),
            Step::Hold(1_365_795 >> 1),
            Step::Config {
                pauses: true,
                stage0: 4,
                stage1: 0,
                enabled: false,
                flash_boot: false
            },
            Step::Feed,
            Step::Config {
                pauses: true,
                stage0: 4,
                stage1: 0,
                enabled: true,
                flash_boot: false
            },
            Step::Key(0),
        ]
    );
}

#[test]
fn a_disarm_clears_the_enable_and_the_protection_and_keeps_the_action() {
    let log = journal(u32::MAX);
    let armed = RtcWatchdog::new(rtc(&log)).arm(
        Stage0 {
            hold: HOLD,
            action: StageAction::ResetSystem,
        },
        Some(NEXT),
    );
    let _disarmed = armed.disarm();
    let words = rtc(&log);
    let config = words.read_config0();
    assert!(!config.wdt_en());
    assert!(!config.wdt_flashboot_mod_en());
    assert_eq!((config.wdt_stg0().get(), config.wdt_stg1().get()), (3, 4));
    assert_eq!(words.read_config1().wdt_stg0_hold(), 1_365_795 >> 1);
    assert_eq!(steps(&log).last(), Some(&Step::Key(0)));
}

/// It counts through a sleep only where that was asked of it, and the next arming takes it back.
#[test]
fn a_sleep_pauses_it_until_it_is_asked_to_count_through_one() {
    for fill in [0, u32::MAX] {
        let log = journal(fill);
        let mut armed = RtcWatchdog::new(rtc(&log)).arm(ONE, None);
        let armed_steps = steps(&log).len();
        armed.count_in_sleep();
        let asked = Step::Config {
            pauses: false,
            stage0: 4,
            stage1: 0,
            enabled: true,
            flash_boot: false,
        };
        assert_eq!(
            steps(&log)[armed_steps..],
            [Step::Key(UNLOCK), asked, Step::Key(0)]
        );
        let _again = armed.disarm().arm(ONE, None);
        assert_eq!(
            rtc(&log).read_config0().wdt_pause_in_slp(),
            WatchdogPause::Paused
        );
    }
}

#[test]
fn a_feed_lies_between_the_key_and_the_lock() {
    let log = journal(0);
    let mut armed = RtcWatchdog::new(rtc(&log)).arm(ONE, None);
    let armed_steps = steps(&log).len();
    armed.feed();
    assert_eq!(
        steps(&log)[armed_steps..],
        [Step::Key(UNLOCK), Step::Feed, Step::Key(0)]
    );
}

#[test]
fn the_super_watchdog_s_automatic_feed_is_set_inside_its_own_key() {
    let log = journal(0);
    SuperWatchdog::new(SuperWords::new(Block::hooked_at(&log, Unit))).feed_automatically();
    assert_eq!(
        steps(&log),
        [
            Step::SuperKey(UNLOCK),
            Step::AutoFeed(true),
            Step::SuperKey(0)
        ]
    );
    let words = SuperWords::new(Block::hooked_at(&log, Unit));
    assert!(words.read_swd_config().swd_auto_feed_en());
}

#[test]
fn a_store_without_the_key_is_lost() {
    // The model's own check: the RTC watchdog's key does not open the
    // super watchdog's word, and a locked word keeps what it held.
    let log = journal(0);
    let mut words = rtc(&log);
    words.modify_wprotect(|w| {
        w.set_wdt_wkey(WdtWkey::Unlock);
    });
    let mut swd = SuperWords::new(Block::hooked_at(&log, Unit));
    swd.modify_swd_config(|w| {
        w.set_swd_auto_feed_en();
    });
    assert!(!swd.read_swd_config().swd_auto_feed_en());
    words.modify_wprotect(|w| {
        w.set_wdt_wkey(WdtWkey::Lock);
    });
    words.modify_config0(|w| {
        w.set_wdt_en();
    });
    assert!(!words.read_config0().wdt_en());
}

#[test]
fn a_hold_is_its_ticks_halved_and_one_the_word_cannot_carry_is_refused() {
    // Stage 1's is not halved.
    let most = u64::from(u32::MAX);
    assert_eq!(
        Stage1Hold::of(SlowTicks::new(most)),
        Some(Stage1Hold(u32::MAX))
    );
    assert_eq!(Stage1Hold::of(SlowTicks::new(most + 1)), None);
    assert_eq!(Stage0Hold::of(SlowTicks::new(5)), Some(Stage0Hold(2)));
    assert_eq!(
        Stage0Hold::of(SlowTicks::new(u64::from(u32::MAX) * 2 + 1)),
        Some(Stage0Hold(u32::MAX))
    );
    assert_eq!(
        Stage0Hold::of(SlowTicks::new(u64::from(u32::MAX) * 2 + 2)),
        None
    );
}
