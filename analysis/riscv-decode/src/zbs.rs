//! Zbs: the single-bit forms of OP and OP-IMM.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/b-st-ext.html>,
//! "Zbs".
use crate::Extension;
use crate::integer::{Integer, text};
use crate::value::Value;
use crate::{Extensions, Instruction, IntegerOp, Operand, Reg};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// A Zbs operation on the bit the right operand names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SingleBitOp {
    Set,
    Clear,
    Invert,
    Extract,
}

/// The Zbs form `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    let register = Operand::Register(Reg::field::<20>(word));
    let shamt = Operand::Immediate(u32::from(U8::<5>::field_u32::<20>(word).get()));
    let (op, right) = match (
        U8::<7>::field_u32::<0>(word).get(),
        U8::<7>::field_u32::<25>(word).get(),
        U8::<3>::field_u32::<12>(word).get(),
    ) {
        (0x33, 0x14, 1) => (SingleBitOp::Set, register),
        (0x33, 0x24, 1) => (SingleBitOp::Clear, register),
        (0x33, 0x34, 1) => (SingleBitOp::Invert, register),
        (0x33, 0x24, 5) => (SingleBitOp::Extract, register),
        (0x13, 0x14, 1) => (SingleBitOp::Set, shamt),
        (0x13, 0x24, 1) => (SingleBitOp::Clear, shamt),
        (0x13, 0x34, 1) => (SingleBitOp::Invert, shamt),
        (0x13, 0x24, 5) => (SingleBitOp::Extract, shamt),
        _ => return None,
    };
    Some((
        Instruction::Zbs(Integer {
            op,
            dest: Reg::field::<7>(word),
            left: Reg::field::<15>(word),
            right,
        }),
        Extension::Zbs.set(),
    ))
}

impl fmt::Display for Integer<SingleBitOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let immediate = matches!(self.right, Operand::Immediate(_));
        let mnemonic = match (self.op, immediate) {
            (SingleBitOp::Set, true) => "bseti",
            (SingleBitOp::Set, false) => "bset",
            (SingleBitOp::Clear, true) => "bclri",
            (SingleBitOp::Clear, false) => "bclr",
            (SingleBitOp::Invert, true) => "binvi",
            (SingleBitOp::Invert, false) => "binv",
            (SingleBitOp::Extract, true) => "bexti",
            (SingleBitOp::Extract, false) => "bext",
        };
        text(f, mnemonic, false, self.dest, self.left, self.right)
    }
}

impl Integer<SingleBitOp> {
    /// What the form computes on the bit its right operand names.
    pub const fn value(&self) -> Value {
        Value::One(self.computation(match self.op {
            SingleBitOp::Set => IntegerOp::BitSet,
            SingleBitOp::Clear => IntegerOp::BitClear,
            SingleBitOp::Invert => IntegerOp::BitInvert,
            SingleBitOp::Extract => IntegerOp::BitExtract,
        }))
    }
}
