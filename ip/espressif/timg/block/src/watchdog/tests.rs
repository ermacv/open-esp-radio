//! The main watchdog's stop over the journal, answered by a model of the
//! write protection: a store to a configuration word lands only while the
//! write-protect word holds the key.

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, Region, Unmarked, Write, compare_runs, offset,
};
use oer_portable_values_address_space::Offset;

use super::MainWatchdog;
use crate::registers::{
    SIZE, Watchdog, wdtconfig0, wdtconfig1, wdtconfig2,
    wdtwprotect::{self, WdtWkey},
};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// Where the test's group lies: a base of no chip.
const GROUP: Region = Region::of::<Unit>();

const KEY: Offset = offset!(wdtwprotect::OFFSET);
const CONFIG0: Offset = offset!(wdtconfig0::OFFSET);
/// The configuration words the protection guards, in their order.
const GUARDED: [Offset; 3] = [
    CONFIG0,
    offset!(wdtconfig1::OFFSET),
    offset!(wdtconfig2::OFFSET),
];
/// A model of one group's write protection.
struct Protection(Region);

impl Answers for Protection {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::TIMG)
    }

    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        let locked = block.word(KEY) != WdtWkey::Unlock.bits().get();
        if write.region == self.0 && GUARDED.contains(&write.offset) && locked {
            // The hardware drops a store to a locked word.
            block.set(write.offset, write.before);
        }
    }
}

type Log = JournalLog<Protection, Unmarked>;

/// The configuration word behind the stop of the watchdog over the group's words filled with `fill`, under the
/// protection's model.
fn stopped(fill: u32) -> wdtconfig0::R {
    let log = JournalLog::new(Protection(GROUP));
    log.fill(fill);
    MainWatchdog::new(Watchdog::new(Block::hooked_at(&log, Unit))).stop();
    Watchdog::new(Block::hooked_at(&log, Unit)).read_wdtconfig0()
}

/// The key, the two fields cleared, the latch, the lock.
#[test]
fn a_stop_is_the_vendor_s_steps() {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || Protection(GROUP),
            |log: &mut Log| {
                log.fill(fill);
                MainWatchdog::new(Watchdog::new(Block::hooked_at(&*log, Unit))).stop();
            },
            |log| {
                log.fill(fill);
                let mut words = Watchdog::new(Block::hooked_at(&*log, Unit));
                words.modify_wdtwprotect(|w| {
                    w.set_wdt_wkey(WdtWkey::Unlock);
                });
                words.modify_wdtconfig0(|w| {
                    w.clear_wdt_en().clear_wdt_flashboot_mod_en();
                });
                words.trigger_wdtconfig0_wdt_conf_update_en();
                words.modify_wdtwprotect(|w| {
                    w.set_wdt_wkey(WdtWkey::Lock);
                });
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

#[test]
fn a_stop_clears_the_enable_and_the_protection() {
    for fill in [0, u32::MAX] {
        let config = stopped(fill);
        assert!(!config.wdt_en());
        assert!(!config.wdt_flashboot_mod_en());
    }
}

#[test]
fn a_store_without_the_key_is_lost() {
    // The model's own check: a locked group keeps its configuration.
    let log = JournalLog::new(Protection(GROUP));
    log.fill(u32::MAX);
    let mut part = Watchdog::new(Block::hooked_at(&log, Unit));
    part.modify_wdtconfig0(|w| {
        w.clear_wdt_en();
    });
    assert!(part.read_wdtconfig0().wdt_en());
}

#[test]
fn a_stop_keeps_the_stage_actions_and_reset_lengths() {
    let config = stopped(u32::MAX);
    assert_eq!(config.wdt_stg0().get(), 3);
    assert_eq!(config.wdt_sys_reset_length().get(), 7);
}
