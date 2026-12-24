//! The watchdogs' atoms over the journal, answered by a model of the
//! block's two write protections: a store to a guarded word lands only
//! while its write-protect word holds the key.

use core::cell::Cell;
use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{
    Answers, Direction, JournalBlock, JournalLog, Read, Unmarked, Write, offset,
};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::rtc_wdt::{
    LpWdt, LpWdtSwd, config0, config1, config2, feed, swd_config, swd_wprotect, wprotect,
};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

const KEY: Offset = offset!(wprotect::OFFSET);
const CONFIG0: Offset = offset!(config0::OFFSET);
const CONFIG1: Offset = offset!(config1::OFFSET);
const CONFIG2: Offset = offset!(config2::OFFSET);
const FEED: Offset = offset!(feed::OFFSET);
const SWD_KEY: Offset = offset!(swd_wprotect::OFFSET);
const SWD_CONFIG: Offset = offset!(swd_config::OFFSET);
/// The key of both protections, as the vendor names it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:25-27`.
const UNLOCK: u32 = 0x50D8_3AA1;

/// One write protection: its key's word, the words it guards and what
/// they hold.
struct Lock<const N: usize> {
    key: Offset,
    guarded: [Offset; N],
    unlocked: Cell<bool>,
    held: [Cell<u32>; N],
}

impl<const N: usize> Lock<N> {
    fn new(key: Offset, guarded: [Offset; N], fill: u32) -> Self {
        Self {
            key,
            guarded,
            unlocked: Cell::new(fill == UNLOCK),
            held: core::array::from_fn(|_| Cell::new(fill)),
        }
    }

    /// What the word holds after `write`, or `None` for a word it does not
    /// know.
    fn kept(&self, write: &Write) -> Option<u32> {
        if write.offset == self.key {
            self.unlocked.set(write.word == UNLOCK);
            return Some(write.word);
        }
        let index = self
            .guarded
            .iter()
            .position(|offset| *offset == write.offset)?;
        if self.unlocked.get() {
            self.held[index].set(write.word);
            Some(write.word)
        } else {
            // The hardware drops a store to a locked word.
            Some(self.held[index].get())
        }
    }
}

/// The block's two protections.
struct Protection {
    rtc: Lock<3>,
    swd: Lock<1>,
}

impl Protection {
    fn new(fill: u32) -> Self {
        Self {
            rtc: Lock::new(KEY, [CONFIG0, CONFIG1, CONFIG2], fill),
            swd: Lock::new(SWD_KEY, [SWD_CONFIG], fill),
        }
    }
}

impl Answers for Protection {
    fn kept(&self, write: &Write) -> u32 {
        self.rtc
            .kept(write)
            .or_else(|| self.swd.kept(write))
            .unwrap_or(write.word)
    }

    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read) -> u32 {
        read.written()
    }
}

type Log = JournalLog<Protection, Unmarked>;

fn journal(fill: u32) -> (Log, JournalBlock) {
    let mut log = JournalLog::new(Protection::new(fill));
    let memory = log.block(regions::lp_wdt::REGION, fill);
    (log, memory)
}

fn rtc(log: &Log, memory: JournalBlock) -> LpWdt<oer_portable_machine_mmio::hook::Hooked<'_, Log>> {
    LpWdt::new(Block::hooked(log, memory).expect("the words"))
}

