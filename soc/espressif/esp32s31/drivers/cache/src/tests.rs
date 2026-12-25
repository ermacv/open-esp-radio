use std::{
    cell::{Cell, RefCell},
    vec::Vec,
};

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalBlock, JournalLog, Read, Write};
use oer_soc_espressif_esp32s31_ip_cache_model::{
    self as model, Caches as Model, Completion, Core, Fetch, Flag,
};
use oer_soc_espressif_esp32s31_pac::{
    cache::CacheBoot, hp_sys_clkrst::HpSysClkrstCacheClock, instances,
};
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::wait::BootBudget;

use super::*;

struct Stand {
    caches: Model,
    started: RefCell<Vec<model::Started>>,
    /// The command, by its count from one, that does not end; none if zero.
    endless: Cell<usize>,
}

impl Answers for Stand {
    fn written(&self, write: &Write) {
        if let Some(started) = self.caches.written(write) {
            let mut all = self.started.borrow_mut();
            all.push(started);
            if all.len() == self.endless.get() {
                self.caches.silence(Flag::SyncIdle);
            }
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        self.caches.answer(read).unwrap_or_else(|| read.written())
    }
}

/// The caches over a journal, their commands ending as `completion` says.
fn journal(completion: Completion) -> (JournalLog<Stand>, JournalBlock) {
    let mut log = JournalLog::new(Stand {
        caches: Model::new(regions::cache::REGION, completion),
        started: RefCell::new(Vec::new()),
        endless: Cell::new(0),
    });
    let block = log.block(regions::cache::REGION, 0);
    (log, block)
}

/// The part of the caches the bootstrap owns.
fn part(log: &JournalLog<Stand>, block: JournalBlock) -> CacheBoot<Hooked<'_, JournalLog<Stand>>> {
    CacheBoot::new(Block::hooked(log, block).expect("the journal holds the block"))
}

const BUDGET: BootBudget = match BootBudget::below(Duration::from_secs(1), Duration::from_secs(9)) {
    Some(budget) => budget,
    None => panic!("the budget lies below the watchdog"),
};

/// The flags a suspension of `core` awaits, in the ROM's order, each with
/// its wait.
const fn flags(core: Core) -> [(Flag, BootWait); 6] {
    [
        (Flag::AutoloadEnded(core), SUSPEND.autoload),
        (Flag::PreloadEnded(core), SUSPEND.preload),
        (Flag::SyncIdle, SUSPEND.sync),
        (Flag::LockIdle, SUSPEND.lock),
        (Flag::Frozen(core), SUSPEND.freeze),
        (Flag::Thawed(core), SUSPEND.thaw),
    ]
}

/// The keeper of the caches' clocks over `block`.
fn clocks_of<A: Answers>(
    log: &JournalLog<A>,
    block: JournalBlock,
) -> HpSysClkrstCacheClock<Hooked<'_, JournalLog<A>>> {
    HpSysClkrstCacheClock::new(Block::hooked(log, block).expect("the journal holds the block"))
}

