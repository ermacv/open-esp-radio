use oer_analysis_riscv_decode::Extension;

use super::*;

/// The stack of the tests, and the words by which their functions are made.
const BOTTOM_AT: u32 = 0x2f01_0000;
const TOP_AT: u32 = 0x2f01_1000;
const NOP: u32 = 0x0000_0013;
const CALL: u32 = 0x0000_00ef;
const RET: u32 = 0x0000_8067;
/// `addi sp, sp, -64`, `sw ra, 60(sp)`.
const TAKE_64: u32 = 0xfc01_0113;
const RA_AT_60: u32 = 0x0211_2e23;
/// `cm.push {ra, s0}, -16` behind a `c.nop`, which fills the word.
const PUSH_16: u32 = 0xb852_0001;
/// `lui t0, 1`, `sub sp, sp, t0`.
const T0_IS_4096: u32 = 0x0000_12b7;
const TAKE_T0: u32 = 0x4051_0133;
/// The way out of an entry: `lw t0, 76(sp)`, `csrw mepc, t0`, `lw ra, 0(sp)`, `addi sp, sp, 96`,
/// `mret`.
const WAY_OUT: [u32; 5] = [
    0x04c1_2283,
    0x3412_9073,
    0x0001_2083,
    0x0601_0113,
    0x3020_0073,
];

fn at(address: u32) -> Address<Image> {
    Address::new(address)
}

/// An image of the functions `named`, each 256 octets behind the other.
fn image(named: &[(&str, &[u32])]) -> Functions {
    let start = |index: usize| 0x5000_0000 + u32::try_from(index).unwrap() * 0x100;
    Functions {
        label: "runtime",
        functions: named
            .iter()
            .enumerate()
            .map(|(index, (name, code))| Function {
                start: at(start(index)),
                size: oer_portable_values_address_space::Offset::new(
                    u32::try_from(code.len() * 4).unwrap(),
                ),
                name: (*name).to_owned(),
            })
            .collect(),
        instructions: Some(Instructions {
            set: Extension::C
                .set()
                .union(Extension::Zcmp.set())
                .union(Extension::Zicsr.set()),
            stretches: named
                .iter()
                .enumerate()
                .map(|(index, (_, code))| {
                    let octets = code.iter().flat_map(|word| word.to_le_bytes()).collect();
                    (at(start(index)), octets)
                })
                .collect(),
            stacks: vec![[at(BOTTOM_AT), at(TOP_AT)]],
        }),
    }
}

/// A leaf, a caller by `sw`, one by `cm.push`, one of a large frame, the entry and the way out.
pub(crate) fn program() -> Functions {
    image(&[
        ("leaf", &[NOP, NOP, RET]),
        ("stores", &[TAKE_64, RA_AT_60, CALL, NOP, RET]),
        ("pushes", &[PUSH_16, CALL, NOP, RET]),
        ("large", &[T0_IS_4096, TAKE_T0, RA_AT_60, CALL, NOP]),
        ("_runtime_isr_h0_l17", &[NOP, CALL, NOP]),
        ("_runtime_isr_exit", &WAY_OUT),
        ("task", &[NOP, NOP]),
        ("__oer_interrupt_h0_l43", &[NOP, CALL]),
        ("gives-up", &[NOP, CALL]),
    ])
}

/// The return address of the call that is the `word`th of the function `index`.
const fn behind(index: u32, word: u32) -> u32 {
    0x5000_0000 + index * 0x100 + word * 4 + 4
}

const TASK: u32 = 0x5000_0604;
/// The stack of a leaf called by `stores`, by `pushes`, by the entry, which found the task.
const SP: u32 = TOP_AT - 96 - 16 - 64;
const WHOLE: [(u32, u32); 3] = [
    (60, behind(2, 1)),
    // `ra` is the last of two that lie from the old `sp` down.
    (64 + 8, behind(4, 1)),
    (64 + 16 + 76, TASK),
];

fn kept(places: &[(u32, u32)]) -> Vec<Kept> {
    let kept = places.iter().map(|(above, address)| Kept {
        above: Offset::new(*above),
        address: at(*address),
    });
    kept.collect()
}

fn trapped(mepc: u32, sp: u32) -> Trapped {
    Trapped {
        mepc: at(mepc),
        ra: at(behind(1, 2)),
        sp: at(sp),
    }
}

/// `mepc`, `ra` and `sp` of an exception in the leaf, whose stack is [`whole`].
pub(crate) const REGISTERS: [u32; 3] = [0x5000_0004, behind(1, 2), SP];

/// The addresses of a whole chain as a chip says them, and the words between `sp` and each.
pub(crate) fn whole() -> (Vec<[u8; 4]>, Vec<[u8; 2]>) {
    let word = |above: u32| u16::try_from(above / 4).unwrap().to_le_bytes();
    WHOLE
        .iter()
        .map(|(above, address)| (address.to_le_bytes(), word(*above)))
        .unzip()
}

