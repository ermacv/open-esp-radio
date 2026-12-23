use std::{
    cell::{Cell, RefCell},
    vec::Vec,
};

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, Direction, JournalBlock, JournalLog, Read, Write};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_model::VirtualCounter;
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_ip_cache_model::{
    self as model, Caches as Model, Completion, Core, Fetch, Flag,
};
use oer_soc_espressif_esp32s31_pac::cache::CacheBoot;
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

/// The boot's clock over the run's time: each reading one microsecond on.
struct Ticking<'t>(&'t VirtualCounter);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.sample()))
    }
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

/// Whatever the loader left, and nothing of the word beside it.
#[test]
fn a_take_writes_the_data_cache_s_arbitration_alone_where_autoload_is_off() {
    for left in [CacheArbitration::Random, CacheArbitration::HoldUntilFetched] {
        let (log, block) = journal(Completion::Never);
        part(&log, block).modify_l1_dcache_ctrl(|w| {
            w.set_l1_dcache_arbitration(left).set_l1_dcache_shut_dbus1();
        });
        let before = log.accesses().len();
        let mut cache = L1Cache::new(part(&log, block));
        assert_eq!(take(&mut cache), CachesStart::Kept);
        let written = log
            .accesses()
            .iter()
            .skip(before)
            .filter(|access| access.direction == Direction::Write)
            .count();
        assert_eq!(written, 1, "{left:?}");
        let word = part(&log, block).read_l1_dcache_ctrl();
        assert_eq!(word.l1_dcache_arbitration(), ARBITRATION);
        assert!(word.l1_dcache_shut_dbus1());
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
    let clock = Ticking(log.time());
    let deadline = BootDeadline::start(&clock, BUDGET);
    assert_eq!(take(&mut cache), CachesStart::AutoloadStopped);
    assert_eq!(take(&mut cache), CachesStart::Kept);
    drop(
        suspend(cache.instruction_cache::<CORE_0>(), &SUSPEND, &deadline)
            .expect("every flag comes"),
    );
    assert_eq!(take(&mut cache), CachesStart::Kept);
}

#[test]
fn a_suspension_lasts_until_its_guard_ends_and_leaves_the_other_core_s_bus() {
    let (log, block) = journal(Completion::Never);
    let caches = &log.answers().caches;
    let mut cache = L1Cache::new(part(&log, block));
    let clock = Ticking(log.time());
    let deadline = BootDeadline::start(&clock, BUDGET);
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
        let clock = Ticking(log.time());
        let deadline = BootDeadline::start(&clock, BUDGET);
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
        let clock = Ticking(log.time());
        let deadline = BootDeadline::start(&clock, BUDGET);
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
        let clock = Ticking(log.time());
        let deadline = BootDeadline::start(&clock, BUDGET);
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
    let clock = Ticking(log.time());
    let deadline = BootDeadline::start(&clock, BUDGET);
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
        let clock = Ticking(log.time());
        let deadline = BootDeadline::start(&clock, BUDGET);
        assert_eq!(
            open_second_core(&mut cache, &SUSPEND, &deadline),
            Err(WaitFailure::TimedOut(wait.name()))
        );
        assert_eq!(caches.fetch(Core::One), Fetch::Open, "{flag:?}");
    }
}
