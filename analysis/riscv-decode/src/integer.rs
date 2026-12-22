//! What the three bit-manipulation parts share (Zba, Zbb, Zbs): the shape
//! `dest = left op right` of their integer forms and its text.
use crate::effects::Registers;
use crate::value::{Computation, Input};
use crate::{IntegerOp, Operand, Reg, register_name};
use core::fmt;

/// `dest = left op right`, the integer form of a Zba, Zbb or Zbs
/// operation; a unary operation's `right` is `Immediate(0)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Integer<Op> {
    pub op: Op,
    pub dest: Reg,
    pub left: Reg,
    pub right: Operand,
}

impl<Op> Integer<Op> {
    /// The registers the instruction writes: its destination.
    pub const fn writes(&self) -> Registers {
        Registers::integer(self.dest)
    }

    /// The registers the instruction reads: its left operand and a right
    /// register; a unary operation's or an immediate form's right is none.
    pub const fn reads(&self) -> Registers {
        let left = Registers::integer(self.left);
        match self.right {
            Operand::Register(right) => left.union(Registers::integer(right)),
            Operand::Immediate(_) => left,
        }
    }
}

/// `mnemonic dest, left[, right]`: an integer form's text; a unary
/// operation prints no right operand.
pub(crate) fn text(
    f: &mut fmt::Formatter<'_>,
    mnemonic: &str,
    unary: bool,
    dest: Reg,
    left: Reg,
    right: Operand,
) -> fmt::Result {
    write!(
        f,
        "{mnemonic} {}, {}",
        register_name(dest),
        register_name(left)
    )?;
    match right {
        _ if unary => Ok(()),
        Operand::Register(r) => write!(f, ", {}", register_name(r)),
        Operand::Immediate(v) => write!(f, ", {v}"),
    }
}

impl<Op> Integer<Op> {
    /// The form's computation, `dest = op(left, right)`, with `op` its
    /// operation as the integer operations name it.
    pub(crate) const fn computation(&self, op: IntegerOp) -> Computation {
        Computation {
            op,
            dest: self.dest,
            left: Input::Register(self.left),
            right: match self.right {
                Operand::Register(right) => Input::Register(right),
                Operand::Immediate(value) => Input::Immediate(value),
            },
        }
    }
}
