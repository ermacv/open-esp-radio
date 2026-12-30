//! The printer on views made by hand.

use super::*;
use crate::planes::{Mark, view};
use oer_portable_machine_model::{Asked, Entry, EntryIndex, Region, RunDuration};
use oer_portable_values_address_space::Offset;

/// The region of `bytes` bytes from `base`, named `name`: a test's region
/// ends inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: u32) -> Region {
    match Region::new(name, Address::new(base), Offset::new(bytes)) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

const STATUS: Region = region("status", 0x6000_0000, 0x10);
const CODE: Address<Image> = Address::new(0x4000_0100);
const OTHER: Address<Image> = Address::new(0x4000_0200);

/// Names two functions, at CODE and at OTHER.
fn two_functions(pc: Address<Image>) -> Option<&'static str> {
    if pc == CODE {
        Some("one_fn")
    } else if pc == OTHER {
        Some("other_fn")
    } else {
        None
    }
}

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(
        RawAccess {
            region: STATUS,
            offset: Offset::new(4),
            width: Width::Word,
            direction: Direction::Write,
            value,
        }
        .recorded(),
    )
}

fn printed(first: Side<'_>, second: Side<'_>) -> (Verdict, String) {
    let mut out = String::new();
    let verdict = access_plane(&mut out, first, second, &two_functions);
    (verdict, out)
}

#[test]
fn a_function_no_name_is_given_for_is_its_address() {
    let first = view(&[write(1), write(2)]);
    let second = view(&[write(1), write(3)]);
    let (verdict, out) = printed(
        Side {
            label: "first",
            view: &first,
            functions: None,
        },
        Side {
            label: "second",
            view: &second,
            functions: Some(&[(EntryIndex::new(0), Address::new(0x4000_0300))]),
        },
    );
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("in 0x40000300"), "{out}");
}

#[test]
fn two_views_that_part_are_printed_each_under_its_own_label() {
    // The first: a write, a hold of 1 µs, a write of 2, a write of 4.
    let first = view(&[
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(2),
        write(4),
    ]);
    // The second: the same first write, a hold of 3 µs, then a write of 5.
    let second = view(&[
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(3))),
        write(5),
    ]);
    let (verdict, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: None,
        },
        Side {
            label: "bb",
            view: &second,
            functions: Some(&[(EntryIndex::new(0), CODE), (EntryIndex::new(2), OTHER)]),
        },
    );
    assert_eq!(verdict, Verdict::Differs);
    assert_eq!(
        out,
        "  accesses differ at 1 (a 3 entries, bb 2)\n\
         \x20          a      write word status+0x004 = 0x00000002\n\
         \x20          bb     write word status+0x004 = 0x00000005   in other_fn\n\
         \x20          a around it:\n\
         \x20            #0       write word status+0x004 = 0x00000001\n\
         \x20            #1       hold 1 µs\n\
         \x20            #2       write word status+0x004 = 0x00000002\n\
         \x20            #3       write word status+0x004 = 0x00000004\n\
         \x20          bb around it:\n\
         \x20            #0       write word status+0x004 = 0x00000001   in one_fn\n\
         \x20            #1       hold 3 µs   in one_fn\n\
         \x20            #2       write word status+0x004 = 0x00000005   in other_fn\n"
    );
}

#[test]
fn each_side_that_knows_its_functions_places_its_entries_in_them() {
    let first = view(&[write(1), write(2)]);
    let second = view(&[write(1), write(3)]);
    let (_, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: Some(&[(EntryIndex::new(0), OTHER)]),
        },
        Side {
            label: "b",
            view: &second,
            functions: None,
        },
    );
    assert!(
        out.contains("           a      write word status+0x004 = 0x00000002   in other_fn\n"),
        "{out}"
    );
    assert!(
        out.contains("           b      write word status+0x004 = 0x00000003\n"),
        "{out}"
    );
}

