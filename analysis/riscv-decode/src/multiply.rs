//! The M extension: integer multiplication and division, OP with funct7
//! `0000001`.
//!
//! SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA,
//! "M Extension for Integer Multiplication and Division".
use crate::effects::Registers;
use crate::value::{Computation, Value};
use crate::{IntegerOp, Reg, register_name};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// An M-extension instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Multiply {
    Mul { dest: Reg, src1: Reg, src2: Reg },
    Mulh { dest: Reg, src1: Reg, src2: Reg },
    Mulhsu { dest: Reg, src1: Reg, src2: Reg },
    Mulhu { dest: Reg, src1: Reg, src2: Reg },
    Div { dest: Reg, src1: Reg, src2: Reg },
    Divu { dest: Reg, src1: Reg, src2: Reg },
    Rem { dest: Reg, src1: Reg, src2: Reg },
    Remu { dest: Reg, src1: Reg, src2: Reg },
}

/// The M instruction a 32-bit `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<Multiply> {
    if U8::<7>::field_u32::<0>(word).get() != 0b011_0011
        || U8::<7>::field_u32::<25>(word).get() != 0b000_0001
    {
        return None;
    }
    let (dest, src1, src2) = (
        Reg::field::<7>(word),
        Reg::field::<15>(word),
        Reg::field::<20>(word),
    );
    Some(match U8::<3>::field_u32::<12>(word).get() {
        0b000 => Multiply::Mul { dest, src1, src2 },
        0b001 => Multiply::Mulh { dest, src1, src2 },
        0b010 => Multiply::Mulhsu { dest, src1, src2 },
        0b011 => Multiply::Mulhu { dest, src1, src2 },
        0b100 => Multiply::Div { dest, src1, src2 },
        0b101 => Multiply::Divu { dest, src1, src2 },
        0b110 => Multiply::Rem { dest, src1, src2 },
        _ => Multiply::Remu { dest, src1, src2 },
    })
}

/// The encoder of the tests (as [`crate::Base::encode`]'s).
#[cfg(any(test, feature = "test-support"))]
impl Multiply {
    pub fn encode(self) -> u32 {
        use crate::fields::{place, register};
        let (op, dest, src1, src2) = match self {
            Self::Mul { dest, src1, src2 } => (0, dest, src1, src2),
            Self::Mulh { dest, src1, src2 } => (1, dest, src1, src2),
            Self::Mulhsu { dest, src1, src2 } => (2, dest, src1, src2),
            Self::Mulhu { dest, src1, src2 } => (3, dest, src1, src2),
            Self::Div { dest, src1, src2 } => (4, dest, src1, src2),
            Self::Divu { dest, src1, src2 } => (5, dest, src1, src2),
            Self::Rem { dest, src1, src2 } => (6, dest, src1, src2),
            Self::Remu { dest, src1, src2 } => (7, dest, src1, src2),
        };
        0x33 | place::<25, 7, 0>(1)
            | place::<12, 3, 0>(op)
            | register::<7>(dest)
            | register::<15>(src1)
            | register::<20>(src2)
    }
}

impl fmt::Display for Multiply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mnemonic, dest, src1, src2) = match *self {
            Self::Mul { dest, src1, src2 } => ("mul", dest, src1, src2),
            Self::Mulh { dest, src1, src2 } => ("mulh", dest, src1, src2),
            Self::Mulhsu { dest, src1, src2 } => ("mulhsu", dest, src1, src2),
            Self::Mulhu { dest, src1, src2 } => ("mulhu", dest, src1, src2),
            Self::Div { dest, src1, src2 } => ("div", dest, src1, src2),
            Self::Divu { dest, src1, src2 } => ("divu", dest, src1, src2),
            Self::Rem { dest, src1, src2 } => ("rem", dest, src1, src2),
            Self::Remu { dest, src1, src2 } => ("remu", dest, src1, src2),
        };
        write!(
            f,
            "{mnemonic} {}, {}, {}",
            register_name(dest),
            register_name(src1),
            register_name(src2)
        )
    }
}

impl Multiply {
    /// The registers the instruction reads: its two sources.
    pub const fn reads(self) -> Registers {
        let (Self::Mul { src1, src2, .. }
        | Self::Mulh { src1, src2, .. }
        | Self::Mulhsu { src1, src2, .. }
        | Self::Mulhu { src1, src2, .. }
        | Self::Div { src1, src2, .. }
        | Self::Divu { src1, src2, .. }
        | Self::Rem { src1, src2, .. }
        | Self::Remu { src1, src2, .. }) = self;
        Registers::integer(src1).union(Registers::integer(src2))
    }
}

impl Multiply {
    /// The registers the instruction writes: its destination.
    pub const fn writes(self) -> Registers {
        match self {
            Self::Mul { dest, .. }
            | Self::Mulh { dest, .. }
            | Self::Mulhsu { dest, .. }
            | Self::Mulhu { dest, .. }
            | Self::Div { dest, .. }
            | Self::Divu { dest, .. }
            | Self::Rem { dest, .. }
            | Self::Remu { dest, .. } => Registers::integer(dest),
        }
    }
}

impl Multiply {
    /// What the form computes: `dest = op(src1, src2)`.
    pub const fn value(self) -> Value {
        let (op, dest, src1, src2) = match self {
            Self::Mul { dest, src1, src2 } => (IntegerOp::Mul, dest, src1, src2),
            Self::Mulh { dest, src1, src2 } => (IntegerOp::Mulh, dest, src1, src2),
            Self::Mulhsu { dest, src1, src2 } => (IntegerOp::Mulhsu, dest, src1, src2),
            Self::Mulhu { dest, src1, src2 } => (IntegerOp::Mulhu, dest, src1, src2),
            Self::Div { dest, src1, src2 } => (IntegerOp::Div, dest, src1, src2),
            Self::Divu { dest, src1, src2 } => (IntegerOp::Divu, dest, src1, src2),
            Self::Rem { dest, src1, src2 } => (IntegerOp::Rem, dest, src1, src2),
            Self::Remu { dest, src1, src2 } => (IntegerOp::Remu, dest, src1, src2),
        };
        Value::One(Computation::registers(op, dest, src1, src2))
    }
}
