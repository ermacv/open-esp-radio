//! The external-memory MMU of the boot: one entry per page of a virtual
//! window, each naming a physical page of the one memory its table maps,
//! the flash or the PSRAM.
//!
//! An entry is read and written through an index selector and a content
//! word, so even a read changes the selector: every operation takes the MMU
//! by `&mut`, and an index and its content are one call of the chip's
//! registers, never interleaved with another entry's. An entry reads as
//! free, as a page or as [`Entry::Foreign`]: an invalid entry is never
//! taken for page 0, nor a valid one the table does not map for a free one.
//! A mapping refuses a misaligned or out-of-window range and an entry that
//! already maps something else, and reads every entry it wrote back.
//!
//! A table's window is its type's ([`MmuRegisters::WINDOW`]), a constant
//! whose shape [`MmuWindow::new`] checks: no caller names another. An
//! entry's index and page are of the table's own types, its entries and
//! its page field's width: an address is narrowed to an index once
//! ([`MmuWindow::locate`], [`MmuFailure::OutsideWindow`]) and a flash or
//! PSRAM address to a page once ([`MmuFailure::PhysicalRange`]), before
//! any register access.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:309-366`
//! (index then content, for a read and a write; the valid and target
//! flags), `components/soc/esp32s31/include/soc/ext_mem_defs.h:57-94`
//! (flags, 1024 entries, the window bases).

use core::num::NonZeroU32;
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;

use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::{Index, bits::U32};

use crate::BootFailure;

/// The flash's own addresses: its bytes from its first one, as its commands
/// and a page of its MMU name them, and not where a window shows them.
#[derive(Clone, Copy, Debug)]
pub enum Flash {}

/// The PSRAM's own addresses, as [`Flash`]'s.
#[derive(Clone, Copy, Debug)]
pub enum Psram {}

/// What an entry of a table holds, its page field `PAGE_BITS` wide.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry<const PAGE_BITS: u32> {
    /// The entry is not valid: it maps nothing.
    Free,
    /// The entry maps this physical page, in pages of the window's size.
    Page(U32<PAGE_BITS>),
    /// The entry is valid and maps no page of the table's memory.
    Foreign,
}

/// One MMU table of `ENTRIES` entries, each with a page field `PAGE_BITS`
/// wide: its index selector, its content word and its window.
pub trait MmuRegisters<const ENTRIES: usize, const PAGE_BITS: u32> {
    /// The memory whose pages the table's entries name: [`Flash`] or
    /// [`Psram`].
    type Memory;
    /// The window the table serves, from its entry 0.
    const WINDOW: MmuWindow<ENTRIES, PAGE_BITS>;
    /// Select `index` and read its entry.
    fn read_entry(&mut self, index: Index<ENTRIES>) -> Entry<PAGE_BITS>;
    /// Select `index` and map `page` there.
    fn write_entry(&mut self, index: Index<ENTRIES>, page: U32<PAGE_BITS>);
}

/// The virtual window an MMU table of `ENTRIES` entries serves, each entry
/// naming a physical page of `PAGE_BITS` bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MmuWindow<const ENTRIES: usize, const PAGE_BITS: u32> {
    virtual_base: Address<Image>,
    page_bytes: NonZeroU32,
}

impl<const ENTRIES: usize, const PAGE_BITS: u32> MmuWindow<ENTRIES, PAGE_BITS> {
    /// The window from `virtual_base` of the table's pages of `page_bytes`
    /// bytes; or `None` for a page that is no power of two, a base inside
    /// a page, a table without an entry, or a window that ends past 32
    /// bits.
    pub const fn new(virtual_base: Address<Image>, page_bytes: Offset) -> Option<Self> {
        let page_bytes = page_bytes.get();
        if !page_bytes.is_power_of_two()
            || !virtual_base.get().is_multiple_of(page_bytes)
            || ENTRIES == 0
        {
            return None;
        }
        let Some(bytes) = (page_bytes as u64).checked_mul(ENTRIES as u64) else {
            return None;
        };
        match (virtual_base.get() as u64).checked_add(bytes) {
            Some(end) if end <= 1 << u32::BITS => {}
            _ => return None,
        }
        match NonZeroU32::new(page_bytes) {
            Some(page_bytes) => Some(Self {
                virtual_base,
                page_bytes,
            }),
            None => None,
        }
    }

