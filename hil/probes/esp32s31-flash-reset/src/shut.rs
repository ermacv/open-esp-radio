//! A flash page read by loads while core 0's instruction fetch is
//! suspended (tasks/711, Q3): what the bootstrap's timing sweep would do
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

use oer_chips_esp32s31_drivers_flash::{BootReader, WINDOW};
use oer_chips_esp32s31_hal::system::boot::{
    CACHE_GEOMETRY, CACHE_SYNC, COMMAND_WAIT, CacheRegisters, FlashGeometry, IbusAccess,
    SUSPEND_WAITS,
};
use oer_chips_esp32s31_hal::system::root::FlashParts;
use oer_chips_esp32s31_ip_spi_mem_c_block::{EntryIndex, FlashController, Page};
use oer_chips_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_chips_family_boot::Access;
use oer_chips_family_boot::cache::{invalidate_data, resume_fetch, suspend_fetch};
use oer_chips_family_boot::flash::{self, FlashPort};
use oer_chips_family_boot::wait::{BootBudget, BootDeadline};
use oer_hil_services_flash_reset::{
    Bus, Differs, FlashPage, HALF_WORDS, LoadCycles, Opening, Read, ReadShut, ShutFailure,
    ShutRead, ShutRecord, ShutRecordRead, ShutStep,
};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{read_volatile, write_volatile};
use oer_portable_time::Duration;

use crate::words::{CYCLES_A_MICROSECOND, Cycles};

/// A flash page's bytes.
const PAGE_BYTES: u32 = 256;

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
const SETTLE_CYCLES: u32 = 20 * CYCLES_A_MICROSECOND;

/// The record's step before any: what a cleared record holds.
const NO_STEP: u32 = 0;
/// The record's bus not read yet, open and shut.
const NOT_READ: u32 = 0;
const OPEN: u32 = 1;
const SHUT: u32 = 2;
/// The record's number of the first differing word when none does.
const NONE_DIFFERS: u32 = u32::MAX;

oer_chips_family_platform_runtime::retained_static! {
    /// The last request's record. One task runs the requests, so the claim
    /// is always free; a boot frees it.
    static RECORD: Record;
}

/// What the reads wrote as they went. Every field is a word, since the memory
/// holds whatever an earlier boot, or none, left.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Record {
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

/// The bus a record's word names; `None` for a word that names none.
const fn bus(word: u32) -> Option<Option<Bus>> {
    match word {
        NOT_READ => Some(None),
        OPEN => Some(Some(Bus::Open)),
        SHUT => Some(Some(Bus::Shut)),
        _ => None,
    }
}

