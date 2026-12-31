use std::{
    cell::{Cell, RefCell},
    vec::Vec,
};

use bytemuck::Zeroable as _;
use oer_ip_espressif_cache_block::{Discarded, LINE_BYTES, Line, registers::Control};
use oer_ip_espressif_cache_model::{self as model, Caches as Model, Core, Fetch, Flag};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, Write, host_idle::HostIdle,
};
use oer_portable_values_address_space::{Address, Offset};
use oer_soc_espressif_esp32s31_pac::{hp_sys_clkrst::HpSysClkrstCacheClock, instances};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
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
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if let Some(started) = self.caches.written(block, write) {
            let mut all = self.started.borrow_mut();
            all.push(started);
            if all.len() == self.endless.get() {
                self.caches.silence(Flag::SyncIdle);
            }
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.caches.read(block, read);
    }
}

/// The caches over a journal, their commands ending as `ends` says.
fn journal(ends: HostIdle) -> JournalLog<Stand> {
    JournalLog::new(Stand {
        caches: Model::new(regions::cache::REGION, ends),
        started: RefCell::new(Vec::new()),
        endless: Cell::new(0),
    })
}

/// The part of the caches the bootstrap owns.
fn part(log: &JournalLog<Stand>) -> Control<Hooked<'_, JournalLog<Stand>, instances::Cache>> {
    Control::new(Block::hooked_at(log, instances::Cache))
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

