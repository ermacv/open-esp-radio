//! The fields of the forms beside the registers: an immediate, a fence's
//! sets, an atomic memory operation and its ordering. Each is RV32's: an
//! immediate is the 32-bit value the instruction uses.

/// An immediate of an instruction: the value it uses, sign-extended where
/// the instruction sign-extends it and shifted where it is an upper
/// immediate (`lui`, `auipc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Imm(u32);

impl Imm {
    /// The immediate 0.
    pub const ZERO: Self = Self(0);

    /// The immediate of `value`, as signed.
    pub const fn new_i32(value: i32) -> Self {
        Self(value.cast_unsigned())
    }

    /// The immediate of `value`.
    pub const fn new_u32(value: u32) -> Self {
        Self(value)
    }

    /// Its value, unsigned.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Its value, signed.
    pub const fn as_i32(self) -> i32 {
        self.0.cast_signed()
    }
}

/// A `fence`'s fields (RISC-V Unprivileged ISA, "Memory Ordering
/// Instructions").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fence {
    /// The fence mode: `0b0000` a normal fence, `0b1000` with `rw,rw` a
    /// `fence.tso`.
    pub fm: u8,
    /// The predecessor set.
    pub pred: FenceSet,
    /// The successor set.
    pub succ: FenceSet,
    /// The `rd` field, reserved: zero in every standard fence.
    pub dest: crate::Reg,
    /// The `rs1` field, reserved: zero in every standard fence.
    pub src: crate::Reg,
}

/// A fence's set: device input and output, memory reads and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FenceSet {
    pub device_input: bool,
    pub device_output: bool,
    pub memory_read: bool,
    pub memory_write: bool,
}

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

/// An atomic memory operation of the A extension (Zaamo).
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
