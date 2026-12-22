//! What an instruction computes into its integer registers: each
//! destination with the operation and the inputs it is computed from. A
//! link, a load, a fence and a CSR's old value are not computations: the
//! instruction answers them by [`Instruction::flow`](crate::Instruction::flow),
//! [`Instruction::memory`](crate::Instruction::memory),
//! [`Instruction::fence`](crate::Instruction::fence) and
//! [`Instruction::csr`](crate::Instruction::csr).
use crate::{IntegerOp, Operand, Reg};
use oer_portable_values_address_space::{Address, Image};

/// An input of a computation: a register, a number the encoding holds, or
/// the instruction's own address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    Register(Reg),
    Immediate(u32),
    Pc,
}

impl From<Operand> for Input {
    fn from(operand: Operand) -> Self {
        match operand {
            Operand::Register(register) => Self::Register(register),
            Operand::Immediate(value) => Self::Immediate(value),
        }
    }
}

/// `dest = op(left, right)`: one destination's computation. A constant is
/// a computation of no register (`lui`: its two inputs are immediates).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Computation {
    pub op: IntegerOp,
    pub dest: Reg,
    pub left: Input,
    pub right: Input,
}

impl Computation {
    /// `dest = left op right`, of two registers.
    pub(crate) const fn registers(op: IntegerOp, dest: Reg, left: Reg, right: Reg) -> Self {
        Self {
            op,
            dest,
            left: Input::Register(left),
            right: Input::Register(right),
        }
    }

    /// `dest = left op right`, of a register and an immediate.
    pub(crate) const fn immediate(op: IntegerOp, dest: Reg, left: Reg, right: u32) -> Self {
        Self {
            op,
            dest,
            left: Input::Register(left),
            right: Input::Immediate(right),
        }
    }

    /// The value of a computation of no register, by the instruction at
    /// `pc`: a `lui`'s constant, an `auipc`'s address. None for one that
    /// reads a register.
    pub fn constant(self, pc: Address<Image>) -> Option<u32> {
        let input = |input| match input {
            Input::Register(_) => None,
            Input::Immediate(value) => Some(value),
            Input::Pc => Some(pc.get()),
        };
        Some(self.op.evaluate(input(self.left)?, input(self.right)?))
    }

    /// `dest = source`, as `addi dest, source, 0` computes it.
    pub(crate) const fn copy(dest: Reg, source: Reg) -> Self {
        Self::immediate(IntegerOp::Add, dest, source, 0)
    }
}

/// The computations of an instruction, in the order its specification
/// performs them: none, one, or the two of a Zcmp form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    /// It computes no register: a branch, a jump, a memory access, a fence,
    /// a CSR access, a trap.
    None,
    One(Computation),
    Two(Computation, Computation),
}

impl Value {
    /// The computation of an instruction of one destination.
    pub const fn single(self) -> Option<Computation> {
        match self {
            Self::One(computation) => Some(computation),
            Self::None | Self::Two(..) => None,
        }
    }

    /// The computations, in their order.
    pub fn computations(self) -> impl Iterator<Item = Computation> {
        let (first, second) = match self {
            Self::None => (None, None),
            Self::One(first) => (Some(first), None),
            Self::Two(first, second) => (Some(first), Some(second)),
        };
        first.into_iter().chain(second)
    }
}

#[cfg(test)]
mod tests;