/// What a store did, word by word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Key(u32),
    Hold(u32),
    NextHold(u32),
    /// A store of `CONFIG0`: both stages' actions, the enable and the flash
    /// boot protection as stored.
    Config {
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
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            let word = access.value;
            if access.offset == KEY {
                Step::Key(word)
            } else if access.offset == CONFIG1 {
                Step::Hold(word)
            } else if access.offset == CONFIG2 {
                Step::NextHold(word)
            } else if access.offset == CONFIG0 {
                use config0::{
                    WDT_EN_START, WDT_EN_WIDTH, WDT_FLASHBOOT_MOD_EN_START,
                    WDT_FLASHBOOT_MOD_EN_WIDTH, WDT_STG0_START, WDT_STG0_WIDTH, WDT_STG1_START,
                    WDT_STG1_WIDTH,
                };
                use oer_portable_values_bounded::bits::U32;
                Step::Config {
                    stage0: U32::<WDT_STG0_WIDTH>::field::<WDT_STG0_START>(word).get(),
                    stage1: U32::<WDT_STG1_WIDTH>::field::<WDT_STG1_START>(word).get(),
                    enabled: U32::<WDT_EN_WIDTH>::field::<WDT_EN_START>(word).get() != 0,
                    flash_boot: U32::<WDT_FLASHBOOT_MOD_EN_WIDTH>::field::<
                        WDT_FLASHBOOT_MOD_EN_START,
                    >(word)
                    .get()
                        != 0,
                }
            } else if access.offset == FEED {
                Step::Feed
            } else if access.offset == SWD_KEY {
                Step::SuperKey(word)
            } else if access.offset == SWD_CONFIG {
                use oer_portable_values_bounded::bits::U32;
                use swd_config::{SWD_AUTO_FEED_EN_START, SWD_AUTO_FEED_EN_WIDTH};
                Step::AutoFeed(
                    U32::<SWD_AUTO_FEED_EN_WIDTH>::field::<SWD_AUTO_FEED_EN_START>(word).get() != 0,
                )
            } else {
                panic!("a store of no word of the atoms: {:?}", access.offset)
            }
        })
        .collect()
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
    let (log, memory) = journal(0);
    let armed = RtcWatchdog::new(rtc(&log, memory)).arm(ONE, Some(NEXT));
    assert_eq!(
        steps(&log)[1..4],
        [
            Step::Hold(1_365_795 >> 1),
            Step::NextHold(544_001),
            Step::Config {
                stage0: 4,
                stage1: 4,
                enabled: false,
                flash_boot: false
            },
        ]
    );
    let _again = armed.disarm().arm(ONE, None);
    assert_eq!(rtc(&log, memory).read_config0().wdt_stg1().get(), 0);
}

#[test]
fn an_arm_writes_the_hold_and_the_action_before_the_feed_and_the_enable_last() {
    let (log, memory) = journal(0);
    let _armed = RtcWatchdog::new(rtc(&log, memory)).arm(ONE, None);
    assert_eq!(
        steps(&log),
        [
            Step::Key(UNLOCK),
            Step::Hold(1_365_795 >> 1),
            Step::Config {
                stage0: 4,
                stage1: 0,
                enabled: false,
                flash_boot: false
            },
            Step::Feed,
            Step::Config {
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
    let (log, memory) = journal(u32::MAX);
    let armed = RtcWatchdog::new(rtc(&log, memory)).arm(
        Stage0 {
            hold: HOLD,
            action: StageAction::ResetSystem,
        },
        Some(NEXT),
    );
    let _disarmed = armed.disarm();
    let words = rtc(&log, memory);
    let config = words.read_config0();
    assert!(!config.wdt_en());
    assert!(!config.wdt_flashboot_mod_en());
    assert_eq!((config.wdt_stg0().get(), config.wdt_stg1().get()), (3, 4));
    assert_eq!(words.read_config1().wdt_stg0_hold(), 1_365_795 >> 1);
    assert_eq!(steps(&log).last(), Some(&Step::Key(0)));
}

#[test]
fn a_feed_lies_between_the_key_and_the_lock() {
    let (log, memory) = journal(0);
    let mut armed = RtcWatchdog::new(rtc(&log, memory)).arm(ONE, None);
    let armed_steps = steps(&log).len();
    armed.feed();
    assert_eq!(
        steps(&log)[armed_steps..],
        [Step::Key(UNLOCK), Step::Feed, Step::Key(0)]
    );
}

#[test]
fn the_super_watchdog_s_automatic_feed_is_set_inside_its_own_key() {
    let (log, memory) = journal(0);
    SuperWatchdog::new(LpWdtSwd::new(
        Block::hooked(&log, memory).expect("the words"),
    ))
    .feed_automatically();
    assert_eq!(
        steps(&log),
        [
            Step::SuperKey(UNLOCK),
            Step::AutoFeed(true),
            Step::SuperKey(0)
        ]
    );
    let words = LpWdtSwd::new(Block::hooked(&log, memory).expect("the words"));
    assert!(words.read_swd_config().swd_auto_feed_en());
}

#[test]
fn a_store_without_the_key_is_lost() {
    // The model's own check: the RTC watchdog's key does not open the
    // super watchdog's word, and a locked word keeps what it held.
    let (log, memory) = journal(0);
    let mut words = rtc(&log, memory);
    words.modify_wprotect(|w| {
        w.set_wdt_wkey(WdtWkey::Unlock);
    });
    let mut swd = LpWdtSwd::new(Block::hooked(&log, memory).expect("the words"));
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
