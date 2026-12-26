use crate::tests::at;
use std::collections::BTreeSet;

use super::{End, Loop, Stretch};
use crate::Resolutions;
use crate::tests::{
    LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, Symbol, TEXT, analyze, call, executable,
};

const NOP: u32 = 0x0000_0013;

/// A branch of type B: `funct3` comparing `a0` with `zero`, at `from` to
/// `to`.
fn branch_a0(funct3: u32, from: u32, to: u32) -> u32 {
    let offset = to.wrapping_sub(from);
    let bit = |n: u32| (offset >> n) & 1;
    (bit(12) << 31)
        | (((offset >> 5) & 0x3f) << 25)
        | (10 << 15)
        | (funct3 << 12)
        | (((offset >> 1) & 0xf) << 8)
        | (bit(11) << 7)
        | 0x63
}

/// `csrrci`/`csrrsi zero, mstatus, 8`: clear or set `MIE`.
const MASK: u32 = (0x300 << 20) | (8 << 15) | (7 << 12) | 0x73;
const UNMASK: u32 = (0x300 << 20) | (8 << 15) | (6 << 12) | 0x73;

fn stretch_of(symbols: &[Symbol]) -> Stretch {
    let analysis = analyze(&executable(symbols), &[]).unwrap();
    analysis.stretch(at(TEXT), &Resolutions::new())
}

fn plain(name: &'static str, words: Vec<u32>) -> Symbol {
    Symbol {
        name,
        words,
        frame: Some(0),
    }
}

#[test]
fn a_straight_path_counts_each_instruction() {
    let stretch = stretch_of(&[plain("straight", vec![NOP, NOP, NOP, RET])]);
    assert_eq!(stretch.instructions, 4);
    assert!(!stretch.at_least());
}

#[test]
fn the_calls_of_the_longest_path_are_kept_by_their_sites_and_no_others() {
    // `outer` branches past its first call, whose way is the longer one, and
    // calls `twice`, which calls `leaf` two times.
    const TWICE: u32 = TEXT + 36;
    const LEAF: u32 = TWICE + 28;
    const OTHER: u32 = LEAF + 4;
    let stretch = stretch_of(&[
        Symbol {
            name: "outer",
            frame: Some(16),
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                branch_a0(0, TEXT + 8, TEXT + 20),
                call(TEXT + 12, TWICE),
                call(TEXT + 16, TWICE),
                call(TEXT + 20, OTHER),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
        },
        Symbol {
            name: "twice",
            frame: Some(16),
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TWICE + 8, LEAF),
                call(TWICE + 12, LEAF),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
        },
        plain("leaf", vec![RET]),
        plain("other", vec![RET]),
    ]);
    assert_eq!(
        stretch.calls.into_iter().collect::<Vec<_>>(),
        [
            (at(TEXT + 12), 1),
            (at(TEXT + 16), 1),
            (at(TEXT + 20), 1),
            // Passed in each of the two entries of `twice`.
            (at(TWICE + 8), 2),
            (at(TWICE + 12), 2),
        ]
    );
}

#[test]
fn a_branch_counts_its_longer_way() {
    // beq a0, zero to the return, past two nops.
    let stretch = stretch_of(&[plain(
        "branching",
        vec![branch_a0(0, TEXT, TEXT + 12), NOP, NOP, RET],
    )]);
    assert_eq!(stretch.instructions, 4);
    assert!(stretch.loops.is_empty());
}

#[test]
fn a_loop_is_passed_once_named_and_makes_the_count_a_lower_bound() {
    // nop; bne a0, zero back to the nop; ret.
    let stretch = stretch_of(&[plain(
        "looping",
        vec![NOP, NOP, branch_a0(1, TEXT + 8, TEXT + 4), RET],
    )]);
    assert_eq!(stretch.instructions, 4);
    assert_eq!(
        stretch.loops,
        [Loop {
            function: at(TEXT),
            head: at(TEXT + 4),
            instructions: 2,
            calls: false,
        }]
    );
    assert!(stretch.at_least());
}

