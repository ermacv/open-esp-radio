use oer_soc_espressif_esp32s31_pac::instances;
use std::{cell::RefCell, vec::Vec};

use oer_portable_machine_mmio::Block;
use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{
    Answers, BlockWords, Direction, JournalLog, Read, Write, host_idle::HostIdle,
};
use oer_soc_espressif_esp32s31_ip_cache_model::{
    self as model, Caches as Model, Core, Fetch, Flag,
};
use oer_soc_espressif_esp32s31_testing_models::regions;

use oer_soc_espressif_esp32s31_knowledge::memory::PSRAM_WINDOW;

use super::*;

struct Stand {
    caches: Model,
    started: RefCell<Vec<model::Started>>,
}

impl Answers for Stand {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.started
            .borrow_mut()
            .extend(self.caches.written(block, write));
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.caches.read(block, read);
    }
}

/// Run `body` over caches whose words read `fill` before any write, then
/// give what the stand saw.
fn on_caches<T>(ends: HostIdle, body: impl FnOnce(&JournalLog<Stand>) -> T) -> T {
    let log = JournalLog::new(Stand {
        caches: Model::new(regions::cache::REGION, ends),
        started: RefCell::new(Vec::new()),
    });
    body(&log)
}

/// The caches' part over the journal.
fn part(log: &JournalLog<Stand>) -> CacheBoot<Hooked<'_, JournalLog<Stand>, instances::Cache>> {
    CacheBoot::new(Block::hooked_at(log, instances::Cache))
}

