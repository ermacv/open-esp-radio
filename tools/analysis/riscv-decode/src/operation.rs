//! What the extensions share: the integer operations an instruction
//! computes (the base's, M's and the three bit-manipulation parts'), and
//! their one arithmetic, which every reader evaluates.
//!
//! SOURCE: the unprivileged ISA, "RV32I Base Integer Instruction Set"
//! (integer computational instructions), "M Extension for Integer
//! Multiplication and Division" (the division-by-zero and overflow results
//! of its table), and "B Extension for Bit Manipulation" (Zba, Zbb, Zbs).
use oer_portable_bounded::bits::{U8, U16, U32};
use serde::{Deserialize, Serialize};

/// An integer operation over two words. A unary operation ignores its
/// right operand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntegerOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Lt,
    Ltu,
    Mul,
    Mulh,
    Mulhsu,
    Mulhu,
    Div,
    Divu,
    Rem,
    Remu,
    /// Zba `shNadd`: the left operand shifted by N, plus the right.
    ShiftAdd1,
    ShiftAdd2,
    ShiftAdd3,
    /// Zbb logic with an inverted right operand.
    AndNot,
    OrNot,
    XorNot,
    Min,
    Minu,
    Max,
    Maxu,
    RotateLeft,
    RotateRight,
    /// Zbb unary operations; the right operand is ignored.
    CountLeadingZeros,
    CountTrailingZeros,
    PopCount,
    SignExtendByte,
    SignExtendHalf,
    OrCombineBytes,
    ByteReverse,
    /// Zbs single-bit operations on the bit the right operand indexes.
    BitSet,
    BitClear,
    BitInvert,
    BitExtract,
}

/// The high word of a 64-bit product.
const fn high(product: u64) -> u32 {
    U32::<32>::field_u64::<32>(product).get()
}

impl IntegerOp {
    /// The shift of the left operand of a Zba shift-and-add, `shNadd`:
    /// `(left << N) + right`. None for every other operation.
    ///
    /// SOURCE: RISC-V Bit-Manipulation ISA-extensions, Zba: `sh1add`,
    /// `sh2add` and `sh3add` shift `rs1` left by 1, 2 and 3 bits.
    pub const fn shift_add_scale(self) -> Option<u32> {
        match self {
            Self::ShiftAdd1 => Some(1),
            Self::ShiftAdd2 => Some(2),
            Self::ShiftAdd3 => Some(3),
            _ => None,
        }
    }

    /// The RV32 result of this operation on two words.
    pub fn evaluate(self, a: u32, b: u32) -> u32 {
        use IntegerOp::*;
        let (sa, sb) = (a.cast_signed(), b.cast_signed());
        // A shift amount, an index of a bit or a rotation is the low five
        // bits of the right operand.
        let amount = b & 31;
        let bit = 1_u32.wrapping_shl(amount);
        match self {
            Add => a.wrapping_add(b),
            Sub => a.wrapping_sub(b),
            And => a & b,
            Or => a | b,
            Xor => a ^ b,
            Shl => a.wrapping_shl(amount),
            Shr => a.wrapping_shr(amount),
            Sar => sa.wrapping_shr(amount).cast_unsigned(),
            Lt => u32::from(sa < sb),
            Ltu => u32::from(a < b),
            Mul => a.wrapping_mul(b),
            Mulh => high(i64::from(sa).wrapping_mul(i64::from(sb)).cast_unsigned()),
            Mulhsu => high(i64::from(sa).wrapping_mul(i64::from(b)).cast_unsigned()),
            Mulhu => high(u64::from(a).wrapping_mul(u64::from(b))),
            // Division by zero gives all ones; the overflowing signed
            // division gives the dividend (the M extension's table).
            Div => match sa.checked_div(sb) {
                Some(quotient) => quotient.cast_unsigned(),
                None if b == 0 => u32::MAX,
                None => a,
            },
            Divu => a.checked_div(b).unwrap_or(u32::MAX),
            // The remainder by zero is the dividend; of the overflowing
            // division, zero.
            Rem => match sa.checked_rem(sb) {
                Some(remainder) => remainder.cast_unsigned(),
                None if b == 0 => a,
                None => 0,
            },
            Remu => a.checked_rem(b).unwrap_or(a),
            ShiftAdd1 | ShiftAdd2 | ShiftAdd3 => self
                .shift_add_scale()
                .map_or(a, |scale| a.wrapping_shl(scale))
                .wrapping_add(b),
            AndNot => a & !b,
            OrNot => a | !b,
            XorNot => !(a ^ b),
            Min if sa < sb => a,
            Min => b,
            Minu if a < b => a,
            Minu => b,
            Max if sa > sb => a,
            Max => b,
            Maxu if a > b => a,
            Maxu => b,
            RotateLeft => a.rotate_left(amount),
            RotateRight => a.rotate_right(amount),
            CountLeadingZeros => a.leading_zeros(),
            CountTrailingZeros => a.trailing_zeros(),
            PopCount => a.count_ones(),
            SignExtendByte => {
                i32::from(U8::<8>::field_u32::<0>(a).get().cast_signed()).cast_unsigned()
            }
            SignExtendHalf => {
                i32::from(U16::<16>::field_u32::<0>(a).get().cast_signed()).cast_unsigned()
            }
            OrCombineBytes => {
                let [b0, b1, b2, b3] = a.to_le_bytes();
                let or = |byte: u8| if byte == 0 { 0 } else { 0xff };
                u32::from_le_bytes([or(b0), or(b1), or(b2), or(b3)])
            }
            ByteReverse => a.swap_bytes(),
            BitSet => a | bit,
            BitClear => a & !bit,
            BitInvert => a ^ bit,
            BitExtract => a.wrapping_shr(amount) & 1,
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod shift_add_tests {
    use super::IntegerOp;

    #[test]
    fn a_shift_add_shifts_its_left_operand_by_its_scale_and_no_other_operation_has_one() {
        for (op, scale) in [
            (IntegerOp::ShiftAdd1, 1),
            (IntegerOp::ShiftAdd2, 2),
            (IntegerOp::ShiftAdd3, 3),
        ] {
            assert_eq!(op.shift_add_scale(), Some(scale));
            assert_eq!(
                op.evaluate(0x8000_0003, 5),
                (0x8000_0003_u32 << scale).wrapping_add(5)
            );
        }
        for op in [
            IntegerOp::Add,
            IntegerOp::Shl,
            IntegerOp::Mul,
            IntegerOp::Sub,
        ] {
            assert_eq!(op.shift_add_scale(), None);
        }
    }
}
