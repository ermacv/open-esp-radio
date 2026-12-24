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

/// The eleven steps of the arming go when they stand together in their order; with
/// one missing or two exchanged each of them stays.
#[test]
fn an_arming_is_left_out_whole_or_not_at_all() {
    let other = step(0xd60, Direction::Write);
    let armed: Vec<Step> = ARMED
        .iter()
        .map(|(offset, direction)| step(offset.get(), *direction))
        .collect();
    let around = |steps: &[Step]| {
        let mut all = vec![other];
        all.extend(steps);
        all.push(other);
        all
    };
    assert_eq!(expected(&around(&armed)), [other, other]);
    let short = around(&armed[..10]);
    assert_eq!(expected(&short), short);
    let mut exchanged = armed;
    exchanged.swap(4, 5);
    let exchanged = around(&exchanged);
    assert_eq!(expected(&exchanged), exchanged);
}

/// An RTS asked for by the word's first store is taken out from there on, in what
/// is read back too, and nothing else of the word; one that a later store asks for
/// stays, and so does the bit in the read before.
#[test]
fn an_rts_is_taken_out_from_the_word_s_first_store_on() {
    let word = |direction, value| {
        let Step::Access(access) = step(PROTECTION.get(), direction) else {
            panic!("an access");
        };
        Step::Access(Access { value, ..access })
    };
    let (read, write) = (Direction::Read, Direction::Write);
    let rts = SOFTWARE_RTS;
    assert_eq!(
        expected(&[
            word(read, rts | 1),
            word(write, rts | 1),
            word(read, rts | 1),
            word(write, rts | 2),
        ]),
        [
            word(read, rts | 1),
            word(write, 1),
            word(read, 1),
            word(write, 2),
        ]
    );
    let later = [word(write, 1), word(write, rts | 1)];
    assert_eq!(expected(&later), later);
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
