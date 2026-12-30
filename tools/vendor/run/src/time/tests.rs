use super::*;
use crate::blocks::{Border, Kind};
use oer_analysis_journal_run::planes::{Mark, view};
use oer_portable_machine_model::{Asked, Direction, Entry, RawAccess, Region, RunDuration, Width};

/// The region of `bytes` bytes from `base`, named `name`: a test's region
/// ends inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: u32) -> Region {
    match Region::new(
        name,
        oer_portable_values_address_space::Address::new(base),
        oer_portable_values_address_space::Offset::new(bytes),
    ) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

const STATUS: Region = region("status", 0x6000_0000, 0x10);

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(
        RawAccess {
            region: STATUS,
            offset: oer_portable_values_address_space::Offset::new(4),
            width: Width::Word,
            direction: Direction::Write,
            value,
        }
        .recorded(),
    )
}

fn hold(micros: u64) -> Entry<Mark> {
    Entry::Asked(Asked::Hold(RunDuration::from_micros(micros)))
}

fn block(ours: std::ops::Range<usize>, vendor: std::ops::Range<usize>) -> Block {
    Block {
        procedures: Vec::new(),
        ours,
        vendor,
        kind: Kind::Other,
        border: Border::NotFound,
    }
}

/// What each parting asked, by its places: (ours after, the vendor's
/// after, our holds, the vendor's holds).
fn partings(compared: &Compared) -> Vec<(usize, usize, usize, usize)> {
    compared
        .partings
        .iter()
        .map(|one| {
            (
                one.ours_after,
                one.vendor_after,
                one.ours.len(),
                one.vendor.len(),
            )
        })
        .collect()
}

#[test]
fn without_blocks_every_place_is_compared_and_each_that_differs_parts() {
    let ours = view(&[hold(1), write(1), hold(2), write(2), hold(3)]);
    let vendor = view(&[hold(1), write(1), hold(5), write(2)]);
    let compared = compare((&ours, &vendor), 2, &[]);
    assert_eq!(compared.compared, 3);
    // After the first write the holds differ; after the last ours holds
    // and the vendor does not.
    assert_eq!(partings(&compared), [(1, 1, 1, 1), (2, 2, 1, 0)]);
    assert!(compared.in_blocks.is_empty());
}

#[test]
fn past_a_block_each_place_is_compared_with_its_counterpart_by_the_shared_accesses() {
    // Ours: a, X, b, c. The vendor's: a, Y, Z, b, c: one block, ours
    // access 1, the vendor's 1 and 2. After b each side holds 4 µs: the
    // place after our access 3 is the vendor's after its 4.
    let ours = view(&[write(1), write(10), write(2), hold(4), write(3)]);
    let vendor = view(&[write(1), write(20), write(21), write(2), hold(4), write(3)]);
    let blocks = [block(1..2, 1..3)];
    let compared = compare((&ours, &vendor), 4, &blocks);
    assert_eq!(compared.compared, 1);
    assert!(compared.partings.is_empty(), "{compared:?}");
    // The same holds a place apart part: ours after b, the vendor's
    // after c.
    let vendor = view(&[write(1), write(20), write(21), write(2), write(3), hold(4)]);
    let compared = compare((&ours, &vendor), 4, &blocks);
    assert_eq!(partings(&compared), [(3, 4, 1, 0), (4, 5, 0, 1)]);
}

#[test]
fn a_block_owns_its_places_borders_included_and_counts_them() {
    // The block is our access 1 and the vendor's 1 and 2; ours holds
    // after a (its border) and after X (its last), the vendor between
    // Y and Z: in the block, not compared.
    let ours = view(&[write(1), hold(1), write(10), hold(2), write(2)]);
    let vendor = view(&[write(1), write(20), hold(9), write(21), write(2)]);
    let compared = compare((&ours, &vendor), 3, &[block(1..2, 1..3)]);
    assert_eq!(compared.compared, 0);
    assert!(compared.partings.is_empty());
    assert_eq!(
        compared.in_blocks,
        [InBlock {
            number: 1,
            ours: 2,
            vendor: 1
        }]
    );
}

#[test]
fn the_run_s_ends_are_compared_where_no_block_borders_them() {
    let ours = view(&[hold(1), write(1), write(2), hold(2)]);
    let vendor = view(&[hold(3), write(1), write(2), hold(2)]);
    let compared = compare((&ours, &vendor), 2, &[]);
    assert_eq!(compared.compared, 2);
    assert_eq!(partings(&compared), [(0, 0, 1, 1)]);
    // A block of ours alone at the end owns the place after our last
    // access, and the vendor's after its last.
    let ours = view(&[write(1), write(2), hold(2)]);
    let vendor = view(&[write(1), hold(7)]);
    let compared = compare((&ours, &vendor), 2, &[block(1..2, 1..1)]);
    assert!(compared.partings.is_empty());
    assert_eq!(
        compared.in_blocks,
        [InBlock {
            number: 1,
            ours: 1,
            vendor: 1
        }]
    );
}
