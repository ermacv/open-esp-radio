//! The pair's stated difference and its cases.

use oer_portable_machine_model::{Access, Width};

use super::*;

fn step(offset: u32, direction: Direction) -> Step {
    Step::Access(Access {
        region: words::REGION,
        offset: Offset::new(offset),
        width: Width::Word,
        direction,
        value: 7,
    })
}

/// Two reads of the color's word side by side go, and nothing else of it: a
/// single read, a third and a write stay.
#[test]
fn the_color_s_two_reads_alone_are_left_out() {
    let other = step(0xd60, Direction::Write);
    let read = step(0x020, Direction::Read);
    let write = step(0x020, Direction::Write);
    assert_eq!(expected(&[other, read, read, other]), [other, other]);
    assert_eq!(expected(&[other, read, other]), [other, read, other]);
    assert_eq!(expected(&[read, read, read]), [read]);
    assert_eq!(expected(&[write, write]), [write, write]);
}

/// Each case has a program of ours, and HE's two differ in the vendor's stack
/// alone.
#[test]
fn every_case_has_its_program() {
    for case in CASES {
        program(case).expect("the case's values fit their fields");
    }
    assert_eq!(
        program(Case::He { unwritten: 0 }),
        program(Case::He { unwritten: 0xff })
    );
    assert_eq!((PAIR.stack)(Case::Ht), Unwritten::Refused);
}
