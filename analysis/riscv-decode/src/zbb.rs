//! Zbb: the basic bit-manipulation forms of OP and OP-IMM.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/b-st-ext.html>,
//! "Zbb".
use crate::Extension;
use crate::integer::{Integer, text};
use crate::value::{Computation, Value};
use crate::{Extensions, Instruction, IntegerOp, Operand, Reg};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// A Zbb operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BasicOp {
    /// Logic with an inverted right operand.
    AndNot,
    OrNot,
    XorNot,
    Min,
    Minu,
    Max,
    Maxu,
    RotateLeft,
    RotateRight,
    CountLeadingZeros,
    CountTrailingZeros,
    PopCount,
    SignExtendByte,
    SignExtendHalf,
    /// `zext.h`: the left operand's low half.
    ZeroExtendHalf,
    OrCombineBytes,
    ByteReverse,
}

/// The Zbb form `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    use BasicOp::*;
    let rs2 = U8::<5>::field_u32::<20>(word).get();
    let register = Operand::Register(Reg::field::<20>(word));
    let shamt = Operand::Immediate(u32::from(rs2));
    let none = Operand::Immediate(0);
    let (op, right) = match (
        U8::<7>::field_u32::<0>(word).get(),
        U8::<7>::field_u32::<25>(word).get(),
        U8::<3>::field_u32::<12>(word).get(),
    ) {
        (0x33, 0x20, 7) => (AndNot, register),
        (0x33, 0x20, 6) => (OrNot, register),
        (0x33, 0x20, 4) => (XorNot, register),
        (0x33, 0x05, 4) => (Min, register),
        (0x33, 0x05, 5) => (Minu, register),
        (0x33, 0x05, 6) => (Max, register),
        (0x33, 0x05, 7) => (Maxu, register),
        (0x33, 0x30, 1) => (RotateLeft, register),
        (0x33, 0x30, 5) => (RotateRight, register),
        (0x33, 0x04, 4) if rs2 == 0 => (ZeroExtendHalf, none),
        (0x13, 0x30, 1) => match rs2 {
            0 => (CountLeadingZeros, none),
            1 => (CountTrailingZeros, none),
            2 => (PopCount, none),
            4 => (SignExtendByte, none),
            5 => (SignExtendHalf, none),
            _ => return None,
        },
        (0x13, 0x30, 5) => (RotateRight, shamt),
        (0x13, 0x14, 5) if rs2 == 7 => (OrCombineBytes, none),
        (0x13, 0x34, 5) if rs2 == 0x18 => (ByteReverse, none),
        _ => return None,
    };
    Some((
        Instruction::Zbb(Integer {
            op,
            dest: Reg::field::<7>(word),
            left: Reg::field::<15>(word),
            right,
        }),
        Extension::Zbb.set(),
    ))
}

impl fmt::Display for Integer<BasicOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use BasicOp::*;
        let immediate = matches!(self.right, Operand::Immediate(_));
        let (mnemonic, unary) = match self.op {
            AndNot => ("andn", false),
            OrNot => ("orn", false),
            XorNot => ("xnor", false),
            Min => ("min", false),
            Minu => ("minu", false),
            Max => ("max", false),
            Maxu => ("maxu", false),
            RotateLeft => ("rol", false),
            RotateRight if immediate => ("rori", false),
            RotateRight => ("ror", false),
            CountLeadingZeros => ("clz", true),
            CountTrailingZeros => ("ctz", true),
            PopCount => ("cpop", true),
            SignExtendByte => ("sext.b", true),
            SignExtendHalf => ("sext.h", true),
            ZeroExtendHalf => ("zext.h", true),
            OrCombineBytes => ("orc.b", true),
            ByteReverse => ("rev8", true),
        };
        text(f, mnemonic, unary, self.dest, self.left, self.right)
    }
}

impl Integer<BasicOp> {
    /// What the form computes. `zext.h` is an `and` with the mask of the
    /// half it keeps.
    pub const fn value(&self) -> Value {
        use BasicOp as B;
        let op = match self.op {
            B::ZeroExtendHalf => {
                return Value::One(Computation::immediate(
                    IntegerOp::And,
                    self.dest,
                    self.left,
                    0xffff,
                ));
            }
            B::AndNot => IntegerOp::AndNot,
            B::OrNot => IntegerOp::OrNot,
            B::XorNot => IntegerOp::XorNot,
            B::Min => IntegerOp::Min,
            B::Minu => IntegerOp::Minu,
            B::Max => IntegerOp::Max,
            B::Maxu => IntegerOp::Maxu,
            B::RotateLeft => IntegerOp::RotateLeft,
            B::RotateRight => IntegerOp::RotateRight,
            B::CountLeadingZeros => IntegerOp::CountLeadingZeros,
            B::CountTrailingZeros => IntegerOp::CountTrailingZeros,
            B::PopCount => IntegerOp::PopCount,
            B::SignExtendByte => IntegerOp::SignExtendByte,
            B::SignExtendHalf => IntegerOp::SignExtendHalf,
            B::OrCombineBytes => IntegerOp::OrCombineBytes,
            B::ByteReverse => IntegerOp::ByteReverse,
        };
        Value::One(self.computation(op))
    }
}