/// The keeper of the caches' clocks over `log`.
fn clocks_of<A: Answers>(
    log: &JournalLog<A>,
) -> HpSysClkrstCacheClock<Hooked<'_, JournalLog<A>, instances::HpSysClkrst>> {
    HpSysClkrstCacheClock::new(Block::hooked_at(log, instances::HpSysClkrst))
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
    use oer_portable_machine_model::compare_runs;
    type Log = JournalLog<FromFacts>;
    /// What stood in the words before the take.
    #[derive(Clone, Copy, Debug)]
    enum Left {
        ByTheRom,
        ByTheLoader,
    }
    let over = |log: &mut Log, left: Left, run: &dyn Fn(&Log)| {
        log.lend(instances::Cache, |block| {
            let mut image = block.image();
            let mut words = Control::host(&mut image).expect("host memory holds it");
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
            drop(words);
            block.replace(&image);
        });
        run(log);
    };
    for left in [Left::ByTheRom, Left::ByTheLoader] {
        let parted = compare_runs(
            || FromFacts,
            |log| {
                over(log, left, &|log| {
                    let words = Control::new(Block::hooked_at(log, instances::Cache));
                    let mut clock_word = CacheClock::new(clocks_of(log));
                    let start = take(&mut L1Cache::new(words), &mut clock_word);
                    assert_eq!(start, CachesStart::Kept);
                });
            },
            |log| {
                over(log, left, &|log| {
                    clocks_of(log).modify_cache_ctrl0(|w| {
                        w.set_reg_cpu_acache_cpu_clk_force_on()
                            .set_reg_rom_acache_mem_clk_force_on()
                            .set_reg_cpu_cache_cpu_clk_force_on()
                            .set_reg_mspi_cache_sys_clk_force_on();
                    });
                    let mut words = Control::new(Block::hooked_at(log, instances::Cache));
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
    let log = journal(HostIdle::NeverAfterCommand);
    let mut found = part(&log);
    found.modify_l1_dcache_autoload_ctrl(|w| {
        w.set_l1_dcache_autoload_ena();
    });
    found.modify_l1_icache0_autoload_ctrl(|w| {
        w.set_l1_icache0_autoload_ena();
    });
    let mut cache = L1Cache::new(part(&log));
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
    let log = journal(HostIdle::NeverAfterCommand);
    let caches = &log.answers().caches;
    let mut cache = L1Cache::new(part(&log));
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
        let log = journal(HostIdle::NeverAfterCommand);
        let caches = &log.answers().caches;
        caches.silence(flag);
        let mut cache = L1Cache::new(part(&log));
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
    for ends in [
        HostIdle::AtFirstRead,
        HostIdle::AfterEachCommand(model::SIXTEEN_KIB_WRITTEN_BACK),
    ] {
        let log = journal(ends);
        let mut cache = L1Cache::new(part(&log));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        let lines = Lines::cover(Address::new(0x4000_0010), Offset::new(LINE_BYTES))
            .expect("a range of lines");
        publish(&mut cache, lines, SYNC, &deadline).expect("each command ends");
        let started = log.answers().started.borrow();
        assert_eq!(
            started
                .iter()
                .map(|one| (one.command, one.start, one.bytes))
                .collect::<Vec<_>>(),
            [
                (model::Command::Writeback, 0x4000_0000, 0x80),
                (model::Command::Writeback, 0x4000_0000, 0x80),
                (model::Command::Invalidate, 0x4000_0000, 0x80),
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
        let log = journal(HostIdle::AtFirstRead);
        log.answers().endless.set(endless);
        let mut cache = L1Cache::new(part(&log));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
        let lines =
            Lines::cover(Address::new(0x4000_0000), Offset::new(LINE_BYTES)).expect("one line");
        assert_eq!(
            publish(&mut cache, lines, SYNC, &deadline),
            Err(WaitFailure::TimedOut("cache-sync"))
        );
        assert_eq!(log.answers().started.borrow().len(), endless);
    }
}

/// Memory for a work to give up, and where it lies.
fn memory() -> (&'static mut [Line], *const Line) {
    let memory = std::vec![Line::zeroed(); 4].leak();
    let start = memory.as_ptr();
    (memory, start)
}

/// The engine has the memory when the wait runs out: it comes back once the command has ended,
/// by the engine that was given back, however many waits ran out before.
#[test]
fn a_memory_comes_back_from_an_engine_that_ends_behind_its_wait() {
    let log = journal(HostIdle::AtFirstRead);
    log.answers().endless.set(1);
    let mut cache = L1Cache::new(part(&log));
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
    let (memory, start) = memory();
    let given = Discarded::new(memory).ok().expect("whole lines");
    let mut left = sync(cache.sync_engine(), given, SYNC, &deadline);
    for _ in 0..2 {
        let not_done = left.err().expect("the command does not end");
        assert_eq!(not_done.failure, WaitFailure::TimedOut("cache-sync"));
        let Left::Running(running) = not_done.work else {
            panic!("the engine took the work");
        };
        left = finish(running, SYNC, &deadline);
    }
    let not_done = left.err().expect("the command does not end");
    let Left::Running(running) = not_done.work else {
        panic!("the engine has the work still");
    };
    log.answers().caches.answer_all();
    let back = finish(running, SYNC, &deadline).expect("it ended");
    assert_eq!(back.into_memory().as_ptr(), start);
    assert_eq!(log.answers().started.borrow().len(), 1);
}

/// An engine at work for another takes nothing: the memory is its asker's again at once.
#[test]
fn a_busy_engine_gives_the_memory_back_unstarted() {
    let log = journal(HostIdle::NeverAfterCommand);
    let mut cache = L1Cache::new(part(&log));
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, BUDGET);
    let lines = Lines::cover(Address::new(0x4000_0000), Offset::new(LINE_BYTES)).expect("one line");
    drop(sync(cache.sync_engine(), WriteBack(lines), SYNC, &deadline));
    let (memory, start) = memory();
    let given = Discarded::new(memory).ok().expect("whole lines");
    let not_done = sync(cache.sync_engine(), given, SYNC, &deadline)
        .err()
        .expect("the engine is busy");
    assert_eq!(not_done.failure, WaitFailure::TimedOut("cache-sync"));
    let Left::NotStarted(given) = not_done.work else {
        panic!("the engine is at another work");
    };
    assert_eq!(given.into_memory().as_ptr(), start);
    assert_eq!(log.answers().started.borrow().len(), 1);
}

#[test]
fn the_second_core_s_bus_is_opened_over_a_cache_at_rest() {
    let log = journal(HostIdle::NeverAfterCommand);
    // Shut, as the chip's start leaves it.
    part(&log).modify_l1_icache_ctrl(|w| {
        w.set_l1_icache_shut_ibus1(oer_ip_espressif_cache_block::IbusAccess::Disabled);
    });
    let caches = &log.answers().caches;
    assert_eq!(caches.fetch(Core::One), Fetch::Shut);
    let mut cache = L1Cache::new(part(&log));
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
        let log = journal(HostIdle::NeverAfterCommand);
        let caches = &log.answers().caches;
        caches.silence(flag);
        let mut cache = L1Cache::new(part(&log));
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
