//! Zba: the address-generation `shNadd` forms, OP with funct7 `0010000`.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/b-st-ext.html>,
//! "Zba".
use crate::Extension;
use crate::integer::{Integer, text};
use crate::value::Value;
use crate::{Extensions, Instruction, IntegerOp, Operand, Reg, ShiftAddScale};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// A Zba operation: `shNadd`, the left operand shifted by N, plus the
/// right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddressOp {
    ShiftAdd1,
    ShiftAdd2,
    ShiftAdd3,
}

/// The Zba form `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    let op = match (
        U8::<7>::field_u32::<0>(word).get(),
        U8::<7>::field_u32::<25>(word).get(),
        U8::<3>::field_u32::<12>(word).get(),
    ) {
        (0x33, 0x10, 2) => AddressOp::ShiftAdd1,
        (0x33, 0x10, 4) => AddressOp::ShiftAdd2,
        (0x33, 0x10, 6) => AddressOp::ShiftAdd3,
        _ => return None,
    };
    Some((
        Instruction::Zba(Integer {
            op,
            dest: Reg::field::<7>(word),
            left: Reg::field::<15>(word),
            right: Operand::Register(Reg::field::<20>(word)),
        }),
        Extension::Zba.set(),
    ))
}

impl fmt::Display for Integer<AddressOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mnemonic = match self.op {
            AddressOp::ShiftAdd1 => "sh1add",
            AddressOp::ShiftAdd2 => "sh2add",
            AddressOp::ShiftAdd3 => "sh3add",
        };
        text(f, mnemonic, false, self.dest, self.left, self.right)
    }
}

impl Integer<AddressOp> {
    /// What the form computes: `dest = (left << N) + right`.
    pub const fn value(&self) -> Value {
        Value::One(self.computation(match self.op {
            AddressOp::ShiftAdd1 => IntegerOp::ShiftAdd(ShiftAddScale::One),
            AddressOp::ShiftAdd2 => IntegerOp::ShiftAdd(ShiftAddScale::Two),
            AddressOp::ShiftAdd3 => IntegerOp::ShiftAdd(ShiftAddScale::Three),
        }))
    }
}
