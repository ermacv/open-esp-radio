use super::*;
use oer_portable_machine_model::{Region, Width};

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

const BLOCK: Region = region("fe", 0x2010_0000, 0x100);

fn write(offset: u32, value: u32) -> RawAccess {
    RawAccess {
        region: BLOCK,
        offset: oer_portable_values_address_space::Offset::new(offset),
        width: Width::Word,
        direction: Direction::Write,
        value,
    }
}

/// `accesses` as a record's items, each at its own entry.
fn record(accesses: &[RawAccess]) -> Vec<Item> {
    accesses
        .iter()
        .copied()
        .enumerate()
        .map(|(at, access)| (oer_portable_machine_model::EntryIndex::new(at), access))
        .collect()
}

/// A vendor's items `accesses` with a call marked before each index of
/// `starts`: the record's entries are the accesses, the marks between
/// them, and the calls are numbered by their index.
fn marked(
    accesses: &[RawAccess],
    starts: &[usize],
) -> (
    Vec<Item>,
    Vec<(oer_portable_machine_model::EntryIndex, Address<Image>)>,
) {
    let mut items = Vec::new();
    let mut calls = Vec::new();
    let mut entry = 0_usize;
    for (index, access) in accesses.iter().enumerate() {
        if starts.contains(&index) {
            calls.push((
                oer_portable_machine_model::EntryIndex::new(entry),
                Address::new(u32::try_from(index).unwrap()),
            ));
            entry = entry.checked_add(1).unwrap();
        }
        items.push((oer_portable_machine_model::EntryIndex::new(entry), *access));
        entry = entry.checked_add(1).unwrap();
    }
    (items, calls)
}

#[test]
fn the_same_records_have_no_block() {
    let accesses = [write(0, 1), write(4, 2), write(8, 3)];
    let (vendor, calls) = marked(&accesses, &[1]);
    assert!(blocks(&record(&accesses), &vendor, &calls).is_empty());
}

#[test]
fn each_procedure_s_parting_is_its_own_block_past_the_first() {
    // Three procedures: the first differs in a value, the second is the
    // same, the third has one access of ours more.
    let vendor_accesses = [
        write(0, 1),
        write(4, 2),
        write(8, 3),
        write(0x10, 4),
        write(0x14, 5),
        write(0x18, 6),
        write(0x20, 7),
        write(0x24, 8),
    ];
    let ours = record(&[
        write(0, 1),
        write(4, 9),
        write(8, 3),
        write(0x10, 4),
        write(0x14, 5),
        write(0x18, 6),
        write(0x20, 7),
        write(0x30, 0),
        write(0x24, 8),
    ]);
    let (vendor, calls) = marked(&vendor_accesses, &[3, 6]);
    let found = blocks(&ours, &vendor, &calls);
    assert_eq!(
        found,
        [
            Block {
                procedures: vec![None],
                ours: 1..2,
                vendor: 1..2,
                kind: Kind::Values(1),
                border: Border::Opening,
            },
            Block {
                procedures: vec![Some(Address::new(6))],
                ours: 7..8,
                vendor: 7..7,
                kind: Kind::OursOnly,
                border: Border::NotFound,
            },
        ]
    );
}

#[test]
fn a_procedure_whose_opening_ours_lacks_joins_the_block_before_it() {
    // The vendor's second procedure is missing from ours: its border is
    // not ours, and the block runs on to the third's opening.
    let vendor_accesses = [write(0, 1), write(4, 2), write(8, 3), write(0x10, 4)];
    let ours = record(&[write(0, 1), write(0x10, 4)]);
    let (vendor, calls) = marked(&vendor_accesses, &[1, 3]);
    assert_eq!(
        blocks(&ours, &vendor, &calls),
        [Block {
            procedures: vec![Some(Address::new(1))],
            ours: 1..1,
            vendor: 1..3,
            kind: Kind::VendorOnly,
            border: Border::Opening,
        }]
    );
}

