use super::IntegerOp::{self, *};
use super::ShiftAddScale;

/// Every operation, each once: the match fails to build for an operation
/// added without its place here, and the place is the operation's row in
/// [`EVERY`].
const fn place(op: IntegerOp) -> usize {
    match op {
        Add => 0,
        Sub => 1,
        And => 2,
        Or => 3,
        Xor => 4,
        Shl => 5,
        Shr => 6,
        Sar => 7,
        Lt => 8,
        Ltu => 9,
        Mul => 10,
        Mulh => 11,
        Mulhsu => 12,
        Mulhu => 13,
        Div => 14,
        Divu => 15,
        Rem => 16,
        Remu => 17,
        ShiftAdd(ShiftAddScale::One) => 18,
        ShiftAdd(ShiftAddScale::Two) => 19,
        ShiftAdd(ShiftAddScale::Three) => 20,
        AndNot => 21,
        OrNot => 22,
        XorNot => 23,
        Min => 24,
        Minu => 25,
        Max => 26,
        Maxu => 27,
        RotateLeft => 28,
        RotateRight => 29,
        CountLeadingZeros => 30,
        CountTrailingZeros => 31,
        PopCount => 32,
        SignExtendByte => 33,
        SignExtendHalf => 34,
        OrCombineBytes => 35,
        ByteReverse => 36,
        BitSet => 37,
        BitClear => 38,
        BitInvert => 39,
        BitExtract => 40,
    }
}

const EVERY: usize = 41;

const MAX: u32 = u32::MAX;
const MIN: u32 = 0x8000_0000;

