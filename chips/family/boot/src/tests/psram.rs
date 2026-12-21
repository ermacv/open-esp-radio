//! The PSRAM's mapping over a fake MMU owner and cache: success makes the
//! witness of the exact owner; every failure keeps the owner and grants
//! no witness.

use core::cell::RefCell;
use std::{rc::Rc, vec, vec::Vec};

use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::Ticking;
use crate::{
    Access, BootFailure, Busy, MmuFailure, WaitFailure,
    cache::{CacheGeometry, CacheSyncRegisters, LineRange, SyncCommand},
    mmu::{MappedRange, MmuEntry, MmuRegisters, MmuTarget, MmuWindow},
    psram::{MappedPsram, PsramError, PsramMemory, map},
    wait::{BootBudget, BootDeadline, BootWait},
};

const MIB: u32 = 1024 * 1024;

const WINDOW: MmuWindow = MmuWindow {
    virtual_base: 0x5000_0000,
    page_bytes: 0x1_0000,
    first_entry: 0,
    entries: 1024,
    physical_pages: 1024,
};

const CACHE: CacheGeometry<()> = CacheGeometry {
    line_bytes: 64,
    data: (),
    writeback_passes: 2,
    instruction: Some(()),
};

const SYNC: BootWait = const {
    match BootWait::new("cache-sync", Duration::from_micros(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    MmuWrite(u16, MmuEntry),
    SyncRange(u32, u32),
    SyncStart(SyncCommand),
}

/// The MMU's table and the cache's sync engine as one model.
struct Model {
    clock: Rc<VirtualClock>,
    log: Vec<Op>,
    entries: Vec<Option<MmuEntry>>,
    sync_until: Option<Instant>,
    sync_stuck: bool,
    discard_mapping: bool,
}

type Shared = Rc<RefCell<Model>>;

fn model(clock: &Rc<VirtualClock>) -> Shared {
    Rc::new(RefCell::new(Model {
        clock: Rc::clone(clock),
        log: Vec::new(),
        entries: vec![None; 1024],
        sync_until: None,
        sync_stuck: false,
        discard_mapping: false,
    }))
}

struct Owner(Shared);

impl MmuRegisters for Owner {
    fn read_entry(&mut self, _: Access<'_>, index: u16) -> Option<MmuEntry> {
        self.0.borrow().entries[usize::from(index)]
    }
    fn write_entry(&mut self, _: Access<'_>, index: u16, entry: MmuEntry) {
        let mut model = self.0.borrow_mut();
        model.log.push(Op::MmuWrite(index, entry));
        if !model.discard_mapping {
            model.entries[usize::from(index)] = Some(entry);
        }
    }
}

impl PsramMemory for Owner {
    const WINDOW: MmuWindow = WINDOW;
}

impl CacheSyncRegisters for Owner {
    type Map = ();
    fn set_range(
        &mut self,
        _: Access<'_>,
        (): (),
        range: LineRange,
    ) -> Result<(), crate::cache::CacheFailure> {
        self.0
            .borrow_mut()
            .log
            .push(Op::SyncRange(range.start(), range.size()));
        Ok(())
    }
    fn start(&mut self, _: Access<'_>, command: SyncCommand) -> Result<(), Busy> {
        let mut model = self.0.borrow_mut();
        model.log.push(Op::SyncStart(command));
        let at = model.clock.now().saturating_add(Duration::from_micros(3));
        model.sync_until = Some(at);
        Ok(())
    }
    fn done(&self, _: Access<'_>) -> bool {
        let model = self.0.borrow();
        !model.sync_stuck
            && model
                .sync_until
                .is_some_and(|until| model.clock.now() >= until)
    }
}

use oer_portable_clock::Clock;

fn mapped_on(model: &Shared, size: u32) -> Result<MappedPsram<Owner>, PsramError<Owner>> {
    let clock = Rc::clone(&model.borrow().clock);
    let ticking = Ticking::new(&clock);
    let budget =
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(9)).expect("below");
    let deadline = BootDeadline::start(&ticking, budget);
    let mut cache = Owner(Rc::clone(model));
    map(
        Owner(Rc::clone(model)),
        size,
        &mut cache,
        CACHE,
        SYNC,
        &deadline,
    )
}

fn ops(model: &Shared) -> Vec<Op> {
    model.borrow().log.clone()
}

#[test]
fn a_mapping_covers_the_size_from_the_window_s_first_page_then_invalidates_it() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    let mapped = mapped_on(&model, 16 * MIB).unwrap_or_else(|_| panic!("mapped"));
    let observed = mapped.mapped();
    let (owner, range) = mapped.into_parts();
    assert!(
        Rc::ptr_eq(&owner.0, &model),
        "the witness holds the exact owner"
    );
    assert_eq!(range, observed);
    assert_eq!(
        range,
        MappedRange {
            virtual_start: 0x5000_0000,
            len: 16 * MIB
        }
    );
    let ops = ops(&model);
    let writes: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::MmuWrite(index, entry) => Some((*index, *entry)),
            _ => None,
        })
        .collect();
    assert_eq!(writes.len(), 256, "16 MiB of 64-KiB pages");
    for (page, (index, entry)) in writes.iter().enumerate() {
        assert_eq!(usize::from(*index), page);
        assert_eq!(
            *entry,
            MmuEntry {
                target: MmuTarget::Psram,
                page: u32::try_from(page).unwrap()
            }
        );
    }
    let first_sync = ops
        .iter()
        .position(|op| matches!(op, Op::SyncRange(..)))
        .expect("the window's lines invalidated");
    let last_write = ops
        .iter()
        .rposition(|op| matches!(op, Op::MmuWrite(..)))
        .expect("mapped");
    assert!(
        last_write < first_sync,
        "mapped before its lines are dropped"
    );
    assert_eq!(ops[first_sync], Op::SyncRange(0x5000_0000, 16 * MIB));
}

#[test]
fn a_size_of_no_whole_page_is_refused_before_any_entry_and_keeps_the_owner() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    let error = mapped_on(&model, 16 * MIB + 1).err().expect("refused");
    assert_eq!(error.failure(), BootFailure::Mmu(MmuFailure::Misaligned));
    let (owner, _) = error.into_parts();
    assert!(Rc::ptr_eq(&owner.0, &model));
    assert!(ops(&model).is_empty(), "nothing written");
}

#[test]
fn late_mapping_and_cache_failures_retain_the_owner_without_a_witness() {
    for cache_timeout in [false, true] {
        let clock = Rc::new(VirtualClock::new());
        let model = model(&clock);
        model.borrow_mut().sync_stuck = cache_timeout;
        model.borrow_mut().discard_mapping = !cache_timeout;
        let error = mapped_on(&model, 16 * MIB)
            .err()
            .expect("late failure grants no mapping");
        assert_eq!(
            error.failure(),
            if cache_timeout {
                BootFailure::Wait(WaitFailure::TimedOut("cache-sync"))
            } else {
                BootFailure::Mmu(MmuFailure::Readback)
            }
        );
        let (owner, _) = error.into_parts();
        assert!(Rc::ptr_eq(&owner.0, &model));
        assert!(ops(&model).iter().any(|op| matches!(op, Op::MmuWrite(..))));
        assert_eq!(
            ops(&model).iter().any(|op| matches!(op, Op::SyncStart(..))),
            cache_timeout,
            "a mapping that did not read back drops no line"
        );
    }
}