#[test]
fn a_call_adds_its_callee_s_longest() {
    const LEAF: u32 = TEXT + 24;
    let stretch = stretch_of(&[
        Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, LEAF),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        plain("leaf", vec![NOP, NOP, RET]),
    ]);
    assert_eq!(stretch.instructions, 9);
    assert_eq!(stretch.functions.get(&at(LEAF)), Some(&(3, 1)));
    assert_eq!(stretch.functions.get(&at(TEXT)), Some(&(6, 1)));
}

#[test]
fn a_masked_stretch_runs_from_the_mask_across_a_call_to_the_unmask() {
    const LEAF: u32 = TEXT + 32;
    let analysis = analyze(
        &executable(&[
            Symbol {
                name: "masked",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    MASK,
                    call(TEXT + 12, LEAF),
                    UNMASK,
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            plain("leaf", vec![NOP, NOP, RET]),
        ]),
        &[],
    )
    .unwrap();
    let ends = BTreeSet::from([at(TEXT + 16)]);
    let stretch =
        analysis.stretch_from(at(TEXT), at(TEXT + 8), End::At(&ends), &Resolutions::new());
    // The mask, the call and the leaf's three: the unmask ends it.
    assert_eq!(stretch.instructions, 5);
    assert!(!stretch.at_least());
}

#[test]
fn a_start_from_which_no_path_ends_counts_nothing() {
    // nop; then a jump to itself, forever.
    let stretch = stretch_of(&[plain("forever", vec![NOP, 0x0000_006f])]);
    assert_eq!(stretch.instructions, 0);
}

#[test]
fn a_loop_s_pass_is_its_body_s_longer_branch() {
    // A loop from +4 to +20: at +4 a branch skips the three nops of the
    // long branch to the latch at +20, which goes back to +4.
    let stretch = stretch_of(&[plain(
        "branching_body",
        vec![
            NOP,
            branch_a0(0, TEXT + 4, TEXT + 20),
            NOP,
            NOP,
            NOP,
            branch_a0(1, TEXT + 20, TEXT + 4),
            RET,
        ],
    )]);
    assert_eq!(
        stretch.loops,
        [Loop {
            function: at(TEXT),
            head: at(TEXT + 4),
            instructions: 5,
            calls: false,
        }]
    );
    assert_eq!(stretch.instructions, 7);
}

#[test]
fn an_inner_loop_s_back_edge_is_no_way_through_the_outer_pass() {
    // Outer loop +4..=+16 (back from +16 to +4), inner +8..=+12 (back from
    // +12 to +8): one pass of the outer goes +4, +8, +12, +16.
    let stretch = stretch_of(&[plain(
        "nested",
        vec![
            NOP,
            NOP,
            NOP,
            branch_a0(1, TEXT + 12, TEXT + 8),
            branch_a0(1, TEXT + 16, TEXT + 4),
            RET,
        ],
    )]);
    let outer = stretch
        .loops
        .iter()
        .find(|found| found.head == at(TEXT + 4))
        .unwrap();
    assert_eq!(outer.instructions, 4);
    assert_eq!(stretch.instructions, 6);
}

#[test]
fn of_two_ways_the_one_whose_call_runs_longer_is_taken() {
    // At +0 a branch to the call at +16; falling through, two nops and the
    // return: four of its own. The call's way is three of its own and the
    // leaf's six.
    const LEAF: u32 = TEXT + 24;
    let stretch = stretch_of(&[
        plain(
            "choosing",
            vec![
                branch_a0(0, TEXT, TEXT + 16),
                NOP,
                NOP,
                RET,
                call(TEXT + 16, LEAF),
                RET,
            ],
        ),
        plain("leaf", vec![NOP, NOP, NOP, NOP, NOP, RET]),
    ]);
    assert_eq!(stretch.instructions, 9);
    assert_eq!(stretch.functions.get(&at(LEAF)), Some(&(6, 1)));
}
