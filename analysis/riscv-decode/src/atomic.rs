//! The A extension on RV32: the reserved load, the conditional store and
//! the atomic memory operations, each on a word (AMO with funct3 `010`).
//!
//! SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA,
//! "A Extension for Atomic Instructions" (Zalrsc, Zaamo).
use crate::Reg;
use crate::effects::{Access, AccessKind, Memory, Registers};
use crate::register_name;
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// An atomic memory operation's ordering: its `aq` and `rl` bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AmoOrdering {
    /// Neither bit.
    Relaxed,
    /// `aq`.
    Acquire,
    /// `rl`.
    Release,
    /// `aq` and `rl`.
    SeqCst,
}

/// An atomic memory operation (Zaamo).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AmoOp {
    Swap,
    Add,
    Xor,
    And,
    Or,
    /// Signed minimum.
    Min,
    /// Signed maximum.
    Max,
    /// Unsigned minimum.
    Minu,
    /// Unsigned maximum.
    Maxu,
}

/// An A-extension instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Atomic {
    LrW {
        order: AmoOrdering,
        dest: Reg,
        addr: Reg,
    },
    ScW {
        order: AmoOrdering,
        dest: Reg,
        addr: Reg,
        src: Reg,
    },
    AmoW {
        order: AmoOrdering,
        op: AmoOp,
        dest: Reg,
        addr: Reg,
        src: Reg,
    },
}

/// The A instruction a 32-bit `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<Atomic> {
    if U8::<7>::field_u32::<0>(word).get() != 0b010_1111
        || U8::<3>::field_u32::<12>(word).get() != 0b010
    {
        return None;
    }
    let order = match (
        U8::<1>::field_u32::<26>(word).get(),
        U8::<1>::field_u32::<25>(word).get(),
    ) {
        (0, 0) => AmoOrdering::Relaxed,
        (1, 0) => AmoOrdering::Acquire,
        (0, _) => AmoOrdering::Release,
        _ => AmoOrdering::SeqCst,
    };
    let (dest, addr, src) = (
        Reg::field::<7>(word),
        Reg::field::<15>(word),
        Reg::field::<20>(word),
    );
    let op = match U8::<5>::field_u32::<27>(word).get() {
        0b00010 if src == Reg::ZERO => return Some(Atomic::LrW { order, dest, addr }),
        0b00011 => {
            return Some(Atomic::ScW {
                order,
                dest,
                addr,
                src,
            });
        }
        0b00001 => AmoOp::Swap,
        0b00000 => AmoOp::Add,
        0b00100 => AmoOp::Xor,
        0b01100 => AmoOp::And,
        0b01000 => AmoOp::Or,
        0b10000 => AmoOp::Min,
        0b10100 => AmoOp::Max,
        0b11000 => AmoOp::Minu,
        0b11100 => AmoOp::Maxu,
        _ => return None,
    };
    Some(Atomic::AmoW {
        order,
        op,
        dest,
        addr,
        src,
    })
}

/// The encoder of the tests (as [`crate::Base::encode`]'s).
#[cfg(any(test, feature = "test-support"))]
impl Atomic {
    pub fn encode(self) -> u32 {
        use crate::fields::{place, register};
        let (order, funct5, dest, addr, src) = match self {
            Self::LrW { order, dest, addr } => (order, 0b00010, dest, addr, Reg::ZERO),
            Self::ScW {
                order,
                dest,
                addr,
                src,
            } => (order, 0b00011, dest, addr, src),
            Self::AmoW {
                order,
                op,
                dest,
                addr,
                src,
            } => {
                let funct5 = match op {
                    AmoOp::Add => 0b00000,
                    AmoOp::Swap => 0b00001,
                    AmoOp::Xor => 0b00100,
                    AmoOp::Or => 0b01000,
                    AmoOp::And => 0b01100,
                    AmoOp::Min => 0b10000,
                    AmoOp::Max => 0b10100,
                    AmoOp::Minu => 0b11000,
                    AmoOp::Maxu => 0b11100,
                };
                (order, funct5, dest, addr, src)
            }
        };
        let (aq, rl) = match order {
            AmoOrdering::Relaxed => (0, 0),
            AmoOrdering::Acquire => (1, 0),
            AmoOrdering::Release => (0, 1),
            AmoOrdering::SeqCst => (1, 1),
        };
        0x2f | place::<12, 3, 0>(0b010)
            | place::<27, 5, 0>(funct5)
            | place::<26, 1, 0>(aq)
            | place::<25, 1, 0>(rl)
            | register::<7>(dest)
            | register::<15>(addr)
            | register::<20>(src)
    }
}

impl fmt::Display for AmoOrdering {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Relaxed => "",
            Self::Acquire => ".aq",
            Self::Release => ".rl",
            Self::SeqCst => ".aqrl",
        })
    }
}

impl fmt::Display for AmoOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Swap => "swap",
            Self::Add => "add",
            Self::Xor => "xor",
            Self::And => "and",
            Self::Or => "or",
            Self::Min => "min",
            Self::Max => "max",
            Self::Minu => "minu",
            Self::Maxu => "maxu",
        })
    }
}

impl fmt::Display for Atomic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = register_name;
        match *self {
            Self::LrW { order, dest, addr } => write!(f, "lr.w{order} {}, ({})", r(dest), r(addr)),
            Self::ScW {
                order,
                dest,
                addr,
                src,
            } => write!(f, "sc.w{order} {}, {}, ({})", r(dest), r(src), r(addr)),
            Self::AmoW {
                order,
                op,
                dest,
                addr,
                src,
            } => write!(f, "amo{op}.w{order} {}, {}, ({})", r(dest), r(src), r(addr)),
        }
    }
}

impl Atomic {
    /// The registers the instruction reads: the address, and the value a
    /// conditional store or an AMO writes.
    pub const fn reads(self) -> Registers {
        match self {
            Self::LrW { addr, .. } => Registers::integer(addr),
            Self::ScW { addr, src, .. } | Self::AmoW { addr, src, .. } => {
                Registers::integer(addr).union(Registers::integer(src))
            }
        }
    }
}

impl Atomic {
    /// The registers the instruction writes: its destination.
    pub const fn writes(self) -> Registers {
        match self {
            Self::LrW { dest, .. } | Self::ScW { dest, .. } | Self::AmoW { dest, .. } => {
                Registers::integer(dest)
            }
        }
    }

    /// The instruction's memory access, at the address `addr` holds.
    pub fn memory(self) -> Memory {
        let (addr, kind) = match self {
            Self::LrW { dest, addr, .. } => (addr, AccessKind::LoadReserved { into: dest }),
            Self::ScW {
                dest, addr, src, ..
            } => (
                addr,
                AccessKind::StoreConditional {
                    from: src,
                    result: dest,
                },
            ),
            Self::AmoW {
                op,
                dest,
                addr,
                src,
                ..
            } => (
                addr,
                AccessKind::Atomic {
                    op,
                    from: src,
                    into: dest,
                },
            ),
        };
        Memory::Access(Access {
            base: addr,
            displacement: 0,
            kind,
        })
    }
}
