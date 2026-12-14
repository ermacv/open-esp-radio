//! What an instruction does, part by part, as values every extension
//! answers in its own module: the registers it writes and its memory
//! access.
//!
//! Each part is complete for every [`Instruction`](crate::Instruction):
//! an empty set of written registers is "writes nothing", never "not
//! described". What is not decoded has no description at all.
use crate::{AmoOp, Reg, Register, RegisterList};

/// A set of registers of both files. `x0` is never a member: a write to it
/// is discarded and a read of it reads zero.
///
/// SOURCE: the unprivileged ISA, RV32I, "Programmers' Model for Base
/// Integer ISA": "register x0 is hardwired with all bits equal to 0".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Registers {
    integer: u32,
    float: u32,
}

/// The bit of register `number` in a file's set: a register's number is
/// below 32, so the shift is exact.
const fn bit(number: u8) -> u32 {
    1_u32.wrapping_shl(number as u32)
}

impl Registers {
    /// The empty set.
    pub const NONE: Self = Self {
        integer: 0,
        float: 0,
    };

    /// The set of `register` alone; empty for `x0`.
    pub const fn of(register: Register) -> Self {
        match register {
            Register::Integer(index) => Self::integer(index),
            Register::Float(index) => Self {
                integer: 0,
                float: bit(index.number()),
            },
        }
    }

    /// The set of the integer register `register` alone; empty for `x0`.
    pub const fn integer(register: Reg) -> Self {
        Self {
            integer: bit(register.number()) & !1,
            float: 0,
        }
    }

    pub const fn union(self, other: Self) -> Self {
        Self {
            integer: self.integer | other.integer,
            float: self.float | other.float,
        }
    }

    pub const fn contains(self, register: Register) -> bool {
        let member = Self::of(register);
        member.integer & self.integer == member.integer
            && member.float & self.float == member.float
            && !member.is_empty()
    }

    pub const fn is_empty(self) -> bool {
        self.integer == 0 && self.float == 0
    }

    /// Whether the set holds a float register.
    pub const fn has_float(self) -> bool {
        self.float != 0
    }

    /// The integer registers in the set, from `x1` up.
    pub fn integers(self) -> impl Iterator<Item = Reg> {
        Reg::every()
            .into_iter()
            .filter(move |&register| self.integer & bit(register.number()) & !1 != 0)
    }
}

/// What an instruction does to memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Memory {
    /// It reads and writes no memory. A `fence` orders accesses and makes
    /// none.
    None,
    /// One access at `base + displacement`.
    Access(Access),
    /// A Zcmp `cm.push` or `cm.pop`: the listed registers below the top of
    /// the frame `sp` ends (`cm.push`) or starts (`cm.pop`) at.
    Stack(StackAccess),
}

/// One memory access at the address `base + displacement`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Access {
    pub base: Reg,
    pub displacement: i32,
    pub kind: AccessKind,
}

/// The kind of one access, with the registers it moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccessKind {
    /// `into` takes the value at the address.
    Load { into: Register, width: LoadWidth },
    /// `from` is written at the address.
    Store { from: Register, width: Width },
    /// `lr.w`: `into` takes the word, and the hart registers its
    /// reservation.
    LoadReserved { into: Reg },
    /// `sc.w`: `from` is written if the reservation holds, and `result`
    /// takes 0 for a write and nonzero for none.
    StoreConditional { from: Reg, result: Reg },
    /// An AMO: `into` takes the word, which becomes `op` of it and
    /// `from`.
    Atomic { op: AmoOp, from: Reg, into: Reg },
}

/// The width of a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Width {
    Byte,
    Half,
    Word,
}

impl Width {
    /// Its bytes.
    pub const fn bytes(self) -> u8 {
        match self {
            Self::Byte => 1,
            Self::Half => 2,
            Self::Word => 4,
        }
    }
}

/// The width of a load, and how a narrower value fills the register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoadWidth {
    Byte(Extend),
    Half(Extend),
    Word,
}

impl LoadWidth {
    /// The bytes read.
    pub const fn width(self) -> Width {
        match self {
            Self::Byte(_) => Width::Byte,
            Self::Half(_) => Width::Half,
            Self::Word => Width::Word,
        }
    }
}

/// How a load narrower than its register fills the upper bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Extend {
    Sign,
    Zero,
}

/// A Zcmp stack form's accesses: the `list` at the top of a frame of
/// `adjustment` bytes, each register one word.
///
/// SOURCE: the unprivileged ISA, Zcmp, `cm.push` and `cm.pop`: the
/// registers are stored from `sp - 4` down, then `sp` is lowered by the
/// adjustment; `cm.pop` loads them from the frame's top down and raises
/// `sp` by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StackAccess {
    pub list: RegisterList,
    pub adjustment: u32,
    pub direction: Direction,
}

/// Whether a stack form stores its list or loads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// `cm.push`: stores, then lowers `sp`.
    Push,
    /// `cm.pop` and its returning forms: loads, then raises `sp`.
    Pop,
}

#[cfg(test)]
mod tests;
