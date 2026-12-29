//! The pair's stated difference and its cases.

use oer_portable_machine_model::{RawAccess, Width};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

fn step(offset: u32, direction: Direction) -> Step {
    Step::Access(RawAccess {
        region: regions::wifi_mac::REGION,
        offset: Offset::new(offset),
        width: Width::Word,
        direction,
        value: 7,
    })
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
        Step::Access(RawAccess { value, ..access })
    };
    let (read, write) = (Direction::Read, Direction::Write);
    let rts = SOFTWARE_RTS;
    assert_eq!(
        expected(
            Case::HtUnderRts,
            &[
                word(read, rts | 1),
                word(write, rts | 1),
                word(read, rts | 1),
                word(write, rts | 2),
            ]
        ),
        [
            word(read, rts | 1),
            word(write, 1),
            word(read, 1),
            word(write, 2),
        ]
    );
    let later = [word(write, 1), word(write, rts | 1)];
    assert_eq!(expected(Case::HtUnderRts, &later), later);
}

/// A beacon's words go from voice's queue to the same words of queue four, both groups of them; a
/// word of another queue, the one before the group and a shared one stay where they are.
#[test]
fn a_beacon_s_words_are_queue_four_s() {
    let at = |offsets: &[u32]| -> Vec<Step> {
        offsets
            .iter()
            .map(|offset| step(*offset, Direction::Write))
            .collect()
    };
    // The first and the last word of each group of queue zero's, and what lies around them.
    let voices = at(&[
        0xd64, 0xd70, 0x14d8, 0x1550, 0xd60, 0xd74, 0x14d4, 0x1554, 0x020,
    ]);
    let fours = at(&[
        0xd24, 0xd30, 0x12e8, 0x1360, 0xd60, 0xd74, 0x14d4, 0x1554, 0x020,
    ]);
    assert_eq!(expected_of(Case::Beacon, &voices), fours);
    assert_eq!(expected_of(Case::NonHt(Answer::None), &voices), voices);
}

/// Each case has a program of ours, and HE's two differ in the vendor's stack
/// alone.
#[test]
fn every_case_has_its_program() {
    for case in CASES.into_iter().chain([Case::Beacon]) {
        program(case).expect("the case's values fit their fields");
    }
    assert_eq!(
        program(Case::He { unwritten: 0 }),
        program(Case::He { unwritten: 0xff })
    );
    assert_eq!((PAIR.stack)(Case::Ht), Unwritten::Refused);
}