#[test]
fn a_run_the_vendor_s_record_repeats_is_no_opening() {
    // The vendor's second procedure begins with a run of `OPENING` writes
    // that its first procedure also makes: its opening is that run and the
    // write after it, which ours makes after a write of its own.
    let run: Vec<RawAccess> = (0..OPENING)
        .map(|at| {
            write(
                0x80_u32
                    .checked_add(u32::try_from(at).unwrap().checked_mul(4).unwrap())
                    .unwrap(),
                u32::try_from(at).unwrap(),
            )
        })
        .collect();
    let mut vendor_accesses = vec![write(0, 1)];
    vendor_accesses.extend(&run);
    vendor_accesses.extend(&run);
    vendor_accesses.push(write(0x10, 2));
    let mut our_accesses = vec![write(0, 9)];
    our_accesses.extend(&run);
    our_accesses.push(write(0x20, 3));
    our_accesses.extend(&run);
    our_accesses.push(write(0x10, 2));
    let (vendor, calls) = marked(&vendor_accesses, &[1 + OPENING]);
    let found = blocks(&record(&our_accesses), &vendor, &calls);
    let first = 0..2 + OPENING;
    assert_eq!(
        found,
        [Block {
            procedures: vec![None],
            ours: first,
            vendor: 0..1 + OPENING,
            kind: Kind::Other,
            border: Border::Opening,
        }]
    );
}

#[test]
fn the_border_is_the_opening_ours_holds_first() {
    // Ours makes the vendor's third procedure before its second: the
    // third's opening, held first, is the border, and the second is in
    // the block; ours ends with what the vendor does not make after it.
    let vendor_accesses = [write(0, 1), write(4, 2), write(8, 3)];
    let ours = record(&[write(0, 9), write(8, 3), write(4, 2), write(8, 3)]);
    let (vendor, calls) = marked(&vendor_accesses, &[1, 2]);
    assert_eq!(
        blocks(&ours, &vendor, &calls),
        [
            Block {
                procedures: vec![None, Some(Address::new(1))],
                ours: 0..1,
                vendor: 0..2,
                kind: Kind::Other,
                border: Border::Opening,
            },
            Block {
                procedures: vec![Some(Address::new(2))],
                ours: 2..4,
                vendor: 3..3,
                kind: Kind::OursOnly,
                border: Border::NotFound,
            },
        ]
    );
}

#[test]
fn without_marks_one_block_runs_from_the_first_parting_to_the_last() {
    let vendor = record(&[write(0, 1), write(4, 2), write(8, 3), write(0xc, 4)]);
    let ours = record(&[write(0, 1), write(8, 3), write(4, 2), write(0xc, 4)]);
    assert_eq!(
        blocks(&ours, &vendor, &[]),
        [Block {
            procedures: vec![None],
            ours: 1..3,
            vendor: 1..3,
            kind: Kind::Order,
            border: Border::NotFound,
        }]
    );
}

#[test]
fn other_accesses_are_their_own_kind() {
    let vendor = record(&[write(0, 1), write(4, 2)]);
    let ours = record(&[write(0, 1), write(8, 2), write(0xc, 2)]);
    assert_eq!(blocks(&ours, &vendor, &[])[0].kind, Kind::Other);
}

#[test]
fn the_writes_plane_holds_the_writes_and_a_call_cuts_at_its_entry() {
    let read = RawAccess {
        direction: Direction::Read,
        ..write(0, 7)
    };
    let view = [
        Viewed {
            at: oer_portable_machine_model::EntryIndex::new(0),
            entry: Planed::Access(read),
            samples: 0,
        },
        Viewed {
            at: oer_portable_machine_model::EntryIndex::new(2),
            entry: Planed::Access(write(4, 1)),
            samples: 0,
        },
    ];
    assert_eq!(super::items(&view, Plane::Accesses).len(), 2);
    assert_eq!(
        super::items(&view, Plane::Writes),
        [(oer_portable_machine_model::EntryIndex::new(2), write(4, 1))]
    );
    assert_eq!(
        calls(&[
            Entry::Access(read.recorded()),
            Entry::Mark(Mark::Called(Address::new(0x40))),
            Entry::Access(write(4, 1).recorded())
        ]),
        [(
            oer_portable_machine_model::EntryIndex::new(1),
            Address::new(0x40)
        )]
    );
}