/// The device over it.
fn device(log: &JournalLog<Stand>) -> L1Cache<Hooked<'_, JournalLog<Stand>, instances::Cache>> {
    L1Cache::new(part(log))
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
    on_caches(HostIdle::NeverAfterCommand, |log| {
        let caches = &log.answers().caches;
        let mut device = device(log);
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
    on_caches(HostIdle::NeverAfterCommand, |log| {
        let mut device = device(log);
        drop(device.instruction_cache::<CORE_0>().shut());
        let accesses = log.accesses();
        let [.., opened, read_back] = accesses.as_slice() else {
            panic!("the guard writes and reads");
        };
        assert_eq!(opened.direction, Direction::Write);
        assert_eq!(read_back.direction, Direction::Read);
        assert!(read_back.has_the_word_of(opened));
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
            on_caches(HostIdle::NeverAfterCommand, |log| {
                let caches = &log.answers().caches;
                caches.silence(flag);
                let mut device = device(log);
                let missed = match of {
                    Core::Zero => suspend(device.instruction_cache::<CORE_0>()).map(drop),
                    Core::One => suspend(device.instruction_cache::<CORE_1>()).map(drop),
                };
                assert_eq!(missed, Err(flag));
                assert_eq!(caches.fetch(of), Fetch::Open, "{flag:?}");
                caches.answer_all();
                let words = part(log);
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
    on_caches(HostIdle::NeverAfterCommand, |log| {
        let mut device = device(log);
        assert_eq!(device.autoload(), Autoload::Off);
        for cache in 0..3 {
            let mut words = part(log);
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

/// `count` lines of memory for good.
fn memory(count: usize) -> &'static mut [Line] {
    std::vec![<Line as bytemuck::Zeroable>::zeroed(); count].leak()
}

/// Do `work` over caches whose command takes a time: what the hardware
/// started, and the work given back at its end.
fn done<W: Work>(work: W) -> (model::Started, W) {
    on_caches(
        HostIdle::AfterEachCommand(model::ONE_LINE_WRITTEN_BACK),
        |log| {
            let mut device = device(log);
            let Ok(idle) = device.sync_engine().idle() else {
                panic!("no command runs");
            };
            let ready = idle.over(work);
            assert_eq!(
                *log.answers().started.borrow(),
                [],
                "nothing before its start"
            );
            let Ok(running) = ready.start() else {
                panic!("an idle engine starts");
            };
            let Err(running) = running.ended() else {
                panic!("the command runs");
            };
            log.time()
                .advance(oer_portable_machine_model::RunDuration::from_micros(
                    model::ONE_LINE_WRITTEN_BACK.as_micros(),
                ));
            let Ok(work) = running.ended() else {
                panic!("the command ended");
            };
            let started = log.answers().started.borrow();
            let [started] = started.as_slice() else {
                panic!("one command");
            };
            (*started, work)
        },
    )
}

#[test]
fn each_work_runs_its_command_alone_over_its_caches_and_its_lines() {
    let lines = Lines::cover(0x4000_0010, 0x100).expect("a range of lines");
    let data = L1CacheMap::EMPTY.with(Cache::Data);
    assert_eq!(
        done(WriteBack(lines)),
        (
            model::Started {
                command: model::Command::Writeback,
                map: data,
                start: 0x4000_0000,
                bytes: 0x140,
            },
            WriteBack(lines)
        )
    );
    assert_eq!(
        done(DropInstructions(lines)),
        (
            model::Started {
                command: model::Command::Invalidate,
                map: L1CacheMap::EMPTY
                    .with(Cache::Instruction0)
                    .with(Cache::Instruction1),
                start: 0x4000_0000,
                bytes: 0x140,
            },
            DropInstructions(lines)
        )
    );
    let page = FLASH_XIP.start + 0x100;
    let flash = FlashLines::cover(page, 0x100).expect("a page of the flash");
    assert_eq!(
        done(flash),
        (
            model::Started {
                command: model::Command::Invalidate,
                map: data,
                start: page,
                bytes: 0x100,
            },
            flash
        )
    );
}

#[test]
fn memory_given_up_is_dropped_whole_and_comes_back_at_the_end() {
    let given = memory(5);
    let place = given.as_ptr();
    let Ok(work) = Discarded::new(given) else {
        panic!("five lines are a command's");
    };
    let (started, work) = done(work);
    assert_eq!(
        started,
        model::Started {
            command: model::Command::Invalidate,
            map: L1CacheMap::EMPTY.with(Cache::Data),
            // The model's word holds the host address's low half.
            start: u32::try_from(place.addr() & 0xffff_ffff).expect("the low half"),
            bytes: 5 * LINE_BYTES,
        }
    );
    let back = work.into_memory();
    assert_eq!((back.as_ptr(), back.len()), (place, 5));
}

#[test]
fn memory_no_command_takes_is_given_back() {
    for (lines, refused) in [
        (0, LinesRefused::Empty),
        ((1 << 28) / LINE_BYTES as usize, LinesRefused::TooLarge),
    ] {
        let given = memory(lines);
        let place = given.as_ptr();
        let Err(back) = Discarded::new(given) else {
            panic!("{lines} lines are no command's");
        };
        assert_eq!(back.refused, refused);
        assert_eq!((back.memory.as_ptr(), back.memory.len()), (place, lines));
    }
}

#[test]
fn lines_of_the_flash_lie_inside_its_window() {
    let (start, end) = (FLASH_XIP.start, FLASH_XIP.end);
    for (from, len, taken) in [
        (start, 1, true),
        (end - 1, 1, true),
        (start, end - start, true),
        (start - 1, 1, false),
        (start - 1, 2, false),
        (end - 1, 2, false),
        (end, 1, false),
        (PSRAM_WINDOW.start, 64, false),
    ] {
        let lines = FlashLines::cover(from, len);
        assert_eq!(
            lines.err(),
            (!taken).then_some(FlashLinesRefused::OutsideFlash),
            "{from:#x} + {len:#x}"
        );
    }
    assert_eq!(
        FlashLines::cover(start, 0),
        Err(FlashLinesRefused::Lines(LinesRefused::Empty))
    );
}

#[test]
fn an_engine_with_a_command_running_is_given_back() {
    on_caches(HostIdle::NeverAfterCommand, |log| {
        let lines = Lines::cover(0, 1).expect("one line");
        let mut device = device(log);
        if let Ok(idle) = device.sync_engine().idle() {
            assert!(idle.over(WriteBack(lines)).start().is_ok());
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

/// What a write-back writes is in memory before its command starts, and what
/// comes after its end is read after it: one fence between the lines' words
/// and the command, one after the read that finds the end.
#[test]
fn a_command_starts_behind_a_fence_and_its_end_has_one() {
    use oer_portable_machine_model::Entry;
    let lines = Lines::cover(0x4000_0010, 0x100).expect("a range of lines");
    on_caches(
        HostIdle::AfterEachCommand(model::ONE_LINE_WRITTEN_BACK),
        |log| {
            let mut device = device(log);
            let Ok(idle) = device.sync_engine().idle() else {
                panic!("no command runs");
            };
            let ready = idle.over(WriteBack(lines));
            let before = log.entries().len();
            let Ok(running) = ready.start() else {
                panic!("an idle engine starts");
            };
            let entries = log.entries();
            let started = entries.get(before..).expect("the start's entries");
            let fences: Vec<usize> = started
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches!(entry, Entry::Fence(_)))
                .map(|(at, _)| at)
                .collect();
            let [fence] = fences.as_slice() else {
                panic!("one fence: {started:?}");
            };
            assert_eq!(
                started.get(*fence),
                Some(&Entry::Fence(Fence::MemoryThenDevice))
            );
            // The command's word alone is written after it.
            let command = |entry: &Entry<_>| match entry {
                Entry::Access(access) if access.direction == Direction::Write => {
                    Some(access.place())
                }
                _ => None,
            };
            let (lines, start) = started.split_at(*fence);
            let written: Vec<_> = start.iter().filter_map(command).collect();
            let [word] = written.as_slice() else {
                panic!("one write starts the command: {start:?}");
            };
            assert!(lines.iter().filter_map(command).all(|line| line != *word));

            let Err(running) = running.ended() else {
                panic!("the command runs");
            };
            log.time()
                .advance(oer_portable_machine_model::RunDuration::from_micros(
                    model::ONE_LINE_WRITTEN_BACK.as_micros(),
                ));
            assert!(matches!(log.entries().last(), Some(Entry::Access(_))));
            assert!(running.ended().is_ok());
            assert_eq!(log.entries().last(), Some(&Entry::Fence(Fence::All)));
        },
    );
}
