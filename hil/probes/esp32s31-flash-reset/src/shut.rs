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

use oer_chips_esp32s31_drivers_flash::BootReader;
use oer_chips_esp32s31_hal::system::boot::{
    CACHE_GEOMETRY, CACHE_SYNC, COMMAND_WAIT, CacheRegisters, FLASH_MMU_WINDOW, FlashGeometry,
    SUSPEND_WAITS,
};
use oer_chips_esp32s31_hal::system::root::FlashParts;
use oer_chips_esp32s31_ip_spi_mem_c_block::{EntryIndex, FlashController, Page};
use oer_chips_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_chips_family_boot::Access;
use oer_chips_family_boot::cache::{invalidate_data, with_fetch_suspended};
use oer_chips_family_boot::flash::{self, FlashPort};
use oer_chips_family_boot::wait::{BootBudget, BootDeadline};
use oer_hil_services_flash_reset::{
    FlashPage, HALF_WORDS, LoadCycles, Read, ReadShut, ShutFailure, ShutRead,
};
use oer_portable_bounded::bits::U32;
use oer_portable_time::Duration;

use crate::words::Cycles;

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

/// Each read's words, zeros until it ran.
#[derive(Default)]
pub struct Pages {
    first_by_command: FlashPage,
    second_by_command: FlashPage,
    open: FlashPage,
    kept: FlashPage,
    shut: FlashPage,
    reopened: FlashPage,
}

impl Pages {
    /// The words of `read`.
    pub const fn of(&self, read: Read) -> &FlashPage {
        match read {
            Read::FirstByCommand => &self.first_by_command,
            Read::SecondByCommand => &self.second_by_command,
            Read::Open => &self.open,
            Read::Kept => &self.kept,
            Read::Shut => &self.shut,
            Read::Reopened => &self.reopened,
        }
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
        if request.offset % PAGE_BYTES != 0 || request.offset >= FLASH_MMU_WINDOW.page_bytes {
            return None;
        }
        Some(Self {
            entry: EntryIndex::new(usize::from(request.entry)).ok()?,
            first: U32::new(u32::from(request.first)).ok()?,
            second: U32::new(u32::from(request.second)).ok()?,
            offset: request.offset,
            address: FLASH_MMU_WINDOW
                .page_bytes
                .checked_mul(u32::from(request.entry))
                .and_then(|page| page.checked_add(request.offset))
                .and_then(|offset| FLASH_MMU_WINDOW.virtual_base.checked_add(offset))?,
        })
    }

    /// The flash's address of the reads in `page`.
    fn flash(&self, page: Page) -> Option<u32> {
        page.get()
            .checked_mul(FLASH_MMU_WINDOW.page_bytes)?
            .checked_add(self.offset)
    }
}

/// The words of the flash page at `address` of the window, by loads, and
/// the hart's cycles they took.
#[inline(always)]
fn load(address: u32, words: &mut FlashPage) -> u32 {
    let start = oer_portable_riscv::cycle32();
    let mut at = address;
    for word in words.iter_mut().flatten() {
        *word = crate::window::read(at);
        at = at.wrapping_add(4);
    }
    oer_portable_riscv::cycle32().wrapping_sub(start)
}

/// The page's lines dropped, then its words by loads with core 0's
/// instruction fetch suspended, by the bootstrap's own suspension and
/// waits: its bus to the cache shut, its engines idle, its cache frozen
/// and thawed; the fetch resumed after the last load. `None` if a wait
/// failed.
///
/// The runtime's code lies in PSRAM and is fetched over the bus this
/// shuts, so this function lies in SRAM and reaches nothing outside it
/// (the image's hot-reach report). Its stack and `words` lie in PSRAM,
/// which the data bus keeps reaching. It runs with the hart's interrupts
/// masked.
#[oer_portable_hot::hot(1)]
fn load_shut(
    cache: &mut CacheRegisters,
    address: u32,
    words: &mut FlashPage,
    deadline: &BootDeadline<'_, Cycles>,
) -> Option<u32> {
    drop_lines(cache, address, deadline)?;
    with_fetch_suspended(cache, SUSPEND_WAITS, deadline, || load(address, words)).ok()
}

/// The data cache's lines of the flash page at `address` dropped.
#[inline(always)]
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

/// A request's reads, in the order of [`Read`], into `pages`: the command
/// port's, then the loads with the hart's interrupts masked. The entry is
/// left free, unless a step failed.
pub fn read(
    parts: FlashParts,
    cache: &mut CacheRegisters,
    place: &Place,
    pages: &mut Pages,
) -> ShutRead {
    *pages = Pages::default();
    let mut controller = FlashController::new(parts.cache_side);
    if controller.read_entry(place.entry).is_some() {
        return ShutRead::Occupied;
    }
    match reads(
        &mut controller,
        Port(FlashCommandPort::new(parts.command_port)),
        cache,
        place,
        pages,
    ) {
        Ok(cycles) => ShutRead::Done(cycles),
        Err(failure) => ShutRead::Failed(failure),
    }
}

fn reads(
    controller: &mut FlashController,
    mut port: Port,
    cache: &mut CacheRegisters,
    place: &Place,
    pages: &mut Pages,
) -> Result<LoadCycles, ShutFailure> {
    let clock = Cycles::since(oer_portable_riscv::cycle32());
    let deadline = BootDeadline::start(&clock, BUDGET);
    for (page, words) in [
        (place.first, &mut pages.first_by_command),
        (place.second, &mut pages.second_by_command),
    ] {
        let mut from = place.flash(page).ok_or(ShutFailure::Command)?;
        for half in words {
            // The bound of the read's address: the MMU's own.
            let flash = FlashGeometry {
                capacity: FLASH_MMU_WINDOW
                    .page_bytes
                    .saturating_mul(FLASH_MMU_WINDOW.physical_pages),
            };
            flash::read::<BootReader, _, _>(&mut port, flash, from, half, COMMAND_WAIT, &deadline)
                .map_err(|_| ShutFailure::Command)?;
            from = from.wrapping_add(HALF_WORDS as u32 * 4);
        }
    }
    oer_portable_riscv::interrupt_free(|| {
        map(controller, place.entry, place.first).ok_or(ShutFailure::Entry)?;
        drop_lines(cache, place.address, &deadline).ok_or(ShutFailure::Lines)?;
        let open = load(place.address, &mut pages.open);
        map(controller, place.entry, place.second).ok_or(ShutFailure::Entry)?;
        let kept = load(place.address, &mut pages.kept);
        let shut = load_shut(cache, place.address, &mut pages.shut, &deadline)
            .ok_or(ShutFailure::Suspension)?;
        drop_lines(cache, place.address, &deadline).ok_or(ShutFailure::Lines)?;
        let reopened = load(place.address, &mut pages.reopened);
        controller.write_entry(place.entry, None);
        Ok(LoadCycles {
            open,
            kept,
            shut,
            reopened,
        })
    })
}