/// The clocks held open first, then each arbitration in its own field alone,
/// then the three questions of autoload: whatever a loader left, and with none
/// before us.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_CACHE_CLK_INIT (the clocks, before all else);
/// ESP_IDF_4D80C1B2_S31_CACHE_ARBITRATION (2 for the instruction caches and for the
/// data cache).
#[test]
fn a_take_opens_the_clocks_then_writes_the_two_arbitrations() {
    use oer_portable_machine_model::{AsWritten, compare_runs};
    type Log = JournalLog<AsWritten>;
    /// What stood in the words before the take.
    #[derive(Clone, Copy, Debug)]
    enum Left {
        ByTheRom,
        ByTheLoader,
    }
    let over = |log: &mut Log, left: Left, run: &dyn Fn(&Log, JournalBlock, JournalBlock)| {
        let caches = log.block(regions::cache::REGION, 0);
        let clocks = log.block(regions::hp_sys_clkrst::REGION, 0);
        let log = &*log;
        let mut words = CacheBoot::new(Block::hooked(log, caches).expect("held"));
        words.modify_l1_dcache_ctrl(|w| {
            w.set_l1_dcache_shut_dbus1();
        });
        if let Left::ByTheLoader = left {
            words.modify_l1_icache_ctrl(|w| {
                w.set_l1_icache_arbitration(CacheArbitration::Random);
            });
            words.modify_l1_dcache_ctrl(|w| {
                w.set_l1_dcache_arbitration(CacheArbitration::Random);
            });
        }
        run(log, caches, clocks);
    };
    for left in [Left::ByTheRom, Left::ByTheLoader] {
        let parted = compare_runs(
            || AsWritten,
            |log| {
                over(log, left, &|log, caches, clocks| {
                    let words = CacheBoot::new(Block::hooked(log, caches).expect("held"));
                    let mut clock_word = CacheClock::new(clocks_of(log, clocks));
                    let start = take(&mut L1Cache::new(words), &mut clock_word);
                    assert_eq!(start, CachesStart::Kept);
                });
            },
            |log| {
                over(log, left, &|log, caches, clocks| {
                    clocks_of(log, clocks).modify_cache_ctrl0(|w| {
                        w.set_reg_cpu_acache_cpu_clk_force_on()
                            .set_reg_rom_acache_mem_clk_force_on()
                            .set_reg_cpu_cache_cpu_clk_force_on()
                            .set_reg_mspi_cache_sys_clk_force_on();
                    });
                    let mut words = CacheBoot::new(Block::hooked(log, caches).expect("held"));
                    words.modify_l1_icache_ctrl(|w| {
                        w.set_l1_icache_arbitration(CacheArbitration::Random);
                    });
                    words.modify_l1_dcache_ctrl(|w| {
                        w.set_l1_dcache_arbitration(CacheArbitration::Random);
                    });
                    let _ = words.read_l1_icache0_autoload_ctrl();
                    let _ = words.read_l1_icache1_autoload_ctrl();
                    let _ = words.read_l1_dcache_autoload_ctrl();
                });
            },
        );
        assert_eq!(parted, None, "{left:?}");
    }
}

#[test]
fn an_autoload_found_on_is_turned_off_and_stays_off_through_a_suspension() {
    let (log, block) = journal(Completion::Never);
    let mut found = part(&log, block);
    found.modify_l1_dcache_autoload_ctrl(|w| {
        w.set_l1_dcache_autoload_ena();
    });
    found.modify_l1_icache0_autoload_ctrl(|w| {
        w.set_l1_icache0_autoload_ena();
    });
    let mut cache = L1Cache::new(part(&log, block));
    let mut memory = std::vec![0; instances::hp_sys_clkrst::SIZE / 4];
    let mut clock_word = CacheClock::new(HpSysClkrstCacheClock::host(&mut memory).expect("held"));
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
    assert_eq!(
        take(&mut cache, &mut clock_word),
        CachesStart::AutoloadStopped
    );
    assert_eq!(take(&mut cache, &mut clock_word), CachesStart::Kept);
    drop(
        suspend(cache.instruction_cache::<CORE_0>(), &SUSPEND, &deadline)
            .expect("every flag comes"),
    );
    assert_eq!(take(&mut cache, &mut clock_word), CachesStart::Kept);
}

#[test]
fn a_suspension_lasts_until_its_guard_ends_and_leaves_the_other_core_s_bus() {
    let (log, block) = journal(Completion::Never);
    let caches = &log.answers().caches;
    let mut cache = L1Cache::new(part(&log, block));
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
    let suspended = suspend(cache.instruction_cache::<CORE_0>(), &SUSPEND, &deadline)
        .expect("every flag comes");
    assert_eq!(caches.fetch(Core::Zero), Fetch::Suspended);
    assert_eq!(caches.fetch(Core::One), Fetch::Open);
    drop(suspended);
    assert_eq!(caches.fetch(Core::Zero), Fetch::Open);
    assert_eq!(*log.answers().started.borrow(), []);
}