#[test]
fn a_chain_is_told_to_the_interrupt_s_entry_and_the_older_addresses_are_counted() {
    let mut places = WHOLE.to_vec();
    places.extend([(0, behind(1, 2)), (32, behind(3, 3))]);
    let program = program();
    let chain = program
        .chain(trapped(0x5000_0004, SP), &kept(&places), 40)
        .unwrap();
    assert_eq!(
        chain,
        Chain {
            steps: vec![
                Step::Called(at(behind(1, 2))),
                Step::Called(at(behind(2, 1))),
                Step::Called(at(behind(4, 1))),
                Step::Interrupted(at(TASK)),
            ],
            end: End::Whole,
            older: 2,
        }
    );
    assert_eq!(
        program.told(&chain),
        [
            "called from 0x5000010c: runtime stores+0xc",
            "called from 0x50000208: runtime pushes+0x8",
            "called from 0x50000408: runtime _runtime_isr_h0_l17+0x8",
            "interrupted 0x50000604: runtime task+0x4",
            "the chain is whole; 2 addresses are of older calls",
        ]
    );
}

/// An interrupt inside another one: the leaf that it found returns by the `ra` of its entry's
/// frame.
#[test]
fn an_interrupted_leaf_returns_by_what_the_entry_kept() {
    let mut places = vec![(0, behind(1, 2)), (76, 0x5000_0004)];
    places.extend(WHOLE.map(|(above, address)| (96 + above, address)));
    let chain = program()
        .chain(trapped(0x5000_0404, SP - 96), &kept(&places), 40)
        .unwrap();
    assert_eq!(chain.end, End::Whole);
    assert_eq!(
        chain.steps[..2],
        [
            Step::Interrupted(at(0x5000_0004)),
            Step::Called(at(behind(1, 2))),
        ]
    );
    assert_eq!((chain.steps.len(), chain.older), (5, 0));
}

/// What calls a function that never returns keeps no return address. A line's handler has one
/// caller all the same.
#[test]
fn a_handler_without_a_way_back_was_called_by_its_entry() {
    let program = program();
    let by = |caller| {
        let mut trapped = trapped(0x5000_0004, TOP_AT - 96);
        trapped.ra = at(behind(caller, 1));
        program.chain(trapped, &kept(&[(76, TASK)]), 40).unwrap()
    };
    assert_eq!(
        by(7),
        Chain {
            steps: vec![Step::Called(at(behind(7, 1))), Step::Interrupted(at(TASK)),],
            end: End::Whole,
            older: 0,
        }
    );
    let cut = by(8);
    assert_eq!((cut.steps.len(), cut.end), (1, End::NoReturn));
}

#[test]
fn a_frame_is_read_from_the_instructions_before_the_address() {
    let program = program();
    let frame = |index: u32, word: u32| {
        let start = at(0x5000_0000 + index * 0x100);
        let instructions = program.instructions.as_ref().unwrap();
        let frame = instructions.frame(start, at(start.get() + word * 4))?;
        Some((frame.size.get(), frame.saved.map(Offset::get)))
    };
    assert_eq!(frame(0, 2), Some((0, None)));
    // Before its first instruction, between the two, behind both and behind its call.
    assert_eq!(frame(1, 0), Some((0, None)));
    assert_eq!(frame(1, 1), Some((64, None)));
    assert_eq!(frame(1, 2), Some((64, Some(4))));
    assert_eq!(frame(1, 4), Some((64, Some(4))));
    assert_eq!(frame(2, 1), Some((16, Some(8))));
    assert_eq!(frame(3, 4), Some((4096, Some(4096 - 60))));
}

#[test]
fn a_chain_that_is_cut_says_where() {
    let program = program();
    let end = |mepc, places: &[(u32, u32)], most| {
        let chain = program
            .chain(trapped(mepc, SP), &kept(places), most)
            .unwrap();
        (chain.steps.len(), chain.end)
    };
    let leaf = 0x5000_0004;
    assert_eq!(end(0x4000_0000, &WHOLE, 40), (0, End::NoFunction));
    let missing = [WHOLE[0], WHOLE[2]];
    assert_eq!(end(leaf, &missing, 40), (2, End::Missing));
    // The chip keeps no more: what lies above its last is not known.
    assert_eq!(end(leaf, &WHOLE[..2], 2), (3, End::NotKept));
    assert_eq!(end(leaf, &WHOLE[..2], 40), (3, End::Missing));
    let wrong = [(60, 0x4000_0000)];
    assert_eq!(end(leaf, &wrong, 40), (2, End::NoFunction));
}

/// A stack that is no interrupt's, or an image whose instructions are not at hand, tells nothing.
#[test]
fn without_its_stack_or_its_instructions_there_is_no_chain() {
    let mut program = program();
    let leaf = |sp| trapped(0x5000_0004, sp);
    assert_eq!(program.chain(leaf(TOP_AT), &[], 40), None);
    assert_eq!(program.chain(leaf(BOTTOM_AT - 4), &[], 40), None);
    program.instructions = None;
    assert_eq!(program.chain(leaf(SP), &kept(&WHOLE), 40), None);
}
