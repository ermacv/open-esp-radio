use super::*;
use crate::blocks::{Border, Kind};
use oer_chips_esp32s31_hal::regions;
use oer_tools_test_journal::{Region, Width};

const BUS: Region = regions::i2c_ana_mst::REGION;
const SENSOR: Region = regions::lp_tsens::REGION;

fn access(region: Region, direction: Direction, value: u32) -> Access {
    Access {
        region,
        offset: 0,
        width: Width::Word,
        direction,
        value,
    }
}

/// One side's temperature read as the journal holds it: the DAC's read
/// command, the DAC read back as `found`, the code 0 and the write of
/// `written`, at entries 10 to 13.
fn side(found: u32, written: u32) -> Vec<Item> {
    vec![
        (10, access(BUS, Direction::Write, 0x0400_0669)),
        (11, access(BUS, Direction::Read, 0x0000_0669 | found << 16)),
        (12, access(SENSOR, Direction::Read, 0x0040_0000)),
        (
            13,
            access(BUS, Direction::Write, 0x0500_0669 | written << 16),
        ),
    ]
}

/// The block of the two writes, the last access of each side.
fn block() -> Block {
    Block {
        procedures: Vec::new(),
        ours: 3..4,
        vendor: 3..4,
        kind: Kind::Values(1),
        border: Border::NotFound,
    }
}

fn explains(ours: &[Item], vendor: &[Item], after: usize) -> Option<Vec<(usize, usize)>> {
    explained(&block(), (ours, vendor), (ours, vendor), after)
}

#[test]
fn each_side_s_selection_from_its_own_range_is_derived() {
    // Ours found DAC 15 and wrote 11, the vendor found 11 and wrote 10:
    // the code 0 selects both.
    let (ours, vendor) = (side(15, 11), side(11, 10));
    assert_eq!(explains(&ours, &vendor, 2), Some(vec![(13, 13)]));
}

#[test]
fn a_dac_other_than_the_selection_parts() {
    let ours = side(15, 11);
    assert_eq!(explains(&ours, &side(11, 12), 2), None, "the vendor's DAC");
    assert_eq!(explains(&side(15, 12), &side(11, 10), 2), None, "ours");
    // The same DAC from the same range is the same access, not a pair.
    assert_eq!(explains(&ours, &side(15, 11), 2), None);
    // A difference in the data outside the DAC's field (bit 7 of the
    // byte written, the field being bits 3..0) is no derivation.
    let mut vendor = side(11, 10);
    vendor[3].1.value |= 0x80 << 16;
    assert_eq!(explains(&ours, &vendor, 2), None);
}

#[test]
fn before_the_departure_s_mark_nothing_is_derived() {
    let (ours, vendor) = (side(15, 11), side(11, 10));
    assert_eq!(explains(&ours, &vendor, 13), None);
    assert_eq!(explains(&ours, &vendor, 20), None);
}

#[test]
fn a_code_the_sides_read_otherwise_parts() {
    let ours = side(15, 11);
    let mut vendor = side(11, 10);
    vendor[2].1.value = 0x0040_0001;
    assert_eq!(explains(&ours, &vendor, 2), None);
}

#[test]
fn a_dac_read_back_is_derived_where_each_side_reads_what_it_wrote() {
    // After the writes, each side reads its own DAC back.
    let read_back = |found, written| {
        let mut accesses = side(found, written);
        accesses.push((
            14,
            access(BUS, Direction::Read, 0x0000_0669 | written << 16),
        ));
        accesses
    };
    let (ours, vendor) = (read_back(15, 11), read_back(11, 10));
    let block = Block {
        ours: 4..5,
        vendor: 4..5,
        ..block()
    };
    assert_eq!(
        explained(&block, (&ours, &vendor), (&ours, &vendor), 2),
        Some(vec![(14, 14)])
    );
    // A side that reads a DAC it did not write parts, either side.
    let mut vendor = read_back(11, 10);
    vendor[4].1.value = 0x0000_0669 | 12 << 16;
    assert_eq!(
        explained(&block, (&ours, &vendor), (&ours, &vendor), 2),
        None
    );
    let mut ours = read_back(15, 11);
    ours[4].1.value = 0x0000_0669 | 12 << 16;
    let vendor = read_back(11, 10);
    assert_eq!(
        explained(&block, (&ours, &vendor), (&ours, &vendor), 2),
        None
    );
}
