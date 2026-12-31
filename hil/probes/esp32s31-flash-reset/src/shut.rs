//! A flash page read by loads while core 0's instruction fetch is
//! suspended: what the bootstrap's timing sweep would do
//! under one suspension for all its pages.
//!
//! A line the cache already holds answers a load without the flash. So one
//! free MMU entry maps two flash pages in turn: the cache holds the first
//! one's lines when the entry comes to map the second. The loads that
//! follow with no line dropped show whether such a line answers; the lines
//! are dropped before the loads under the suspension, whose words are then
//! the second page's only if they came from the flash.
//!
//! What was read is written to a record in memory a reset keeps, step by
//! step, before the bus opens again: the return into code fetched over it
//! may fault, and the host then asks the next boot for the record.

use oer_hil_services_flash_reset::{
    Bus, Differs, FlashPage, HALF_WORDS, LoadCycles, Opening, Read, ReadShut, ShutFailure,
    ShutRead, ShutRecord, ShutRecordRead, ShutStep,
};
use oer_ip_espressif_cache_block::{IbusAccess, Lines, WriteBackAndDrop};
use oer_ip_espressif_spi_mem_c_block::{EntryIndex, FlashController, Page};
use oer_ip_espressif_spi1_mem_c_block::FlashCommandPort;
use oer_portable_machine_mmio::{read_volatile, write_volatile};
use oer_portable_memory_placement::retained::RetainedGuard;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_drivers_cache::{self as cache, CORE_0, L1Cache};
use oer_soc_espressif_esp32s31_drivers_flash::{self as flash, FlashGeometry, WINDOW};
use oer_soc_espressif_esp32s31_hal::system::boot::COMMAND_WAIT;
use oer_soc_espressif_esp32s31_hal::system::root::FlashParts;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{FlashControllerPlaced, FlashPortPlaced};
use oer_soc_espressif_family_boot::mmu::Flash as FlashMemory;
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};

use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_counter::Ticks;

use crate::words::{Cycles, MICROSECOND, SinceBegun, suspend};

/// The chip's own controller by which the cache reads the flash.
type CacheSide = FlashController<FlashControllerPlaced>;

/// A flash page's bytes.
const PAGE_BYTES: Offset = Offset::new(256);

/// The reads' budget: the masked stretch and the commands before it take
/// microseconds, a wait that fails its own bound.
const BUDGET: BootBudget = const {
    match BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    }
};

/// The settle of [`Opening::ReadBackAndSettle`]: 20 us, the longest a level
/// is held by a spin.
const SETTLE: Ticks<HartCycles> = MICROSECOND.saturating_mul(20);

/// The record's step before any: what a cleared record holds.
const NO_STEP: u32 = 0;
/// The record's bus not read yet, open and shut.
const NOT_READ: u32 = 0;
const OPEN: u32 = 1;
const SHUT: u32 = 2;
/// The record's number of the first differing word when none does.
const NONE_DIFFERS: u32 = u32::MAX;

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last request's record, which the program's start takes for good.
    static RECORD: Record;
}

/// The record in the memory a reset keeps, held by the one task that runs the requests.
pub type Kept = RetainedGuard<'static, Record>;

/// The record, for the program's start: nothing else holds it.
pub fn kept() -> Option<Kept> {
    RECORD.try_lock()
}

/// What the reads wrote as they went. Every field is a word, since the memory
/// holds whatever an earlier boot, or none, left.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
pub struct Record {
    run: u32,
    step: u32,
    while_loading: u32,
    after_opening: u32,
    equal: [u32; 2],
    differs_at: u32,
    differs_loaded: u32,
    differs_wanted: u32,
    open_cycles: u32,
    kept_cycles: u32,
    shut_cycles: u32,
    reopened_cycles: u32,
    first_by_command: FlashPage,
    second_by_command: FlashPage,
    open: FlashPage,
    kept: FlashPage,
    shut: FlashPage,
    reopened: FlashPage,
}