    /// The window's first virtual address, page aligned.
    pub const fn virtual_base(self) -> Address<Image> {
        self.virtual_base
    }

    /// The page, a power of two.
    pub const fn page_bytes(self) -> Offset {
        Offset::new(self.page_bytes.get())
    }

    /// The entry of `address` and its offset in the page, or `None` outside
    /// the window.
    pub fn locate(self, address: Address<Image>) -> Option<(Index<ENTRIES>, Offset)> {
        let offset = address.checked_sub(self.virtual_base)?.get();
        let index = Index::new((offset / self.page_bytes) as usize).ok()?;
        Some((index, Offset::new(offset % self.page_bytes)))
    }

    /// The physical page that holds `address`, or `None` past the pages an
    /// entry names.
    fn page<Memory>(self, address: Address<Memory>) -> Option<U32<PAGE_BITS>> {
        U32::new(address.get() / self.page_bytes).ok()
    }
}

/// Why an MMU entry or range was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MmuFailure {
    /// The address lies outside the window.
    OutsideWindow,
    /// The region lies outside the span the boot mapped.
    Unmapped,
    /// The range or its physical start is not page aligned, or is empty.
    Misaligned,
    /// The physical range exceeds the pages an entry holds.
    PhysicalRange,
    /// An entry of the range is valid and maps anything but its page.
    Occupied,
    /// An entry read back otherwise than written.
    Readback,
}

impl MmuFailure {
    /// The `reason=` word of the failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::OutsideWindow => text!("mmu-outside-window"),
            Self::Unmapped => text!("mmu-unmapped"),
            Self::Misaligned => text!("mmu-misaligned"),
            Self::PhysicalRange => text!("mmu-physical-range"),
            Self::Occupied => text!("mmu-occupied"),
            Self::Readback => text!("mmu-readback"),
        }
    }
}

/// A range the boot mapped and read back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a mapped range is used through its virtual address"]
pub struct MappedRange {
    pub virtual_start: Address<Image>,
    pub len: Offset,
}

/// Map `len` bytes from `physical` at `virtual_start` of the table's
/// window, every entry free or already mapping the same page, and read
/// each back.
pub fn map<R, const ENTRIES: usize, const PAGE_BITS: u32>(
    registers: &mut R,
    virtual_start: Address<Image>,
    physical: Address<R::Memory>,
    len: Offset,
) -> Result<MappedRange, BootFailure>
where
    R: MmuRegisters<ENTRIES, PAGE_BITS>,
{
    let window = R::WINDOW;
    let page_bytes = window.page_bytes;
    let last_offset = len
        .get()
        .checked_sub(1)
        .map(Offset::new)
        .ok_or(MmuFailure::Misaligned)?;
    if !len.get().is_multiple_of(page_bytes.get())
        || !physical.get().is_multiple_of(page_bytes.get())
    {
        return Err(MmuFailure::Misaligned.into());
    }
    let (first, offset) = window
        .locate(virtual_start)
        .ok_or(MmuFailure::OutsideWindow)?;
    if offset.get() != 0 {
        return Err(MmuFailure::Misaligned.into());
    }
    let (last, _) = virtual_start
        .checked_add(last_offset)
        .and_then(|last| window.locate(last))
        .ok_or(MmuFailure::OutsideWindow)?;
    let first_page = window.page(physical).ok_or(MmuFailure::PhysicalRange)?;
    let last_page = physical
        .checked_add(last_offset)
        .and_then(|last| window.page(last))
        .ok_or(MmuFailure::PhysicalRange)?;
    // Both ends of both ranges are admitted before any register access. A
    // number from one end to the other is of the ends' type: no index is
    // clamped and no page loses a bit.
    let indices = (first.get()..=last.get()).map(Index::<ENTRIES>::clamped);
    let pages = (first_page.get()..=last_page.get()).map(U32::<PAGE_BITS>::field::<0>);
    // The two ranges have as many entries as pages.
    let entries = indices.zip(pages);
    for (index, page) in entries.clone() {
        match registers.read_entry(index) {
            Entry::Free => {}
            Entry::Page(mapped) if mapped == page => {}
            Entry::Page(_) | Entry::Foreign => return Err(MmuFailure::Occupied.into()),
        }
    }
    for (index, page) in entries {
        registers.write_entry(index, page);
        if registers.read_entry(index) != Entry::Page(page) {
            return Err(MmuFailure::Readback.into());
        }
    }
    Ok(MappedRange { virtual_start, len })
}