/// `(op, a, b, result)`: each operation at the edges of its definition,
/// the result the ISA's, written as a number.
///
/// SOURCE: the unprivileged ISA: the RV32I integer computational
/// instructions (shifts by the low five bits of the right operand); M, its
/// table of division by zero (quotient all ones, remainder the dividend) and
/// of the overflowing signed division (quotient the dividend, remainder
/// zero); Zba, Zbb and Zbs (rotations and bit indices by the low five bits,
/// the unary forms ignoring the right operand).
const ROWS: &[(IntegerOp, u32, u32, u32)] = &[
    (Add, MAX, 1, 0),
    (Add, 0x7fff_ffff, 1, MIN),
    (Sub, 0, 1, MAX),
    (Sub, MIN, 1, 0x7fff_ffff),
    (And, 0xf0f0_f0f0, 0xff00_ff00, 0xf000_f000),
    (Or, 0xf0f0_f0f0, 0x0f0f_0000, 0xffff_f0f0),
    (Xor, MAX, 0x0f0f_0f0f, 0xf0f0_f0f0),
    (Shl, 1, 31, MIN),
    (Shl, 1, 32, 1),
    (Shl, 3, 33, 6),
    (Shr, MIN, 31, 1),
    (Shr, MIN, 32, MIN),
    (Sar, MIN, 31, MAX),
    (Sar, MIN, 4, 0xf800_0000),
    (Sar, 0x4000_0000, 30, 1),
    (Lt, MIN, 0, 1),
    (Lt, 0, MIN, 0),
    (Lt, 5, 5, 0),
    (Ltu, 0, MAX, 1),
    (Ltu, MIN, 0, 0),
    (Mul, MIN, 2, 0),
    (Mul, MAX, MAX, 1),
    (Mulh, MIN, MIN, 0x4000_0000),
    (Mulh, MAX, MAX, 0),
    (Mulh, MAX, 1, MAX),
    (Mulhsu, MAX, MAX, MAX),
    (Mulhsu, MIN, 2, MAX),
    (Mulhsu, 1, MAX, 0),
    (Mulhu, MAX, MAX, 0xffff_fffe),
    (Mulhu, MIN, 2, 1),
    (Div, 7, 0, MAX),
    (Div, MIN, MAX, MIN),
    (Div, 0xffff_fff9, 2, 0xffff_fffd),
    (Divu, 7, 0, MAX),
    (Divu, MAX, 2, 0x7fff_ffff),
    (Rem, 7, 0, 7),
    (Rem, MIN, MAX, 0),
    (Rem, 0xffff_fff9, 2, MAX),
    (Remu, 7, 0, 7),
    (Remu, MAX, 2, 1),
    (ShiftAdd(ShiftAddScale::One), MIN, 1, 1),
    (ShiftAdd(ShiftAddScale::One), 3, 4, 10),
    (ShiftAdd(ShiftAddScale::Two), 0x4000_0000, 0, 0),
    (ShiftAdd(ShiftAddScale::Two), 3, 4, 16),
    (ShiftAdd(ShiftAddScale::Three), 1, 2, 10),
    (ShiftAdd(ShiftAddScale::Three), 0x2000_0000, MAX, MAX),
    (AndNot, MAX, 0x0000_ffff, 0xffff_0000),
    (OrNot, 0, 0x0000_ffff, 0xffff_0000),
    (XorNot, 0xf0, 0x0f, 0xffff_ff00),
    (Min, MAX, 1, MAX),
    (Min, 0x7fff_ffff, MIN, MIN),
    (Minu, MAX, 1, 1),
    (Minu, 0, MAX, 0),
    (Max, MAX, 1, 1),
    (Max, MIN, 0x7fff_ffff, 0x7fff_ffff),
    (Maxu, MAX, 1, MAX),
    (Maxu, 0, MIN, MIN),
    (RotateLeft, 0x8000_0001, 1, 3),
    (RotateLeft, 0x1234_5678, 32, 0x1234_5678),
    (RotateRight, 1, 33, MIN),
    (RotateRight, 3, 1, 0x8000_0001),
    (CountLeadingZeros, 0, 0, 32),
    (CountLeadingZeros, 1, MAX, 31),
    (CountLeadingZeros, MAX, 0, 0),
    (CountTrailingZeros, 0, 0, 32),
    (CountTrailingZeros, MIN, 0, 31),
    (PopCount, 0, MAX, 0),
    (PopCount, MAX, 0, 32),
    (SignExtendByte, 0x80, 0, 0xffff_ff80),
    (SignExtendByte, 0x1234_567f, 0, 0x7f),
    (SignExtendHalf, 0x8000, 0, 0xffff_8000),
    (SignExtendHalf, 0xffff_7fff, 0, 0x7fff),
    (OrCombineBytes, 0x0100_8000, 0, 0xff00_ff00),
    (OrCombineBytes, 0, MAX, 0),
    (ByteReverse, 0x1234_5678, 0, 0x7856_3412),
    (BitSet, 0, 31, MIN),
    (BitSet, 0, 32, 1),
    (BitClear, MAX, 32, 0xffff_fffe),
    (BitClear, MIN, 31, 0),
    (BitInvert, MIN, 31, 0),
    (BitInvert, 0, 63, MIN),
    (BitExtract, MIN, 31, 1),
    (BitExtract, MIN, 63, 1),
    (BitExtract, 1, 32, 1),
    (BitExtract, 2, 0, 0),
];

#[test]
fn every_operation_gives_the_isa_s_result_at_its_edges() {
    let mut seen = [false; EVERY];
    for &(op, a, b, result) in ROWS {
        assert_eq!(op.evaluate(a, b), result, "{op:?} {a:#x} {b:#x}");
        seen[place(op)] = true;
    }
    let missing: Vec<usize> = (0..EVERY).filter(|&i| !seen[i]).collect();
    assert_eq!(missing, [0_usize; 0], "operations without a row");
}

#[test]
fn every_operation_has_its_record_name_and_is_read_back_by_it() {
    use serde::Deserialize;
    use serde::de::{IntoDeserializer, value::Error};
    // Every operation once: `place` names each, so `ALL` misses none.
    let mut places: Vec<usize> = super::ALL.iter().map(|&op| place(op)).collect();
    places.sort_unstable();
    assert_eq!(places, (0..EVERY).collect::<Vec<_>>());
    for op in super::ALL {
        let read = IntegerOp::deserialize(op.name().into_deserializer());
        assert_eq!(read, Ok::<_, Error>(op), "{}", op.name());
    }
    let unknown =
        IntegerOp::deserialize(IntoDeserializer::<Error>::into_deserializer("shift-add4"));
    assert!(unknown.is_err());
    assert_eq!(ShiftAdd(ShiftAddScale::Two).name(), "shift-add2");
}