impl Record {
    /// The record of `run` before its first step. No field is left from an
    /// earlier request.
    const fn cleared(run: u32) -> Self {
        const PAGE: FlashPage = [[0; HALF_WORDS]; 2];
        Self {
            run,
            step: NO_STEP,
            while_loading: NOT_READ,
            after_opening: NOT_READ,
            equal: [0; 2],
            differs_at: NONE_DIFFERS,
            differs_loaded: 0,
            differs_wanted: 0,
            open_cycles: 0,
            kept_cycles: 0,
            shut_cycles: 0,
            reopened_cycles: 0,
            first_by_command: PAGE,
            second_by_command: PAGE,
            open: PAGE,
            kept: PAGE,
            shut: PAGE,
            reopened: PAGE,
        }
    }

    /// The step reached, stored after what it names and read back, so that
    /// it lies in the memory before the next register's write.
    #[inline(always)]
    fn reached(&mut self, step: ShutStep) {
        write_volatile(&mut self.step, code(step));
        let _ = read_volatile(&self.step);
    }
}

/// The step as the record holds it: never [`NO_STEP`].
#[inline(always)]
const fn code(step: ShutStep) -> u32 {
    match step {
        ShutStep::Begun => 1,
        ShutStep::Suspending => 2,
        ShutStep::Refused => 3,
        ShutStep::Suspended => 4,
        ShutStep::Loaded => 5,
        ShutStep::Compared => 6,
        ShutStep::Returned => 7,
        ShutStep::Ended => 8,
    }
}

/// The bus as the record holds it.
#[inline(always)]
const fn bus_code(access: IbusAccess) -> u32 {
    match access {
        IbusAccess::Enabled => OPEN,
        IbusAccess::Disabled => SHUT,
    }
}

/// The octets of a page's half, as it is read.
const HALF_BYTES: Offset = Offset::new(PAGE_BYTES.get() / 2);

const _: () = {
    if HALF_BYTES.get() as usize != size_of::<[u32; HALF_WORDS]>() {
        panic!("a page is read in its two halves");
    }
};

/// A record's word that names no reading of the bus.
struct NoReading;

/// The bus as a record's word names it, absent where it was not read.
const fn bus(word: u32) -> Result<Option<Bus>, NoReading> {
    match word {
        NOT_READ => Ok(None),
        OPEN => Ok(Some(Bus::Open)),
        SHUT => Ok(Some(Bus::Shut)),
        _ => Err(NoReading),
    }
}

/// The record as the service carries it.
pub fn record(record: &Record) -> ShutRecordRead {
    match carried(record) {
        Some(record) => ShutRecordRead::Read(record),
        None => ShutRecordRead::None,
    }
}

fn carried(record: &Record) -> Option<ShutRecord> {
    let step = [
        ShutStep::Begun,
        ShutStep::Suspending,
        ShutStep::Refused,
        ShutStep::Suspended,
        ShutStep::Loaded,
        ShutStep::Compared,
        ShutStep::Returned,
        ShutStep::Ended,
    ]
    .into_iter()
    .find(|step| code(*step) == record.step)?;
    Some(ShutRecord {
        run: record.run,
        step,
        while_loading: bus(record.while_loading).ok()?,
        after_opening: bus(record.after_opening).ok()?,
        equal: record.equal,
        differs: (record.differs_at != NONE_DIFFERS).then_some(Differs {
            word: record.differs_at,
            loaded: record.differs_loaded,
            wanted: record.differs_wanted,
        }),
        cycles: LoadCycles {
            open: record.open_cycles,
            kept: record.kept_cycles,
            shut: record.shut_cycles,
            reopened: record.reopened_cycles,
        },
    })
}

/// The recorded words of `read`.
pub const fn page(record: &Record, read: Read) -> FlashPage {
    match read {
        Read::FirstByCommand => record.first_by_command,
        Read::SecondByCommand => record.second_by_command,
        Read::Open => record.open,
        Read::Kept => record.kept,
        Read::Shut => record.shut,
        Read::Reopened => record.reopened,
    }
}

/// The controllers' blocks the reads go through, made of the parts by the
/// first request and kept for the next one.
pub struct Blocks {
    controller: CacheSide,
    port: FlashCommandPort<FlashPortPlaced>,
}

impl Blocks {
    pub fn new(parts: FlashParts) -> Self {
        Self {
            controller: CacheSide::new(parts.cache_side),
            port: FlashCommandPort::new(parts.command_port),
        }
    }
}

/// Where a request's reads lie, checked against the MMU's page.
pub struct Place {
    first: Page,
    second: Page,
    /// Bytes into the MMU's page.
    offset: Offset,
}

