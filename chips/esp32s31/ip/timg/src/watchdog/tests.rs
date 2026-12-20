//! The main watchdogs' stop over the journal, answered by a model of the
//! write protection: a store to a configuration word lands only while the
//! write-protect word holds the key.

use core::cell::Cell;
use std::vec::Vec;

use oer_chips_esp32s31_pac::timg::{
    Timg0Wdt, Timg1Wdt, wdtconfig0, wdtconfig1, wdtconfig2, wdtwprotect,
};
use oer_chips_esp32s31_testing_models::regions;
use oer_portable_address_space::Offset;
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::Block;
use oer_tools_test_journal::{
    Answers, Direction, JournalLog, Read, Region, Unmarked, Write, offset,
};

use super::{MainWatchdog0, MainWatchdog1};

const KEY: Offset = offset!(wdtwprotect::OFFSET);
const CONFIG0: Offset = offset!(wdtconfig0::OFFSET);
/// The configuration words the protection guards, in their order.
const GUARDED: [Offset; 3] = [
    CONFIG0,
    offset!(wdtconfig1::OFFSET),
    offset!(wdtconfig2::OFFSET),
];
/// The key, as the vendor names it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `mwdt_ll.h:243`.
const UNLOCK: u32 = 0x50D8_3AA1;

/// A model of one group's write protection: what each guarded word holds,
/// and whether the key is stored.
struct Protection {
    region: Region,
    unlocked: Cell<bool>,
    held: [Cell<u32>; 3],
}

impl Protection {
    fn new(region: Region, fill: u32) -> Self {
        Self {
            region,
            unlocked: Cell::new(fill == UNLOCK),
            held: [Cell::new(fill), Cell::new(fill), Cell::new(fill)],
        }
    }
}

impl Answers for Protection {
    fn kept(&self, write: &Write) -> u32 {
        if write.region != self.region {
            return write.word;
        }
        if write.offset == KEY {
            self.unlocked.set(write.word == UNLOCK);
            return write.word;
        }
        match GUARDED.iter().position(|offset| *offset == write.offset) {
            Some(index) if self.unlocked.get() => {
                self.held[index].set(write.word);
                write.word
            }
            // The hardware drops a store to a locked word.
            Some(index) => self.held[index].get(),
            None => write.word,
        }
    }

    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read) -> u32 {
        read.written()
    }
}

type Log = JournalLog<Protection, Unmarked>;

/// The fields the stop writes in a stored configuration word.
fn running(word: u32) -> (bool, bool) {
    use wdtconfig0::{
        WDT_EN_START, WDT_EN_WIDTH, WDT_FLASHBOOT_MOD_EN_START, WDT_FLASHBOOT_MOD_EN_WIDTH,
    };
    (
        U32::<WDT_EN_WIDTH>::field::<WDT_EN_START>(word).get() != 0,
        U32::<WDT_FLASHBOOT_MOD_EN_WIDTH>::field::<WDT_FLASHBOOT_MOD_EN_START>(word).get() != 0,
    )
}

/// The latch's bit in a store of the configuration word.
fn latches(word: u32) -> bool {
    use wdtconfig0::{WDT_CONF_UPDATE_EN_START, WDT_CONF_UPDATE_EN_WIDTH};
    U32::<WDT_CONF_UPDATE_EN_WIDTH>::field::<WDT_CONF_UPDATE_EN_START>(word).get() != 0
}

/// What a store did, word by word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Key(u32),
    /// A store of the configuration word: its enable and flash boot
    /// protection as stored, and whether it latches.
    Config {
        enabled: bool,
        flash_boot: bool,
        latch: bool,
    },
}

fn steps(log: &Log) -> Vec<Step> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            if access.offset == KEY {
                Step::Key(access.value)
            } else if access.offset == CONFIG0 {
                let (enabled, flash_boot) = running(access.value);
                Step::Config {
                    enabled,
                    flash_boot,
                    latch: latches(access.value),
                }
            } else {
                panic!("a store of no word of the stop: {:?}", access.offset)
            }
        })
        .collect()
}

/// The stop's stores: the key, the two fields cleared, the latch, the
/// lock.
const STOP: [Step; 4] = [
    Step::Key(UNLOCK),
    Step::Config {
        enabled: false,
        flash_boot: false,
        latch: false,
    },
    Step::Config {
        enabled: false,
        flash_boot: false,
        latch: true,
    },
    Step::Key(0),
];

/// Stop `$device` over its group's words filled with `fill` under the
/// protection's model: the journal, and the enable and flash boot
/// protection the configuration word holds after it.
macro_rules! stop {
    ($device:ident, $part:ident, $region:expr, $fill:expr) => {{
        let region = $region;
        let mut log = JournalLog::new(Protection::new(region, $fill));
        let memory = log.block(region, $fill);
        $device::new($part::new(Block::hooked(&log, memory).expect("the words"))).stop();
        let after = steps(&log);
        let part = $part::new(Block::hooked(&log, memory).expect("the words"));
        let config = part.read_wdtconfig0();
        (after, (config.wdt_en(), config.wdt_flashboot_mod_en()))
    }};
}

#[test]
fn a_stop_clears_the_enable_and_the_protection_inside_the_key_in_each_group() {
    for fill in [0, u32::MAX] {
        let (steps, running) = stop!(MainWatchdog0, Timg0Wdt, regions::timg0::REGION, fill);
        assert_eq!(steps, STOP);
        assert_eq!(running, (false, false));
        let (steps, running) = stop!(MainWatchdog1, Timg1Wdt, regions::timg1::REGION, fill);
        assert_eq!(steps, STOP);
        assert_eq!(running, (false, false));
    }
}

#[test]
fn a_store_without_the_key_is_lost() {
    // The model's own check: a locked group keeps its configuration.
    let region = regions::timg0::REGION;
    let mut log = JournalLog::new(Protection::new(region, u32::MAX));
    let memory = log.block(region, u32::MAX);
    let mut part = Timg0Wdt::new(Block::hooked(&log, memory).expect("the words"));
    part.modify_wdtconfig0(|w| {
        w.clear_wdt_en();
    });
    assert!(part.read_wdtconfig0().wdt_en());
}

#[test]
fn a_stop_keeps_the_stage_actions_and_reset_lengths() {
    let region = regions::timg1::REGION;
    let mut log = JournalLog::new(Protection::new(region, u32::MAX));
    let memory = log.block(region, u32::MAX);
    MainWatchdog1::new(Timg1Wdt::new(
        Block::hooked(&log, memory).expect("the words"),
    ))
    .stop();
    let part = Timg1Wdt::new(Block::hooked(&log, memory).expect("the words"));
    let config = part.read_wdtconfig0();
    assert_eq!(config.wdt_stg0().get(), 3);
    assert_eq!(config.wdt_sys_reset_length().get(), 7);
}
