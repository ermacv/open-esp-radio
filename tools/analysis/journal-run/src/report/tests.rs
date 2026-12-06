//! The printer on views made by hand.

use super::*;
use crate::planes::{Mark, view};
use oer_tools_test_journal::{Entry, Region};

const STATUS: Region = Region::new("status", 0x6000_0000, 0x10);
const CODE: u32 = 0x4000_0100;

/// Names one function, at CODE.
fn one_function(pc: u32) -> Option<&'static str> {
    (pc == CODE).then_some("vendor_fn")
}

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset: 4,
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

#[test]
fn a_function_the_rom_does_not_name_is_its_address() {
    let first = view(&[write(1), write(2)]);
    let second = view(&[write(1), write(3)]);
    let mut out = String::new();
    let verdict = planes(
        &mut out,
        Side {
            label: "ours",
            view: &first,
        },
        Side {
            label: "vendor",
            view: &second,
        },
        &[(0, 0x4000_0200)],
        &one_function,
    );
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("in 0x40000200"), "{out}");
}
