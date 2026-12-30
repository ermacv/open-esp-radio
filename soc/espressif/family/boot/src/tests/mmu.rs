use std::vec::Vec;

use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::{Index, bits::U32};

use crate::{
    BootFailure, MmuFailure,
    mmu::{self, Entry, FlashImage, ImageRegion, MmuRegisters, MmuWindow},
};

const PAGE: u32 = 0x1_0000;

/// An address of the window.
const fn at(address: u32) -> Address<Image> {
    Address::new(address)
}

const fn bytes(count: u32) -> Offset {
    Offset::new(count)
}

/// The image that the window's base shows from `start` of the flash on.
const fn image_at(start: u32) -> FlashImage {
    FlashImage {
        start: Address::new(start),
    }
}

/// [`mmu::map`] of plain numbers.
fn map<R, const ENTRIES: usize, const PAGE_BITS: u32>(
    table: &mut R,
    virtual_start: u32,
    physical: u32,
    len: u32,
) -> Result<mmu::MappedRange, BootFailure>
where
    R: MmuRegisters<ENTRIES, PAGE_BITS>,
{
    mmu::map(table, at(virtual_start), Address::new(physical), bytes(len))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    Read(usize),
    Write(usize, u32),
}

/// An MMU table of `ENTRIES` entries whose window starts at `BASE` and
/// whose memory has as many pages as `PAGE_BITS` bits name: it logs every
/// selector use; `drop_writes` drops each write.
struct Table<M, const BASE: u32, const ENTRIES: usize, const PAGE_BITS: u32> {
    memory: core::marker::PhantomData<M>,
    entries: Vec<Entry<PAGE_BITS>>,
    log: Vec<Op>,
    drop_writes: bool,
}

type Psram = Table<mmu::Psram, 0x5000_0000, 1024, 10>;
type Flash = Table<mmu::Flash, 0x4000_0000, 1024, 11>;

/// The entry that maps page `PAGE`.
const fn page<const PAGE: u32, const PAGE_BITS: u32>() -> Entry<PAGE_BITS> {
    Entry::Page(U32::constant::<PAGE>())
}

impl<M, const BASE: u32, const ENTRIES: usize, const PAGE_BITS: u32>
    Table<M, BASE, ENTRIES, PAGE_BITS>
{
    fn new() -> Self {
        Self {
            memory: core::marker::PhantomData,
            entries: std::vec![Entry::Free; ENTRIES],
            log: Vec::new(),
            drop_writes: false,
        }
    }

    fn writes(&self) -> usize {
        self.log
            .iter()
            .filter(|op| matches!(op, Op::Write(..)))
            .count()
    }
}

impl<M, const BASE: u32, const ENTRIES: usize, const PAGE_BITS: u32>
    MmuRegisters<ENTRIES, PAGE_BITS> for Table<M, BASE, ENTRIES, PAGE_BITS>
{
    type Memory = M;
    const WINDOW: MmuWindow<ENTRIES, PAGE_BITS> = match MmuWindow::new(at(BASE), bytes(PAGE)) {
        Some(window) => window,
        None => panic!("the test's window"),
    };
    fn read_entry(&mut self, index: Index<ENTRIES>) -> Entry<PAGE_BITS> {
        self.log.push(Op::Read(index.get()));
        self.entries[index.get()]
    }
    fn write_entry(&mut self, index: Index<ENTRIES>, page: U32<PAGE_BITS>) {
        self.log.push(Op::Write(index.get(), page.get()));
        if !self.drop_writes {
            self.entries[index.get()] = Entry::Page(page);
        }
    }
}

#[test]
fn a_range_maps_entry_by_entry_each_read_back() {
    let mut table = Psram::new();
    let mapped = map(&mut table, 0x5000_0000, 0, 0x3_0000).expect("mapped");
    assert_eq!(mapped.len, bytes(0x3_0000));
    // Every entry is checked free first, then written and read back.
    assert_eq!(
        &table.log[3..],
        &[
            Op::Write(0, 0),
            Op::Read(0),
            Op::Write(1, 1),
            Op::Read(1),
            Op::Write(2, 2),
            Op::Read(2),
        ]
    );
}

#[test]
fn an_entry_mapping_another_page_refuses_the_range_unwritten() {
    let mut table = Psram::new();
    table.entries[2] = page::<9, _>();
    assert_eq!(
        map(&mut table, 0x5000_0000, 0, 0x3_0000),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );
    assert_eq!(table.writes(), 0);
}