impl Place {
    /// The request's place; `None` past the pages an entry names or the
    /// MMU's page, or not at a flash page.
    pub fn of(request: ReadShut) -> Option<Self> {
        let offset = Offset::new(request.offset);
        if !request.offset.is_multiple_of(PAGE_BYTES.get()) || offset >= WINDOW.page_bytes() {
            return None;
        }
        Some(Self {
            first: U32::new(u32::from(request.first)).ok()?,
            second: U32::new(u32::from(request.second)).ok()?,
            offset,
        })
    }

    /// The flash's address of the reads in `page`.
    fn flash(&self, page: Page) -> Option<Address<FlashMemory>> {
        let start = WINDOW.page_bytes().checked_mul(page.get())?;
        Address::new(start.get()).checked_add(self.offset)
    }
}

/// The words of the flash page at `address` of the window, by loads, and
/// the hart's cycles they took. The words' stores are volatile: they lie in
/// `words` before the step that names them.
#[inline(always)]
fn load(address: Address<Image>, words: &mut FlashPage) -> Ticks<HartCycles> {
    let start = oer_portable_machine_riscv::cycle32();
    let mut at = address;
    for word in words.iter_mut().flatten() {
        write_volatile(word, crate::window::read(at));
        // Within the flash page, whose end the window holds.
        at = Address::new(at.get().wrapping_add(4));
    }
    oer_portable_machine_riscv::cycle32().since(start)
}

/// The second page's words by loads with core 0's instruction fetch
/// suspended, by the bootstrap's own suspension and waits, then compared
/// with the command port's and recorded, all with the bus still shut; then
/// the fetch resumed by the suspension's own end and what `opening`
/// adds, and nothing else before the return, so that a return that works
/// shows what is enough. The bus as read back; `None` if a wait failed.
///
/// The runtime's code lies in PSRAM and is fetched over the bus this
/// shuts, so this function lies in SRAM and reaches nothing outside it
/// (the image's hot-reach report). Its stack lies in PSRAM, which the data
/// bus keeps reaching; the record in the retained memory, which no cache
/// serves. It runs with the hart's interrupts masked.
#[oer_portable_memory_hot::hot(1)]
fn load_shut(
    caches: &mut L1Cache,
    address: Address<Image>,
    record: &mut Record,
    opening: Opening,
    deadline: &BootDeadline<'_, Cycles, SinceBegun>,
) -> Option<IbusAccess> {
    record.reached(ShutStep::Suspending);
    let resumed = match suspend(caches, deadline) {
        Some(suspended) => {
            write_volatile(
                &mut record.while_loading,
                bus_code(suspended.instruction_bus()),
            );
            record.reached(ShutStep::Suspended);
            let cycles = load(address, &mut record.shut);
            write_volatile(&mut record.shut_cycles, cycles.count());
            record.reached(ShutStep::Loaded);
            compare(record);
            record.reached(ShutStep::Compared);
            drop(suspended);
            Some(())
        }
        None => {
            record.reached(ShutStep::Refused);
            None
        }
    };
    let opened = caches.instruction_cache::<CORE_0>().bus();
    match opening {
        Opening::ReadBack => {}
        Opening::ReadBackAndSettle => {
            let from = oer_portable_machine_riscv::cycle32();
            while oer_portable_machine_riscv::cycle32().since(from) < SETTLE {}
        }
    }
    resumed.map(|()| opened)
}

/// The words loaded under the suspension against the command port's: a bit a
/// word that is equal, and the first that is not.
#[inline(always)]
fn compare(record: &mut Record) {
    let mut number = 0_u32;
    let mut differs = false;
    for ((equal, loaded), wanted) in record
        .equal
        .iter_mut()
        .zip(&record.shut)
        .zip(&record.second_by_command)
    {
        let mut mask = 0_u32;
        let mut bit = 1_u32;
        for (loaded, wanted) in loaded.iter().zip(wanted) {
            let equal = *loaded == *wanted;
            if equal {
                mask |= bit;
            }
            if !equal && !differs {
                differs = true;
                write_volatile(&mut record.differs_at, number);
                write_volatile(&mut record.differs_loaded, *loaded);
                write_volatile(&mut record.differs_wanted, *wanted);
            }
            bit = bit.wrapping_shl(1);
            number = number.wrapping_add(1);
        }
        write_volatile(equal, mask);
    }
}