/// Each wait of the ROM's order ends by its own name and its own bound,
/// whatever came before it answered, and leaves the bus open.
#[test]
fn a_flag_that_never_comes_ends_its_own_wait_and_opens_the_bus() {
    for (flag, wait) in flags(Core::Zero) {
        let (log, block) = journal(Completion::Never);
        let caches = &log.answers().caches;
        caches.silence(flag);
        let mut cache = L1Cache::new(part(&log, block));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        let before = deadline.remaining();
        let failure = suspend(cache.instruction_cache::<CORE_0>(), &SUSPEND, &deadline)
            .err()
            .unwrap_or_else(|| panic!("{flag:?} never comes"));
        assert_eq!(failure, WaitFailure::TimedOut(wait.name()));
        let waited = before
            .checked_sub(deadline.remaining())
            .expect("time moves on");
        assert!(waited >= wait.bound(), "{flag:?}: {waited:?}");
        assert!(
            waited.as_micros() < wait.bound().as_micros() + 100,
            "{flag:?}: {waited:?}"
        );
        assert_eq!(caches.fetch(Core::Zero), Fetch::Open, "{flag:?}");
    }
}

#[test]
fn code_is_written_back_twice_then_dropped_from_the_instruction_caches() {
    for completion in [Completion::AfterBusyReads(0), Completion::AfterBusyReads(3)] {
        let (log, block) = journal(completion);
        let mut cache = L1Cache::new(part(&log, block));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        let lines = Lines::cover(0x4000_0010, 0x100).expect("a range of lines");
        publish(&mut cache, lines, SYNC, &deadline).expect("each command ends");
        let started = log.answers().started.borrow();
        assert_eq!(
            started
                .iter()
                .map(|one| (one.command, one.start, one.bytes))
                .collect::<Vec<_>>(),
            [
                (model::Command::Writeback, 0x4000_0000, 0x140),
                (model::Command::Writeback, 0x4000_0000, 0x140),
                (model::Command::Invalidate, 0x4000_0000, 0x140),
            ]
        );
        let [data, again, instruction] = started.as_slice() else {
            panic!("three commands");
        };
        assert_eq!(data.map, again.map);
        assert_ne!(data.map, instruction.map);
    }
}

#[test]
fn a_command_that_never_ends_is_a_named_timeout_and_nothing_follows() {
    for endless in 1..=3 {
        let (log, block) = journal(Completion::AfterBusyReads(0));
        log.answers().endless.set(endless);
        let mut cache = L1Cache::new(part(&log, block));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        let lines = Lines::cover(0x4000_0000, 64).expect("one line");
        assert_eq!(
            publish(&mut cache, lines, SYNC, &deadline),
            Err(WaitFailure::TimedOut("cache-sync"))
        );
        assert_eq!(log.answers().started.borrow().len(), endless);
    }
}

#[test]
fn the_second_core_s_bus_is_opened_over_a_cache_at_rest() {
    let (log, block) = journal(Completion::Never);
    // Shut, as the chip's start leaves it.
    part(&log, block).modify_l1_icache_ctrl(|w| {
        w.set_l1_icache_shut_ibus1(oer_soc_espressif_esp32s31_ip_cache_block::IbusAccess::Disabled);
    });
    let caches = &log.answers().caches;
    assert_eq!(caches.fetch(Core::One), Fetch::Shut);
    let mut cache = L1Cache::new(part(&log, block));
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
    open_second_core(&mut cache, &SUSPEND, &deadline).expect("every flag comes");
    assert_eq!(caches.fetch(Core::One), Fetch::Open);
    assert_eq!(caches.fetch(Core::Zero), Fetch::Open);
    assert_eq!(*log.answers().started.borrow(), []);
}

#[test]
fn the_second_core_s_failed_wait_is_named_and_leaves_its_bus_open() {
    for (flag, wait) in flags(Core::One) {
        let (log, block) = journal(Completion::Never);
        let caches = &log.answers().caches;
        caches.silence(flag);
        let mut cache = L1Cache::new(part(&log, block));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        assert_eq!(
            open_second_core(&mut cache, &SUSPEND, &deadline),
            Err(WaitFailure::TimedOut(wait.name()))
        );
        assert_eq!(caches.fetch(Core::One), Fetch::Open, "{flag:?}");
    }
}