#[test]
fn an_entry_already_mapping_the_same_page_is_kept() {
    let mut table = Psram::new();
    table.entries[1] = page::<1, _>();
    let _mapped = map(&mut table, 0x5000_0000, 0, 0x3_0000).expect("mapped");
    assert_eq!(table.writes(), 3);
}

#[test]
fn misaligned_out_of_window_or_too_far_ranges_are_refused_unwritten() {
    let mut table = Psram::new();
    for (virtual_start, physical, len, failure) in [
        (0x5000_0000, 0, 0x8000, MmuFailure::Misaligned),
        (0x5000_0000, 0x8000, 0x1_0000, MmuFailure::Misaligned),
        (0x5000_8000, 0, 0x1_0000, MmuFailure::Misaligned),
        (0x5000_0000, 0, 0, MmuFailure::Misaligned),
        (0x53ff_0000, 0, 0x2_0000, MmuFailure::OutsideWindow),
        (
            0x5000_0000,
            1023 * 0x1_0000,
            0x2_0000,
            MmuFailure::PhysicalRange,
        ),
    ] {
        assert_eq!(
            map(&mut table, virtual_start, physical, len),
            Err(BootFailure::Mmu(failure)),
            "{virtual_start:#x} {physical:#x} {len:#x}"
        );
    }
    assert!(table.log.is_empty(), "no selector was read or written");
}

#[test]
fn an_entry_that_does_not_read_back_stops_the_mapping() {
    let mut table = Psram::new();
    table.drop_writes = true;
    assert_eq!(
        map(&mut table, 0x5000_0000, 0, 0x2_0000),
        Err(BootFailure::Mmu(MmuFailure::Readback))
    );
    assert_eq!(table.writes(), 1);
}

#[test]
fn a_valid_entry_that_maps_no_page_of_the_table_refuses_the_range_unwritten() {
    let mut table = Psram::new();
    table.entries[1] = Entry::Foreign;
    assert_eq!(
        map(&mut table, 0x5000_0000, 0, 0x3_0000),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );
    assert_eq!(table.writes(), 0);
}

#[test]
fn a_window_whose_shape_no_table_can_have_is_none() {
    for (base, page_bytes) in [
        // No page, a page that is no power of two.
        (0x5000_0000, 0),
        (0, 3),
        // A base inside a page.
        (0x5000_8000, PAGE),
    ] {
        assert_eq!(
            MmuWindow::<1024, 10>::new(at(base), bytes(page_bytes)),
            None,
            "{base:#x} {page_bytes:#x}"
        );
    }
    // No entry.
    assert_eq!(MmuWindow::<0, 10>::new(at(0x5000_0000), bytes(PAGE)), None);
    // The window's second page starts past the last address.
    assert_eq!(MmuWindow::<2, 10>::new(at(0xffff_0000), bytes(PAGE)), None);
}

#[test]
fn a_window_up_to_the_last_address_maps_its_page_and_refuses_the_next() {
    type Last = Table<mmu::Psram, 0xffff_0000, 1, 10>;
    let mut table = Last::new();
    assert_eq!(
        map(&mut table, 0xffff_0000, 0, 2 * PAGE),
        Err(BootFailure::Mmu(MmuFailure::OutsideWindow))
    );
    assert!(table.log.is_empty(), "no selector was read or written");
    let mapped = map(&mut table, 0xffff_0000, 0, PAGE).expect("mapped");
    assert_eq!(mapped.len, bytes(PAGE));
    assert_eq!(table.log, [Op::Read(0), Op::Write(0, 0), Op::Read(0)]);
}

#[test]
fn an_address_is_its_page_s_entry_and_the_offset_in_it() {
    let window = Psram::WINDOW;
    assert_eq!(
        window.locate(at(0x5003_0124)),
        Some((Index::constant::<3>(), bytes(0x124)))
    );
    assert_eq!(
        window.locate(at(0x53ff_ffff)),
        Some((Index::constant::<1023>(), bytes(0xffff)))
    );
    assert_eq!(window.locate(at(0x4fff_ffff)), None);
    assert_eq!(window.locate(at(0x5400_0000)), None);
}

