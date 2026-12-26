//! The float operations that are modelled, against words worked out by hand, and what of them is
//! refused by its name.

use super::{A0, CODE, DATA, NoBus, RET, RUNS, SENTINEL, at, encode, memory, returned, stopped};
use crate::{
    Bus, Called, End, F, FRM, FReg, Loaded, Machine, Registers, Repeat, Rounding, Runs, Stop,
    Stored, Width,
};
use oer_portable_values_address_space::{Address, Image, Offset};

const FLOATS: Runs = RUNS.with(F);

const F0: FReg = FReg::constant::<0>();
const F1: FReg = FReg::constant::<1>();
const F2: FReg = FReg::constant::<2>();

/// The rounding field: to nearest, ties to even; and the one that asks `frm`.
const RNE: u32 = 0;
const DYNAMIC: u32 = 7;

/// `f2` and `f1` its sources and `f0` its destination, or `a0` where it is an integer's.
const fn operation(funct7: u32, funct3: u32, sources: (u32, u32), dest: u32) -> u32 {
    let (left, right) = sources;
    (funct7 << 25) | (right << 20) | (left << 15) | (funct3 << 12) | (dest << 7) | 0x53
}
const fn fcvt_s_w(rounding: u32) -> u32 {
    operation(0x68, rounding, (10, 0), 0)
}
const fn fsub(rounding: u32) -> u32 {
    operation(0x04, rounding, (1, 2), 0)
}
const fn fdiv(rounding: u32) -> u32 {
    operation(0x0c, rounding, (1, 2), 0)
}
const FLT: u32 = operation(0x50, 1, (1, 2), 10);

/// A bus with `frm` alone.
struct Frm(u32);

impl Bus for Frm {
    fn load(&mut self, _: Address<Image>, _: Width, _: Address<Image>, _: Repeat) -> Loaded {
        Loaded::NotMine
    }
    fn store(&mut self, _: Address<Image>, _: Width, _: u32, _: Address<Image>) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, _: Address<Image>, _: &mut Registers) -> Called {
        Called::NotTaken
    }
    fn read_csr(&mut self, csr: u16, _: Address<Image>) -> Option<u32> {
        (csr == FRM).then_some(self.0)
    }
}

/// `word` run with `a0`, `f1` and `f2` as given, and a return behind it.
fn run(word: u32, a0: u32, (f1, f2): (u32, u32), bus: &mut impl Bus) -> End {
    let mut code = word.to_le_bytes().to_vec();
    code.extend(encode(&[RET]));
    let mut machine =
        Machine::new(memory(code, vec![0; 16]), at(CODE), at(SENTINEL), FLOATS).unwrap();
    machine.registers_mut().set(A0, a0);
    machine.registers_mut().set_float(F1, f1);
    machine.registers_mut().set_float(F2, f2);
    machine.run(bus, 10)
}

const ONE: u32 = 0x3f80_0000;
const TWO: u32 = 0x4000_0000;
const THREE: u32 = 0x4040_0000;
const NAN: u32 = 0x7fc0_0000;

#[test]
fn a_signed_word_becomes_the_nearest_float_and_a_tie_the_even_one() {
    for (from, word) in [
        (0, 0),
        (1, ONE),
        (-5, 0xc0a0_0000),
        (i32::MIN, 0xcf00_0000),
        // 2^24 + 1 lies between two floats, and so does 2^24 + 3: down, and up.
        (16_777_217, 0x4b80_0000),
        (16_777_219, 0x4b80_0002),
    ] {
        let end = run(fcvt_s_w(RNE), from.cast_unsigned(), (0, 0), &mut NoBus);
        assert_eq!(returned(end).get_float(F0), Some(word), "{from}");
    }
}

#[test]
fn a_difference_is_the_nearest_float_and_a_tie_the_even_one() {
    for (left, right, word) in [
        (THREE, TWO, ONE),
        (ONE, THREE, 0xc000_0000),
        // Below one the floats lie 2^-24 apart: 2^-25 less is a tie, and 3 * 2^-26 less is not.
        (ONE, 0x3300_0000, ONE),
        (ONE, 0x3340_0000, 0x3f7f_ffff),
        // An infinity less itself, and a NaN with a payload: the canonical one.
        (0x7f80_0000, 0x7f80_0000, NAN),
        (0x7fc0_1234, ONE, NAN),
    ] {
        let end = run(fsub(RNE), 0, (left, right), &mut NoBus);
        assert_eq!(
            returned(end).get_float(F0),
            Some(word),
            "{left:#x} {right:#x}"
        );
    }
}

#[test]
fn a_quotient_is_the_nearest_float() {
    for (left, right, word) in [
        (THREE, TWO, 0x3fc0_0000),
        (ONE, THREE, 0x3eaa_aaab),
        (TWO, THREE, 0x3f2a_aaab),
        (ONE, 0, 0x7f80_0000),
        (0, 0, NAN),
    ] {
        let end = run(fdiv(RNE), 0, (left, right), &mut NoBus);
        assert_eq!(
            returned(end).get_float(F0),
            Some(word),
            "{left:#x} {right:#x}"
        );
    }
}