#[test]
fn the_same_views_are_same_and_print_no_side() {
    let first = view(&[
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(2),
    ]);
    let (verdict, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: None,
        },
        Side {
            label: "b",
            view: &first,
            functions: Some(&[(EntryIndex::new(0), CODE)]),
        },
    );
    assert_eq!(verdict, Verdict::Same);
    assert_eq!(out, "  accesses same (2 entries)\n");
}

#[test]
fn both_sides_place_their_entries_in_their_own_functions_in_the_sides_order() {
    let first = view(&[
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(2),
    ]);
    let second = view(&[
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(3))),
        write(5),
        write(6),
    ]);
    // The parting's entry of each side begins a function of its own, and
    // the second side's next entry begins another.
    let (verdict, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: Some(&[(EntryIndex::new(0), CODE), (EntryIndex::new(2), OTHER)]),
        },
        Side {
            label: "bb",
            view: &second,
            functions: Some(&[
                (EntryIndex::new(0), OTHER),
                (EntryIndex::new(2), CODE),
                (EntryIndex::new(3), OTHER),
            ]),
        },
    );
    assert_eq!(verdict, Verdict::Differs);
    assert_eq!(
        out,
        "  accesses differ at 1 (a 2 entries, bb 3)\n\
         \x20          a      write word status+0x004 = 0x00000002   in other_fn\n\
         \x20          bb     write word status+0x004 = 0x00000005   in one_fn\n\
         \x20          a around it:\n\
         \x20            #0       write word status+0x004 = 0x00000001   in one_fn\n\
         \x20            #1       hold 1 µs   in one_fn\n\
         \x20            #2       write word status+0x004 = 0x00000002   in other_fn\n\
         \x20          bb around it:\n\
         \x20            #0       write word status+0x004 = 0x00000001   in other_fn\n\
         \x20            #1       hold 3 µs   in other_fn\n\
         \x20            #2       write word status+0x004 = 0x00000005   in one_fn\n\
         \x20            #3       write word status+0x004 = 0x00000006   in other_fn\n"
    );
}

#[test]
fn a_side_that_ended_at_the_parting_is_in_no_function() {
    let first = view(&[write(1), write(2)]);
    let second = view(&[write(1)]);
    let (_, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: None,
        },
        Side {
            label: "bb",
            view: &second,
            functions: Some(&[(EntryIndex::new(0), CODE)]),
        },
    );
    assert!(out.contains("\n           bb     (ended)\n"), "{out}");
}

#[test]
fn each_side_prints_the_accesses_around_the_parting_and_no_further() {
    // Ten writes alike, then the eleventh parts: each side prints its
    // accesses 8 to 14 (AROUND before and after access 11) and the hold
    // between them, by their record entries.
    let alike: Vec<Entry<Mark>> = (0..11).map(write).collect();
    let mut first = alike.clone();
    first.extend([
        write(100),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        write(101),
    ]);
    first.extend((102..110).map(write));
    let mut second = alike;
    second.extend((200..210).map(write));
    let (first, second) = (view(&first), view(&second));
    let (_, out) = printed(
        Side {
            label: "a",
            view: &first,
            functions: None,
        },
        Side {
            label: "b",
            view: &second,
            functions: None,
        },
    );
    let around = |label: &str| -> Vec<&str> {
        out.lines()
            .skip_while(|line| line.trim() != format!("{label} around it:"))
            .skip(1)
            .take_while(|line| line.trim_start().starts_with('#'))
            .collect()
    };
    let a = around("a");
    assert_eq!(a.len(), 8, "{out}");
    assert!(
        a[0].contains("#8 ") && a[0].ends_with("0x00000008"),
        "{out}"
    );
    assert!(a[3].ends_with("0x00000064"), "{out}");
    assert!(a[4].contains("hold 2 µs"), "{out}");
    assert!(
        a[7].contains("#15 ") && a[7].ends_with("0x00000067"),
        "{out}"
    );
    let b = around("b");
    assert_eq!(b.len(), 7, "{out}");
    assert!(b[0].contains("#8 ") && b[6].contains("#14 "), "{out}");
}
