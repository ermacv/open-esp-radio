use std::{cell::RefCell, vec::Vec};

use oer_portable_machine_mmio::Block;
use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{Answers, Direction, JournalBlock, JournalLog, Read, Write};
use oer_soc_espressif_esp32s31_ip_cache_model::{
    self as model, Caches as Model, Core, Fetch, Flag,
};
use oer_soc_espressif_esp32s31_pac::cache::cache_divide;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

struct Stand {
    caches: Model,
    started: RefCell<Vec<model::Started>>,
}

impl Answers for Stand {
    fn written(&self, write: &Write) {
        self.started.borrow_mut().extend(self.caches.written(write));
    }

    fn answer(&self, read: &Read) -> u32 {
        self.caches.answer(read).unwrap_or_else(|| read.written())
    }
}

/// Run `body` over caches whose words read `fill` before any write, then
/// give what the stand saw.
fn on_caches<T>(
    completion: model::Completion,
    body: impl FnOnce(&JournalLog<Stand>, JournalBlock) -> T,
) -> T {
    let mut log = JournalLog::new(Stand {
        caches: Model::new(regions::cache::REGION, completion),
        started: RefCell::new(Vec::new()),
    });
    let block = log.block(regions::cache::REGION, 0);
    body(&log, block)
}

/// The caches' part over the journal.
fn part(log: &JournalLog<Stand>, block: JournalBlock) -> CacheBoot<Hooked<'_, JournalLog<Stand>>> {
    cache_divide(Block::hooked(log, block).expect("the journal holds the block")).1
}

/// The device over it.
fn device(log: &JournalLog<Stand>, block: JournalBlock) -> L1Cache<Hooked<'_, JournalLog<Stand>>> {
    L1Cache::new(part(log, block))
}

/// Every step of the suspension of `CORE`, each flag asked for once.
fn suspend<const CORE: usize, P: Placement>(
    cache: InstructionCache<'_, CORE, P>,
) -> Result<Suspended<'_, CORE, P>, Flag> {
    let of = if CORE == CORE_0 {
        Core::Zero
    } else {
        Core::One
    };
    cache
        .shut()
        .autoload_ended()
        .map_err(|_| Flag::AutoloadEnded(of))?
        .preload_ended()
        .map_err(|_| Flag::PreloadEnded(of))?
        .sync_idle()
        .map_err(|_| Flag::SyncIdle)?
        .lock_idle()
        .map_err(|_| Flag::LockIdle)?
        .freeze(|freezing| freezing.frozen().map_err(|_| Flag::Frozen(of)))?
        .thawed()
        .map_err(|_| Flag::Thawed(of))
}

#[test]
fn the_suspension_of_one_core_lasts_as_long_as_its_guard() {
    on_caches(model::Completion::Never, |log, block| {
        let caches = &log.answers().caches;
        let mut device = device(log, block);
        let suspended = suspend(device.instruction_cache::<CORE_0>()).expect("every flag comes");
        assert_eq!(caches.fetch(Core::Zero), Fetch::Suspended);
        assert_eq!(caches.fetch(Core::One), Fetch::Open);
        assert_eq!(suspended.instruction_bus(), IbusAccess::Disabled);
        drop(suspended);
        assert_eq!(caches.fetch(Core::Zero), Fetch::Open);

        let second = suspend(device.instruction_cache::<CORE_1>()).expect("every flag comes");
        assert_eq!(caches.fetch(Core::One), Fetch::Suspended);
        assert_eq!(caches.fetch(Core::Zero), Fetch::Open);
        drop(second);
        assert_eq!(caches.fetch(Core::One), Fetch::Open);
        assert_eq!(
            device.instruction_cache::<CORE_1>().bus(),
            IbusAccess::Enabled
        );
    });
}

#[test]
fn the_bus_s_opening_is_read_back_before_the_guard_is_gone() {
    on_caches(model::Completion::Never, |log, block| {
        let mut device = device(log, block);
        drop(device.instruction_cache::<CORE_0>().shut());
        let accesses = log.accesses();
        let [.., opened, read_back] = accesses.as_slice() else {
            panic!("the guard writes and reads");
        };
        assert_eq!(opened.direction, Direction::Write);
        assert_eq!(read_back.direction, Direction::Read);
        assert_eq!(
            (read_back.region, read_back.offset, read_back.value),
            (opened.region, opened.offset, opened.value)
        );
    });
}