#[test]
fn a_comparison_says_whether_the_first_is_less_and_a_nan_never_is() {
    for (left, right, less) in [
        (ONE, TWO, 1),
        (TWO, ONE, 0),
        (TWO, TWO, 0),
        (0xc000_0000, ONE, 1),
        // The two zeros are equal.
        (0x8000_0000, 0, 0),
        (NAN, ONE, 0),
        (ONE, NAN, 0),
    ] {
        let end = run(FLT, 9, (left, right), &mut NoBus);
        assert_eq!(returned(end).get(A0), Some(less), "{left:#x} {right:#x}");
    }
}

/// A word goes to memory and back as it is, a NaN's payload with it, in the long forms and in the
/// compressed ones.
#[test]
fn a_word_is_stored_and_loaded_as_it_is() {
    const SIGNALLING: u32 = 0x7f80_1234;
    // `fsw f1, 4(a0)`; `flw f0, 4(a0)`; `ret`.
    let fsw = (1 << 20) | (10 << 15) | (2 << 12) | (4 << 7) | 0x27;
    let flw = (4 << 20) | (10 << 15) | (2 << 12) | 0x07;
    let mut code: Vec<u8> = [fsw, flw]
        .iter()
        .flat_map(|word: &u32| word.to_le_bytes())
        .collect();
    code.extend(encode(&[RET]));
    let mut machine =
        Machine::new(memory(code, vec![0; 16]), at(CODE), at(SENTINEL), FLOATS).unwrap();
    machine.registers_mut().set(A0, DATA);
    machine.registers_mut().set_float(F1, SIGNALLING);
    let end = machine.run(&mut NoBus, 10);
    assert_eq!(returned(end).get_float(F0), Some(SIGNALLING));
    let left = machine.memory().read(at(DATA + 4), Offset::new(4)).unwrap();
    assert_eq!(left, SIGNALLING.to_le_bytes());
}

/// The mode is the instruction's own, or `frm`'s where it leaves it to that. None but `rne` is
/// modelled, and each other is refused by its name, whether or not the result is exact.
#[test]
fn a_rounding_that_is_not_modelled_is_refused_by_its_name() {
    let of = |word, bus: &mut Frm| run(word, 1, (THREE, TWO), bus);
    let modes = [
        (1, Rounding::TowardZero),
        (2, Rounding::Down),
        (3, Rounding::Up),
        (4, Rounding::NearestMaxMagnitude),
    ];
    for operation in [fcvt_s_w, fsub, fdiv] {
        // The field says `rne`, whatever `frm` holds.
        let _ = returned(of(operation(RNE), &mut Frm(3)));
        let _ = returned(of(operation(DYNAMIC), &mut Frm(0)));
        for (code, rounding) in modes {
            let refused = (CODE, Stop::Rounding { rounding }, 0);
            assert_eq!(stopped(of(operation(code), &mut Frm(0))), refused);
            assert_eq!(stopped(of(operation(DYNAMIC), &mut Frm(code))), refused);
        }
        assert_eq!(
            stopped(of(operation(DYNAMIC), &mut Frm(5))),
            (CODE, Stop::ReservedRounding { frm: 5 }, 0)
        );
        let nobody = run(operation(DYNAMIC), 1, (THREE, TWO), &mut NoBus);
        assert_eq!(stopped(nobody), (CODE, Stop::NoCsr { csr: FRM }, 0));
    }
}

#[test]
fn an_operation_that_is_not_modelled_is_refused_by_its_name() {
    for (word, mnemonic) in [
        (operation(0x00, RNE, (1, 2), 0), "fadd.s"),
        (operation(0x08, RNE, (1, 2), 0), "fmul.s"),
        (operation(0x60, RNE, (1, 0), 10), "fcvt.w.s"),
        (operation(0x50, 0, (1, 2), 10), "fle.s"),
        (operation(0x70, 0, (1, 0), 10), "fmv.x.w"),
    ] {
        let end = run(word, 0, (ONE, TWO), &mut Frm(0));
        assert_eq!(stopped(end), (CODE, Stop::FloatOperation { mnemonic }, 0));
    }
}

#[test]
fn a_float_register_nobody_set_stops_the_run() {
    let mut code = fsub(RNE).to_le_bytes().to_vec();
    code.extend(encode(&[RET]));
    let mut machine =
        Machine::new(memory(code, vec![0; 16]), at(CODE), at(SENTINEL), FLOATS).unwrap();
    machine.registers_mut().set_float(F1, ONE);
    assert_eq!(
        stopped(machine.run(&mut NoBus, 10)),
        (CODE, Stop::UnsetFloat { register: 2 }, 0)
    );
}
