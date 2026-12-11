//! What the extensions share: the integer operations an instruction
//! computes (the base's, M's and the three bit-manipulation parts'), and
//! their one arithmetic, which every reader evaluates.
//!
//! SOURCE: the unprivileged ISA, "RV32I Base Integer Instruction Set"
//! (integer computational instructions), "M Extension for Integer
//! Multiplication and Division" (the division-by-zero and overflow results
//! of its table), and "B Extension for Bit Manipulation" (Zba, Zbb, Zbs).
use oer_portable_bounded::bits::{U8, U16, U32};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The shift of the left operand of a Zba shift-and-add, `shNadd`:
/// `(left << N) + right`.
///
/// SOURCE: RISC-V Bit-Manipulation ISA-extensions, Zba: `sh1add`, `sh2add`
/// and `sh3add` shift `rs1` left by 1, 2 and 3 bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ShiftAddScale {
    One,
    Two,
    Three,
}

impl ShiftAddScale {
    /// The bits the left operand is shifted by.
    pub const fn bits(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Three => 3,
        }
    }
}

/// An integer operation over two words. A unary operation ignores its
/// right operand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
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
    ShiftAdd(ShiftAddScale),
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
            ShiftAdd(scale) => a.wrapping_shl(u32::from(scale.bits())).wrapping_add(b),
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

/// Every operation, each once, for reading a name back.
pub(crate) const ALL: [IntegerOp; 41] = [
    IntegerOp::Add,
    IntegerOp::Sub,
    IntegerOp::And,
    IntegerOp::Or,
    IntegerOp::Xor,
    IntegerOp::Shl,
    IntegerOp::Shr,
    IntegerOp::Sar,
    IntegerOp::Lt,
    IntegerOp::Ltu,
    IntegerOp::Mul,
    IntegerOp::Mulh,
    IntegerOp::Mulhsu,
    IntegerOp::Mulhu,
    IntegerOp::Div,
    IntegerOp::Divu,
    IntegerOp::Rem,
    IntegerOp::Remu,
    IntegerOp::ShiftAdd(ShiftAddScale::One),
    IntegerOp::ShiftAdd(ShiftAddScale::Two),
    IntegerOp::ShiftAdd(ShiftAddScale::Three),
    IntegerOp::AndNot,
    IntegerOp::OrNot,
    IntegerOp::XorNot,
    IntegerOp::Min,
    IntegerOp::Minu,
    IntegerOp::Max,
    IntegerOp::Maxu,
    IntegerOp::RotateLeft,
    IntegerOp::RotateRight,
    IntegerOp::CountLeadingZeros,
    IntegerOp::CountTrailingZeros,
    IntegerOp::PopCount,
    IntegerOp::SignExtendByte,
    IntegerOp::SignExtendHalf,
    IntegerOp::OrCombineBytes,
    IntegerOp::ByteReverse,
    IntegerOp::BitSet,
    IntegerOp::BitClear,
    IntegerOp::BitInvert,
    IntegerOp::BitExtract,
];

impl IntegerOp {
    /// Its name in a record, as records have written it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Shl => "shl",
            Self::Shr => "shr",
            Self::Sar => "sar",
            Self::Lt => "lt",
            Self::Ltu => "ltu",
            Self::Mul => "mul",
            Self::Mulh => "mulh",
            Self::Mulhsu => "mulhsu",
            Self::Mulhu => "mulhu",
            Self::Div => "div",
            Self::Divu => "divu",
            Self::Rem => "rem",
            Self::Remu => "remu",
            Self::ShiftAdd(scale) => match scale {
                ShiftAddScale::One => "shift-add1",
                ShiftAddScale::Two => "shift-add2",
                ShiftAddScale::Three => "shift-add3",
            },
            Self::AndNot => "and-not",
            Self::OrNot => "or-not",
            Self::XorNot => "xor-not",
            Self::Min => "min",
            Self::Minu => "minu",
            Self::Max => "max",
            Self::Maxu => "maxu",
            Self::RotateLeft => "rotate-left",
            Self::RotateRight => "rotate-right",
            Self::CountLeadingZeros => "count-leading-zeros",
            Self::CountTrailingZeros => "count-trailing-zeros",
            Self::PopCount => "pop-count",
            Self::SignExtendByte => "sign-extend-byte",
            Self::SignExtendHalf => "sign-extend-half",
            Self::OrCombineBytes => "or-combine-bytes",
            Self::ByteReverse => "byte-reverse",
            Self::BitSet => "bit-set",
            Self::BitClear => "bit-clear",
            Self::BitInvert => "bit-invert",
            Self::BitExtract => "bit-extract",
        }
    }
}

impl Serialize for IntegerOp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for IntegerOp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(Named)
    }
}

/// Reads an operation by its record name.
struct Named;

impl serde::de::Visitor<'_> for Named {
    type Value = IntegerOp;

    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("an integer operation's name")
    }

    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<IntegerOp, E> {
        ALL.into_iter()
            .find(|op| op.name() == name)
            .ok_or_else(|| E::unknown_variant(name, &[]))
    }
}

#[cfg(test)]
mod tests;