/// The flash image an XIP window shows linearly: its virtual base shows
/// flash at `start`, and every address of the window `start` plus its
/// distance from the base. The image pipeline places each mapped
/// segment of the image at its window offset, so that one start maps them
/// all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashImage {
    /// The flash address the window's virtual base shows, page aligned.
    pub start: Address<Flash>,
}

impl FlashImage {
    /// The flash address `address` of `window` shows.
    pub(crate) fn physical<const ENTRIES: usize, const PAGE_BITS: u32>(
        self,
        window: MmuWindow<ENTRIES, PAGE_BITS>,
        address: Address<Image>,
    ) -> Result<Address<Flash>, MmuFailure> {
        window.locate(address).ok_or(MmuFailure::OutsideWindow)?;
        address
            .checked_sub(window.virtual_base)
            .and_then(|distance| self.start.checked_add(distance))
            .ok_or(MmuFailure::PhysicalRange)
    }

    /// Map the pages that hold `start..end` of the table's window to the
    /// image's flash: [`map`] from the page `start` lies in to the page
    /// boundary at or above `end`. The mapped image is the proof its
    /// readers take.
    pub fn map<R, const ENTRIES: usize, const PAGE_BITS: u32>(
        self,
        registers: &mut R,
        start: Address<Image>,
        end: Address<Image>,
    ) -> Result<MappedImage, BootFailure>
    where
        R: MmuRegisters<ENTRIES, PAGE_BITS, Memory = Flash>,
    {
        // A power of two's mask.
        let mask = R::WINDOW.page_bytes().get().wrapping_sub(1);
        let first = Address::new(start.get() & !mask);
        let last = end
            .checked_add(Offset::new(mask))
            .ok_or(MmuFailure::OutsideWindow)?;
        let last = Address::new(last.get() & !mask);
        let len = last
            .checked_sub(first)
            .filter(|len| len.get() != 0)
            .ok_or(MmuFailure::Misaligned)?;
        let physical_start = self.physical(R::WINDOW, first)?;
        let range = map(registers, first, physical_start, len)?;
        Ok(MappedImage {
            range,
            physical_start,
        })
    }
}

/// The span of the flash image the boot mapped and read back: what reads
/// the image through the window (the payload's copy, the flash tuning's
/// reference) takes its region from here, so that it reads only mapped
/// pages. The span stays mapped through the hand-off.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "the image's readers take their regions from the mapped span"]
pub struct MappedImage {
    range: MappedRange,
    /// The flash address the span's first page shows.
    physical_start: Address<Flash>,
}

impl MappedImage {
    /// The pages the span maps.
    pub const fn range(&self) -> MappedRange {
        self.range
    }

    /// The region of `bytes` bytes at `virtual_start`, with the flash
    /// address it shows: refused when it does not lie inside the span.
    pub fn region(
        &self,
        virtual_start: Address<Image>,
        bytes: Offset,
    ) -> Result<ImageRegion, MmuFailure> {
        let distance = virtual_start
            .checked_sub(self.range.virtual_start)
            .ok_or(MmuFailure::Unmapped)?;
        if distance
            .checked_add(bytes)
            .is_none_or(|end| end > self.range.len)
        {
            return Err(MmuFailure::Unmapped);
        }
        Ok(ImageRegion {
            virtual_start,
            physical_start: self
                .physical_start
                .checked_add(distance)
                .ok_or(MmuFailure::PhysicalRange)?,
            bytes,
        })
    }
}

/// A region of the mapped image: its window address and the flash address
/// it shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageRegion {
    pub virtual_start: Address<Image>,
    pub physical_start: Address<Flash>,
    pub bytes: Offset,
}