#[test]
fn an_image_shows_its_offset_plus_the_distance_from_the_window_s_base() {
    let image = image_at(0x1_0000);
    assert_eq!(
        image.physical(Flash::WINDOW, at(0x4000_0000)),
        Ok(Address::new(0x1_0000))
    );
    assert_eq!(
        image.physical(Flash::WINDOW, at(0x4004_0020)),
        Ok(Address::new(0x5_0020))
    );
    assert_eq!(
        image.physical(Flash::WINDOW, at(0x3fff_ffff)),
        Err(MmuFailure::OutsideWindow)
    );
    assert_eq!(
        image.physical(Flash::WINDOW, at(0x4400_0000)),
        Err(MmuFailure::OutsideWindow)
    );
    let far = image_at(u32::MAX - 0xf);
    assert_eq!(
        far.physical(Flash::WINDOW, at(0x4000_0010)),
        Err(MmuFailure::PhysicalRange)
    );
}

#[test]
fn an_image_maps_every_page_its_span_touches_at_its_offset() {
    let mut table = Flash::new();
    let image = image_at(0x1_0000);
    // A span from inside page 0 to inside page 4 of the window.
    let mapped = image
        .map(&mut table, at(0x4000_0020), at(0x4004_0021))
        .unwrap();
    assert_eq!(mapped.range().virtual_start, at(0x4000_0000));
    assert_eq!(mapped.range().len, bytes(0x5_0000));
    assert_eq!(
        table.entries[..5],
        [
            page::<1, _>(),
            page::<2, _>(),
            page::<3, _>(),
            page::<4, _>(),
            page::<5, _>(),
        ]
    );
    assert_eq!(
        table.entries[5],
        Entry::Free,
        "the page past the span stays unmapped"
    );
    assert_eq!(table.writes(), 5);
}

#[test]
fn an_image_keeps_the_loader_s_equal_entries_and_refuses_another_page() {
    let image = image_at(0x1_0000);
    let mut table = Flash::new();
    table.entries[0] = page::<1, _>();
    table.entries[1] = page::<2, _>();
    assert_eq!(
        image
            .map(&mut table, at(0x4000_0020), at(0x4001_ffff))
            .map(|m| m.range().len),
        Ok(bytes(0x2_0000))
    );
    let mut table = Flash::new();
    table.entries[1] = page::<7, _>();
    assert_eq!(
        image.map(&mut table, at(0x4000_0020), at(0x4001_ffff)),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );
    assert_eq!(table.writes(), 0, "a refused span writes nothing");
}

#[test]
fn an_image_refuses_an_empty_reversed_or_outside_span_unwritten() {
    let image = image_at(0x1_0000);
    let mut table = Flash::new();
    for (start, end, failure) in [
        (0x4001_0000, 0x4001_0000, MmuFailure::Misaligned),
        (0x4002_0000, 0x4001_0000, MmuFailure::Misaligned),
        (0x3fff_0000, 0x4000_0010, MmuFailure::OutsideWindow),
        (0x43ff_0000, 0x4400_0010, MmuFailure::OutsideWindow),
        (0x4000_0000, u32::MAX, MmuFailure::OutsideWindow),
    ] {
        assert_eq!(
            image.map(&mut table, at(start), at(end)),
            Err(BootFailure::Mmu(failure)),
            "{start:#x}..{end:#x}"
        );
    }
    assert_eq!(table.writes(), 0);
}

#[test]
fn a_reader_takes_a_region_inside_the_mapped_span_with_its_flash_address() {
    let mut table = Flash::new();
    let image = image_at(0x1_0000);
    // Pages 1 and 2 of the window: 0x4001_0000..0x4003_0000.
    let mapped = image
        .map(&mut table, at(0x4001_0020), at(0x4002_0021))
        .unwrap();
    assert_eq!(
        mapped.region(at(0x4001_0000), bytes(0x2_0000)),
        Ok(ImageRegion {
            virtual_start: at(0x4001_0000),
            physical_start: Address::new(0x2_0000),
            bytes: bytes(0x2_0000),
        })
    );
    assert_eq!(
        mapped
            .region(at(0x4002_0010), bytes(0x10))
            .map(|r| r.physical_start),
        Ok(Address::new(0x3_0010))
    );
    for (start, count) in [
        // Below the span, though inside the window.
        (0x4000_fffc, 0x8),
        // Past the span's end by one byte.
        (0x4002_0000, 0x1_0001),
        // Past the last address.
        (0x4001_0000, u32::MAX),
    ] {
        assert_eq!(
            mapped.region(at(start), bytes(count)),
            Err(MmuFailure::Unmapped),
            "{start:#x}+{count:#x}"
        );
    }
}