/// The record as the service carries it.
pub fn record() -> ShutRecordRead {
    match RECORD.try_lock().and_then(|record| carried(&record)) {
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
        while_loading: bus(record.while_loading)?,
        after_opening: bus(record.after_opening)?,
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

/// The recorded words of `read`; zeros if the record is held, which no
/// request finds.
pub fn page(read: Read) -> FlashPage {
    let Some(record) = RECORD.try_lock() else {
        return FlashPage::default();
    };
    match read {
        Read::FirstByCommand => record.first_by_command,
        Read::SecondByCommand => record.second_by_command,
        Read::Open => record.open,
        Read::Kept => record.kept,
        Read::Shut => record.shut,
        Read::Reopened => record.reopened,
    }
}

/// The command port, as the family's read borrows it.
struct Port(FlashCommandPort);

impl FlashPort for Port {
    type Block = FlashCommandPort;

    fn command_port(&mut self, _: Access<'_>) -> &mut FlashCommandPort {
        &mut self.0
    }
}

/// The controllers' blocks the reads go through, made of the parts by the
/// first request and kept for the next one.
pub struct Blocks {
    controller: FlashController,
    port: Port,
}

impl Blocks {
    pub fn new(parts: FlashParts) -> Self {
        Self {
            controller: FlashController::new(parts.cache_side),
            port: Port(FlashCommandPort::new(parts.command_port)),
        }
    }
}

/// Where a request's reads lie, checked against the MMU's window.
pub struct Place {
    entry: EntryIndex,
    first: Page,
    second: Page,
    /// Bytes into the MMU's page.
    offset: u32,
    /// The window's address of the entry's `offset`.
    address: u32,
}

impl Place {
    /// The request's place; `None` outside the window, or not at a flash
    /// page.
    pub fn of(request: ReadShut) -> Option<Self> {
        if request.offset % PAGE_BYTES != 0 || request.offset >= WINDOW.page_bytes() {
            return None;
        }
        Some(Self {
            entry: EntryIndex::new(usize::from(request.entry)).ok()?,
            first: U32::new(u32::from(request.first)).ok()?,
            second: U32::new(u32::from(request.second)).ok()?,
            offset: request.offset,
            address: WINDOW
                .page_bytes()
                .checked_mul(u32::from(request.entry))
                .and_then(|page| page.checked_add(request.offset))
                .and_then(|offset| WINDOW.virtual_base().checked_add(offset))?,
        })
    }

    /// The flash's address of the reads in `page`.
    fn flash(&self, page: Page) -> Option<u32> {
        page.get()
            .checked_mul(WINDOW.page_bytes())?
            .checked_add(self.offset)
    }
}

/// The words of the flash page at `address` of the window, by loads, and
/// the hart's cycles they took. The words' stores are volatile: they lie in
/// `words` before the step that names them.
#[inline(always)]
fn load(address: u32, words: &mut FlashPage) -> u32 {
    let start = oer_portable_riscv::cycle32();
    let mut at = address;
    for word in words.iter_mut().flatten() {
        write_volatile(word, crate::window::read(at));
        at = at.wrapping_add(4);
    }
    oer_portable_riscv::cycle32().wrapping_sub(start)
}

/// The second page's words by loads with core 0's instruction fetch
/// suspended, by the bootstrap's own suspension and waits, then compared
/// with the command port's and recorded, all with the bus still shut; then
/// the fetch resumed by the bootstrap's own resumption and what `opening`
/// adds, and nothing else before the return, so that a return that works
/// shows what is enough. The bus as read back; `None` if a wait failed.
///
/// The runtime's code lies in PSRAM and is fetched over the bus this
/// shuts, so this function lies in SRAM and reaches nothing outside it
/// (the image's hot-reach report). Its stack lies in PSRAM, which the data
/// bus keeps reaching; the record in the retained memory, which no cache
/// serves. It runs with the hart's interrupts masked.
#[oer_portable_hot::hot(1)]
fn load_shut(
    cache: &mut CacheRegisters,
    address: u32,
    record: &mut Record,
    opening: Opening,
    deadline: &BootDeadline<'_, Cycles>,
) -> Option<IbusAccess> {
    record.reached(ShutStep::Suspending);
    let resumed = match suspend_fetch(cache, SUSPEND_WAITS, deadline) {
        Ok(suspended) => {
            write_volatile(&mut record.while_loading, bus_code(cache.instruction_bus()));
            record.reached(ShutStep::Suspended);
            let cycles = load(address, &mut record.shut);
            write_volatile(&mut record.shut_cycles, cycles);
            record.reached(ShutStep::Loaded);
            compare(record);
            record.reached(ShutStep::Compared);
            resume_fetch(cache, suspended);
            Some(())
        }
        Err(_) => {
            record.reached(ShutStep::Refused);
            None
        }
    };
    let opened = cache.instruction_bus();
    match opening {
        Opening::ReadBack => {}
        Opening::ReadBackAndSettle => {
            let from = oer_portable_riscv::cycle32();
            while oer_portable_riscv::cycle32().wrapping_sub(from) < SETTLE_CYCLES {}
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
            if *loaded == *wanted {
                mask |= bit;
            } else if !differs {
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

/// The data cache's lines of the flash page at `address` dropped.
fn drop_lines(
    cache: &mut CacheRegisters,
    address: u32,
    deadline: &BootDeadline<'_, Cycles>,
) -> Option<()> {
    invalidate_data(
        cache,
        CACHE_GEOMETRY,
        address,
        PAGE_BYTES,
        CACHE_SYNC,
        deadline,
    )
    .ok()
    .map(|_| ())
}

/// `entry` mapping `page`, read back.
fn map(controller: &mut FlashController, entry: EntryIndex, page: Page) -> Option<()> {
    controller.write_entry(entry, Some(page));
    (controller.read_entry(entry) == Some(page)).then_some(())
}

/// A request's reads, in the order of [`Read`], into the record: the command
/// port's, then the loads with the hart's interrupts masked. The entry is
/// left free, unless a step failed.
pub fn read(
    blocks: &mut Blocks,
    cache: &mut CacheRegisters,
    place: &Place,
    request: ReadShut,
) -> ShutRead {
    let Some(mut record) = RECORD.try_lock() else {
        return ShutRead::RecordHeld;
    };
    *record = Record::cleared(request.run);
    record.reached(ShutStep::Begun);
    if blocks.controller.read_entry(place.entry).is_some() {
        return ShutRead::Occupied;
    }
    match reads(blocks, cache, place, request.opening, &mut record) {
        Ok(()) => ShutRead::Done,
        Err(failure) => ShutRead::Failed(failure),
    }
}

fn reads(
    Blocks { controller, port }: &mut Blocks,
    cache: &mut CacheRegisters,
    place: &Place,
    opening: Opening,
    record: &mut Record,
) -> Result<(), ShutFailure> {
    let clock = Cycles::since(oer_portable_riscv::cycle32());
    let deadline = BootDeadline::start(&clock, BUDGET);
    for (page, words) in [
        (place.first, &mut record.first_by_command),
        (place.second, &mut record.second_by_command),
    ] {
        let mut from = place.flash(page).ok_or(ShutFailure::Command)?;
        // The flash up to the page's end, the bound of its reads: the page is
        // one the MMU can name.
        let flash = FlashGeometry {
            capacity: from.checked_add(PAGE_BYTES).ok_or(ShutFailure::Command)?,
        };
        for half in words {
            flash::read::<BootReader, _, _>(port, flash, from, half, COMMAND_WAIT, &deadline)
                .map_err(|_| ShutFailure::Command)?;
            from = from.wrapping_add(HALF_WORDS as u32 * 4);
        }
    }
    oer_portable_riscv::interrupt_free(|| {
        map(controller, place.entry, place.first).ok_or(ShutFailure::Entry)?;
        drop_lines(cache, place.address, &deadline).ok_or(ShutFailure::Lines)?;
        record.open_cycles = load(place.address, &mut record.open);
        map(controller, place.entry, place.second).ok_or(ShutFailure::Entry)?;
        record.kept_cycles = load(place.address, &mut record.kept);
        drop_lines(cache, place.address, &deadline).ok_or(ShutFailure::Lines)?;
        let opened = load_shut(cache, place.address, record, opening, &deadline)
            .ok_or(ShutFailure::Suspension)?;
        record.after_opening = bus_code(opened);
        record.reached(ShutStep::Returned);
        drop_lines(cache, place.address, &deadline).ok_or(ShutFailure::Lines)?;
        record.reopened_cycles = load(place.address, &mut record.reopened);
        controller.write_entry(place.entry, None);
        record.reached(ShutStep::Ended);
        Ok(())
    })
}