/// The data cache's lines of the flash page at `address` dropped, by the command that first writes back what is dirty:
/// no store reaches the flash's window, so nothing of them is.
fn drop_lines(
    caches: &mut L1Cache,
    address: Address<Image>,
    deadline: &BootDeadline<'_, Cycles, SinceBegun>,
) -> Option<()> {
    let lines = WriteBackAndDrop(Lines::cover(address.get(), PAGE_BYTES.get()).ok()?);
    cache::sync(caches.sync_engine(), lines, cache::SYNC, deadline)
        .map(drop)
        .ok()
}

/// `entry` mapping `page`, read back.
fn map(controller: &mut CacheSide, entry: EntryIndex, page: Page) -> Option<()> {
    controller.write_entry(entry, page);
    (controller.read_entry(entry) == Some(page)).then_some(())
}

/// The MMU's first entry that maps nothing.
fn free_entry(controller: &mut CacheSide) -> Option<EntryIndex> {
    core::iter::successors(Some(EntryIndex::constant::<0>()), |entry| entry.next())
        .find(|entry| controller.read_entry(*entry).is_none())
}

/// A request's reads, in the order of [`Read`], into the record: the command
/// port's, then the loads with the hart's interrupts masked, through the
/// first free entry, whose mapping is taken down on every way out.
pub fn read(
    blocks: &mut Blocks,
    caches: &mut L1Cache,
    record: &mut Record,
    place: &Place,
    request: ReadShut,
) -> ShutRead {
    *record = Record::cleared(request.run);
    record.reached(ShutStep::Begun);
    let Some(entry) = free_entry(&mut blocks.controller) else {
        return ShutRead::NoFreeEntry;
    };
    let read = reads(blocks, caches, entry, place, request.opening, record);
    blocks.controller.clear_entry(entry);
    match read {
        Ok(()) => ShutRead::Done,
        Err(failure) => ShutRead::Failed(failure),
    }
}

fn reads(
    Blocks { controller, port }: &mut Blocks,
    caches: &mut L1Cache,
    entry: EntryIndex,
    place: &Place,
    opening: Opening,
    record: &mut Record,
) -> Result<(), ShutFailure> {
    let clock = Cycles::since(oer_portable_machine_riscv::cycle32());
    let deadline = BootDeadline::start(&clock, BUDGET);
    for (page, words) in [
        (place.first, &mut record.first_by_command),
        (place.second, &mut record.second_by_command),
    ] {
        let mut from = place.flash(page).ok_or(ShutFailure::Command)?;
        // The flash up to the page's end, the bound of its reads: the page is
        // one the MMU can name.
        let flash = FlashGeometry {
            capacity: from
                .checked_add(PAGE_BYTES)
                .and_then(|end| end.checked_sub(Address::new(0)))
                .ok_or(ShutFailure::Command)?,
        };
        for half in words {
            flash::read(port, flash, from, half, COMMAND_WAIT, &deadline)
                .map_err(|_| ShutFailure::Command)?;
            from = from.checked_add(HALF_BYTES).ok_or(ShutFailure::Command)?;
        }
    }
    let address = crate::window::address(entry, place.offset);
    oer_portable_machine_riscv::interrupt_free(|| {
        map(controller, entry, place.first).ok_or(ShutFailure::Entry)?;
        drop_lines(caches, address, &deadline).ok_or(ShutFailure::Lines)?;
        record.open_cycles = load(address, &mut record.open).count();
        map(controller, entry, place.second).ok_or(ShutFailure::Entry)?;
        record.kept_cycles = load(address, &mut record.kept).count();
        drop_lines(caches, address, &deadline).ok_or(ShutFailure::Lines)?;
        let opened = load_shut(caches, address, record, opening, &deadline)
            .ok_or(ShutFailure::Suspension)?;
        record.after_opening = bus_code(opened);
        record.reached(ShutStep::Returned);
        drop_lines(caches, address, &deadline).ok_or(ShutFailure::Lines)?;
        record.reopened_cycles = load(address, &mut record.reopened).count();
        record.reached(ShutStep::Ended);
        Ok(())
    })
}