#[test]
fn a_flag_that_does_not_come_opens_the_bus_and_lifts_the_freeze() {
    for of in [Core::Zero, Core::One] {
        for flag in [
            Flag::AutoloadEnded(of),
            Flag::PreloadEnded(of),
            Flag::SyncIdle,
            Flag::LockIdle,
            Flag::Frozen(of),
            Flag::Thawed(of),
        ] {
            on_caches(model::Completion::Never, |log, block| {
                let caches = &log.answers().caches;
                caches.silence(flag);
                let mut device = device(log, block);
                let missed = match of {
                    Core::Zero => suspend(device.instruction_cache::<CORE_0>()).map(drop),
                    Core::One => suspend(device.instruction_cache::<CORE_1>()).map(drop),
                };
                assert_eq!(missed, Err(flag));
                assert_eq!(caches.fetch(of), Fetch::Open, "{flag:?}");
                caches.answer_all();
                let words = part(log, block);
                let freeze = words.read_l1_cache_freeze_ctrl();
                assert!(
                    !freeze.l1_icache0_freeze_en() && !freeze.l1_icache1_freeze_en(),
                    "{flag:?}"
                );
            });
        }
    }
}

#[test]
fn autoload_on_in_any_cache_is_seen_and_turned_off_in_all() {
    on_caches(model::Completion::Never, |log, block| {
        let mut device = device(log, block);
        assert_eq!(device.autoload(), Autoload::Off);
        for cache in 0..3 {
            let mut words = part(log, block);
            match cache {
                0 => words.modify_l1_icache0_autoload_ctrl(|w| {
                    w.set_l1_icache0_autoload_ena();
                }),
                1 => words.modify_l1_icache1_autoload_ctrl(|w| {
                    w.set_l1_icache1_autoload_ena();
                }),
                _ => words.modify_l1_dcache_autoload_ctrl(|w| {
                    w.set_l1_dcache_autoload_ena();
                }),
            }
            assert_eq!(device.autoload(), Autoload::On, "cache {cache}");
            device.stop_autoload();
            assert_eq!(device.autoload(), Autoload::Off, "cache {cache}");
        }
    });
}

#[test]
fn a_command_runs_alone_over_its_caches_and_its_lines() {
    let lines = Lines::cover(0x4000_0010, 0x100).expect("a range of lines");
    for (command, caches, started, map) in [
        (
            Command::Writeback,
            Caches::Data,
            model::Command::Writeback,
            L1CacheMap::EMPTY.with(Cache::Data),
        ),
        (
            Command::Invalidate,
            Caches::Instruction,
            model::Command::Invalidate,
            L1CacheMap::EMPTY
                .with(Cache::Instruction0)
                .with(Cache::Instruction1),
        ),
    ] {
        on_caches(model::Completion::AfterBusyReads(1), |log, block| {
            let mut device = device(log, block);
            let running = match device.sync_engine().idle() {
                Ok(idle) => idle.start(command, caches, lines),
                Err(_) => panic!("no command runs"),
            };
            let Ok(running) = running else {
                panic!("an idle engine starts");
            };
            let Err(running) = running.ended() else {
                panic!("the command runs for one read");
            };
            let Ok(synced) = running.ended() else {
                panic!("the command ended");
            };
            assert_eq!(
                (synced.command(), synced.caches(), synced.lines()),
                (command, caches, lines)
            );
            assert_eq!(
                *log.answers().started.borrow(),
                [model::Started {
                    command: started,
                    map,
                    start: 0x4000_0000,
                    bytes: 0x140,
                }]
            );
        });
    }
}

#[test]
fn an_engine_with_a_command_running_is_given_back() {
    on_caches(model::Completion::Never, |log, block| {
        let lines = Lines::cover(0, 1).expect("one line");
        let mut device = device(log, block);
        if let Ok(idle) = device.sync_engine().idle() {
            assert!(idle.start(Command::Writeback, Caches::Data, lines).is_ok());
        }
        let writes = log.accesses().len();
        assert!(device.sync_engine().idle().is_err());
        assert!(
            log.accesses()
                .iter()
                .skip(writes)
                .all(|access| access.direction == Direction::Read)
        );
    });
}

#[test]
fn a_range_widens_outward_to_whole_lines() {
    for (start, len, first, bytes) in [
        (0x4000_0000, 64, 0x4000_0000, 64),
        (0x4000_0001, 64, 0x4000_0000, 128),
        (0x4000_003f, 1, 0x4000_0000, 64),
        (0x4000_0040, 65, 0x4000_0040, 128),
    ] {
        let lines = Lines::cover(start, len).expect("a range of lines");
        assert_eq!((lines.start(), lines.bytes()), (first, bytes));
    }
}

#[test]
fn a_range_no_command_takes_is_refused() {
    for (start, len, refused) in [
        (0x4000_0000, 0, LinesRefused::Empty),
        (u32::MAX, 2, LinesRefused::Overflow),
        (u32::MAX - 32, 16, LinesRefused::Overflow),
        (0, 1 << 28, LinesRefused::TooLarge),
    ] {
        assert_eq!(Lines::cover(start, len), Err(refused));
    }
    assert!(Lines::cover(0, (1 << 28) - 64).is_ok());
}
