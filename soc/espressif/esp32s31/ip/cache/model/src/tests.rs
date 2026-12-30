use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, Region, RunDuration, Write, host_idle::HostIdle,
};

use super::*;

const REGION: Region =
    match oer_portable_values_address_space::Address::of_usize(instances::cache::BASE) {
        Some(base) => match Region::new("cache", base, offset!(instances::cache::SIZE)) {
            Some(region) => region,
            None => panic!("the block ends inside the 32-bit space"),
        },
        None => panic!("the block's base fits 32 bits"),
    };

struct Alone {
    caches: Caches,
    started: Cell<Option<Started>>,
}

impl Answers for Alone {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if let Some(started) = self.caches.written(block, write) {
            self.started.set(Some(started));
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.caches.read(block, read);
    }
}

fn journal(ends: HostIdle) -> JournalLog<Alone> {
    JournalLog::new(Alone {
        caches: Caches::new(REGION, ends),
        started: Cell::new(None),
    })
}

#[test]
fn a_command_clears_itself_and_reports_its_end_after_its_time() {
    let log = journal(HostIdle::AfterEachCommand(ONE_LINE_WRITTEN_BACK));
    let mut words = CacheBoot::new(Block::hooked_at(&log, instances::Cache));
    words.modify_sync_addr(|w| {
        w.set_sync_addr(0x4000_0040);
    });
    words
        .start_sync_ctrl_writeback_ena()
        .expect("no command runs");
    let reads: Vec<(bool, bool)> = (0..4)
        .map(|_| {
            let word = words.read_sync_ctrl();
            log.time().advance(RunDuration::from_micros(1));
            (word.writeback_ena(), word.sync_done())
        })
        .collect();
    assert_eq!(
        reads,
        [(true, false), (true, false), (false, true), (false, true)]
    );
    let started = log.answers().started.get().expect("a command started");
    assert_eq!(
        (started.command, started.start, started.bytes),
        (Command::Writeback, 0x4000_0040, 0)
    );
}

#[test]
fn a_command_that_never_ends_refuses_the_next() {
    let log = journal(HostIdle::NeverAfterCommand);
    let mut words = CacheBoot::new(Block::hooked_at(&log, instances::Cache));
    words
        .start_sync_ctrl_invalidate_ena()
        .expect("no command runs");
    assert!(!words.read_sync_ctrl().sync_done());
    assert!(words.start_sync_ctrl_writeback_ena().is_err());
}

#[test]
fn fetch_is_suspended_once_a_freeze_came_and_went_with_the_bus_shut() {
    let log = journal(HostIdle::NeverAfterCommand);
    let mut words = CacheBoot::new(Block::hooked_at(&log, instances::Cache));
    let fetch = || log.answers().caches.fetch(Core::Zero);
    // A freeze with the bus open suspends nothing.
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.set_l1_icache0_freeze_en();
    });
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.clear_l1_icache0_freeze_en();
    });
    assert_eq!(fetch(), Fetch::Open);
    words.modify_l1_icache_ctrl(|w| {
        w.set_l1_icache_shut_ibus0(IbusAccess::Disabled);
    });
    assert_eq!(fetch(), Fetch::Shut);
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.set_l1_icache0_freeze_en();
    });
    assert_eq!(fetch(), Fetch::Freezing);
    assert!(words.read_l1_cache_freeze_ctrl().l1_icache0_freeze_done());
    assert!(!words.read_l1_cache_freeze_ctrl().l1_icache1_freeze_done());
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.clear_l1_icache0_freeze_en();
    });
    assert_eq!(fetch(), Fetch::Suspended);
    assert_eq!(log.answers().caches.fetch(Core::One), Fetch::Open);
    words.modify_l1_icache_ctrl(|w| {
        w.set_l1_icache_shut_ibus0(IbusAccess::Enabled);
    });
    assert_eq!(fetch(), Fetch::Open);
}

#[test]
fn a_silenced_flag_alone_does_not_come() {
    let log = journal(HostIdle::NeverAfterCommand);
    let mut words = CacheBoot::new(Block::hooked_at(&log, instances::Cache));
    let caches = &log.answers().caches;
    assert!(words.read_lock_ctrl().lock_done());
    caches.silence(Flag::LockIdle);
    assert!(!words.read_lock_ctrl().lock_done());
    assert!(
        words
            .read_l1_icache1_preload_ctrl()
            .l1_icache1_preload_done()
    );
    // A thaw that never comes: the flag stays once the freeze took effect.
    caches.silence(Flag::Thawed(Core::One));
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.set_l1_icache1_freeze_en();
    });
    words.modify_l1_cache_freeze_ctrl(|w| {
        w.clear_l1_icache1_freeze_en();
    });
    assert!(words.read_l1_cache_freeze_ctrl().l1_icache1_freeze_done());
    caches.answer_all();
    assert!(!words.read_l1_cache_freeze_ctrl().l1_icache1_freeze_done());
}
