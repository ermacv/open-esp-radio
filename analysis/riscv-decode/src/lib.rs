//! RV32 instruction decoding: instruction bytes to a typed instruction and its
//! length, with its assembler text.
//!
//! It decodes, an extension a module, the RV32I base with M, A and C, the
//! Zba, Zbb and Zbs integer forms, the Zcb loads, stores and arithmetic, the
//! Zcmp push, pop and register moves, the Zicsr CSR accesses, Zifencei's
//! `fence.i`, the returns from a trap and the single-precision F extension
//! with its compressed loads and stores; Zcmt's table jumps are recognised.
//! The caller selects the instruction set with [`Extensions`]; what does
//! not decode is an [`Undecoded`] that says why, with the length wherever
//! the encoding gives one. It has no I/O, no ELF knowledge and no `std`
//! dependency. Under `test-support` it encodes the base, M and A forms, for
//! tests that write programs.
//!
//! Encodings: the unprivileged ISA, <https://docs.riscv.org/reference/isa/unpriv/>.
#![cfg_attr(
    not(test),
    expect(
        clippy::enum_glob_use,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_sign_loss,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::option_option,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

use core::fmt;
use oer_portable_values_bounded::Set;

mod atomic;
mod base;
mod compressed;
mod declared;
mod effects;
mod extensions;
mod fields;
mod float;
mod flow;
mod integer;
mod multiply;
mod operation;
mod privileged;
mod reg;
mod value;
mod zba;
mod zbb;
mod zbs;
mod zcb;
mod zcmp;
mod zcmt;
mod zicsr;
mod zifencei;

pub use atomic::{AmoOp, AmoOrdering, Atomic};
pub use base::{Base, Fence, FenceSet, ShiftAmount};
pub use declared::{Declared, DeclaredError, FileSet, IsaString, NotDecoded};
pub use effects::{
    Access, AccessKind, Direction, Extend, LoadWidth, Memory, Registers, StackAccess, Width,
};
pub use fields::Imm;
pub use float::{Float, Register, Rounding};
pub use flow::{Comparison, Flow, Link, Target, Trap};
pub use integer::Integer;
pub use multiply::Multiply;
pub use operation::{IntegerOp, ShiftAddScale};
pub use privileged::TrapReturn;
pub use reg::register_name;
pub use reg::{FReg, Reg};
pub use value::{Computation, Input, Value};
pub use zba::AddressOp;
pub use zbb::BasicOp;
pub use zbs::SingleBitOp;
pub use zcmp::{RegisterList, Stack, list_registers};
pub use zcmt::TableJump;
pub use zicsr::{Csr, CsrOp};

oer_portable_values_bounded::members! {
    /// An instruction-set extension beside the RV32I base.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
    pub enum Extension {
        M,
        A,
        /// Single precision; with C, also the compressed FP loads and stores.
        F,
        C,
        Zba,
        Zbb,
        Zbs,
        /// Requires C; `c.sext.b`, `c.zext.h` and `c.sext.h` also need Zbb and
        /// `c.mul` M. A Zcb form decodes to the operation it encodes.
        Zcb,
        /// Requires C.
        Zcmp,
        Zicsr,
        /// Requires C. Its table jumps are named and not decoded: in a set
        /// with Zcmt, [`decode`] refuses one as [`Undecoded::TableJump`];
        /// without it, the same bits are [`Undecoded::Outside`].
        Zcmt,
        Zifencei,
    }
}

/// A set of extensions beside the RV32I base: the base alone is the empty
/// set.
pub type Extensions = Set<Extension>;

/// The tests' RV32IMAC.
#[cfg(test)]
const IMAC: Extensions = Extension::M
    .set()
    .union(Extension::A.set())
    .union(Extension::C.set());

/// The tests' set of every extension this crate decodes:
/// `rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp` without Zcmt.
#[cfg(test)]
const EVERY_FORM: Extensions = IMAC
    .union(Extension::F.set())
    .union(Extension::Zicsr.set())
    .union(Extension::Zifencei.set())
    .union(Extension::Zba.set())
    .union(Extension::Zbb.set())
    .union(Extension::Zbs.set())
    .union(Extension::Zcb.set())
    .union(Extension::Zcmp.set());

/// The right operand of a Zba, Zbb or Zbs integer form, or a CSR access's
/// source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Operand {
    Register(Reg),
    Immediate(u32),
}

/// One decoded instruction, a variant an extension. A 16-bit encoding (C or
/// Zcb) has no variant of its own: it decodes to the operation it encodes,
/// and its length says it was compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Instruction {
    /// An encoding guaranteed to raise an illegal-instruction exception.
    Unimp,
    I(Base),
    M(Multiply),
    A(Atomic),
    F(Float),
    Zicsr(Csr),
    Zba(Integer<AddressOp>),
    Zbb(Integer<BasicOp>),
    Zbs(Integer<SingleBitOp>),
    Zcmp(Stack),
    /// Zifencei's `fence.i`: it orders the hart's instruction fetches after
    /// its earlier stores, and writes no register and no memory.
    Zifencei,
    /// A return from a trap: it leaves the code it ends for the trap's
    /// saved `epc` and privilege, which no field of it names. It writes no
    /// register of either file and no memory.
    TrapReturn(TrapReturn),
    /// `wfi`: the hart may wait until an interrupt is pending, then goes on
    /// at the next instruction. It returns from nothing, and reads and
    /// writes no register and no memory.
    Wfi,
}

impl Instruction {
    /// Where control goes after the instruction: each extension's answer.
    pub fn flow(self) -> Flow {
        match self {
            Self::Unimp => Flow::Trap(Trap::Illegal),
            Self::I(base) => base.flow(),
            Self::Zcmp(stack) => stack.flow(),
            Self::TrapReturn(trap_return) => Flow::TrapReturn(trap_return),
            Self::M(_)
            | Self::A(_)
            | Self::F(_)
            | Self::Zicsr(_)
            | Self::Zba(_)
            | Self::Zbb(_)
            | Self::Zbs(_)
            | Self::Zifencei
            | Self::Wfi => Flow::Next,
        }
    }

    /// Every register the instruction writes. The empty set is "writes
    /// nothing": a branch, a store, `unimp`.
    pub fn writes(self) -> Registers {
        match self {
            Self::Unimp => Registers::NONE,
            Self::I(base) => base.writes(),
            Self::M(multiply) => multiply.writes(),
            Self::A(atomic) => atomic.writes(),
            Self::F(float) => float.writes(),
            Self::Zicsr(csr) => csr.writes(),
            Self::Zba(integer) => integer.writes(),
            Self::Zbb(integer) => integer.writes(),
            Self::Zbs(integer) => integer.writes(),
            Self::Zcmp(stack) => stack.writes(),
            Self::Zifencei | Self::TrapReturn(_) | Self::Wfi => Registers::NONE,
        }
    }

    /// Every register the instruction reads. The empty set is "reads
    /// nothing": `lui`, `jal`, `unimp`.
    pub fn reads(self) -> Registers {
        match self {
            Self::Unimp | Self::Zifencei | Self::TrapReturn(_) | Self::Wfi => Registers::NONE,
            Self::I(base) => base.reads(),
            Self::M(multiply) => multiply.reads(),
            Self::A(atomic) => atomic.reads(),
            Self::F(float) => float.reads(),
            Self::Zicsr(csr) => csr.reads(),
            Self::Zba(integer) => integer.reads(),
            Self::Zbb(integer) => integer.reads(),
            Self::Zbs(integer) => integer.reads(),
            Self::Zcmp(stack) => stack.reads(),
        }
    }

    /// The CSR access the instruction makes, if any.
    pub const fn csr(self) -> Option<Csr> {
        match self {
            Self::Zicsr(csr) => Some(csr),
            Self::Unimp
            | Self::I(_)
            | Self::M(_)
            | Self::A(_)
            | Self::F(_)
            | Self::Zba(_)
            | Self::Zbb(_)
            | Self::Zbs(_)
            | Self::Zcmp(_)
            | Self::Zifencei
            | Self::TrapReturn(_)
            | Self::Wfi => None,
        }
    }

    /// What the instruction computes into its integer registers, in its
    /// order: each extension's answer. A link is its flow's, a load its
    /// memory's, a CSR's old value its CSR access's: none is a computation.
    pub fn value(self) -> Value {
        match self {
            Self::I(base) => base.value(),
            Self::M(multiply) => multiply.value(),
            Self::Zba(integer) => integer.value(),
            Self::Zbb(integer) => integer.value(),
            Self::Zbs(integer) => integer.value(),
            Self::Zcmp(stack) => stack.value(),
            Self::Unimp
            | Self::A(_)
            | Self::F(_)
            | Self::Zicsr(_)
            | Self::Zifencei
            | Self::TrapReturn(_)
            | Self::Wfi => Value::None,
        }
    }

    /// The instruction's `fence`, if it is one. `fence.i` orders the
    /// hart's instruction fetches, not its memory accesses: it is none.
    pub const fn fence(self) -> Option<Fence> {
        match self {
            Self::I(base) => base.fence(),
            Self::Unimp
            | Self::M(_)
            | Self::A(_)
            | Self::F(_)
            | Self::Zicsr(_)
            | Self::Zba(_)
            | Self::Zbb(_)
            | Self::Zbs(_)
            | Self::Zcmp(_)
            | Self::Zifencei
            | Self::TrapReturn(_)
            | Self::Wfi => None,
        }
    }

    /// The extension the instruction's operation belongs to; none for the
    /// RV32I base, and for those that belong to none of the set: `unimp`
    /// (its flow is [`Trap::Illegal`]), a trap return (the privileged
    /// architecture's, its flow [`Flow::TrapReturn`]) and `wfi` (the
    /// privileged architecture's, its flow [`Flow::Next`]). A 16-bit form
    /// answers the extension of the operation it encodes, as it decodes to
    /// it.
    pub const fn extension(self) -> Option<Extension> {
        match self {
            Self::I(_) | Self::Unimp | Self::TrapReturn(_) | Self::Wfi => None,
            Self::M(_) => Some(Extension::M),
            Self::A(_) => Some(Extension::A),
            Self::F(_) => Some(Extension::F),
            Self::Zicsr(_) => Some(Extension::Zicsr),
            Self::Zba(_) => Some(Extension::Zba),
            Self::Zbb(_) => Some(Extension::Zbb),
            Self::Zbs(_) => Some(Extension::Zbs),
            Self::Zcmp(_) => Some(Extension::Zcmp),
            Self::Zifencei => Some(Extension::Zifencei),
        }
    }

    /// The instruction's memory access.
    pub fn memory(self) -> Memory {
        match self {
            Self::I(base) => base.memory(),
            Self::A(atomic) => atomic.memory(),
            Self::F(float) => float.memory(),
            Self::Zcmp(stack) => stack.memory(),
            Self::Unimp
            | Self::M(_)
            | Self::Zicsr(_)
            | Self::Zba(_)
            | Self::Zbb(_)
            | Self::Zbs(_)
            | Self::Zifencei
            | Self::TrapReturn(_)
            | Self::Wfi => Memory::None,
        }
    }
}

/// The encoder of the tests that write programs (`test-support`): the
/// word of a base, M or A form; none for the forms it does not encode.
#[cfg(any(test, feature = "test-support"))]
impl Instruction {
    pub fn encode(self) -> Option<u32> {
        match self {
            Self::I(base) => Some(base.encode()),
            Self::M(multiply) => Some(multiply.encode()),
            Self::A(atomic) => Some(atomic.encode()),
            Self::Unimp
            | Self::F(_)
            | Self::Zicsr(_)
            | Self::Zba(_)
            | Self::Zbb(_)
            | Self::Zbs(_)
            | Self::Zcmp(_)
            | Self::Zifencei
            | Self::TrapReturn(_)
            | Self::Wfi => None,
        }
    }
}

impl fmt::Display for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Instruction::Unimp => f.write_str("unimp"),
            Instruction::I(base) => fmt::Display::fmt(base, f),
            Instruction::M(multiply) => fmt::Display::fmt(multiply, f),
            Instruction::A(atomic) => fmt::Display::fmt(atomic, f),
            Instruction::F(float) => fmt::Display::fmt(float, f),
            Instruction::Zicsr(csr) => fmt::Display::fmt(csr, f),
            Instruction::Zba(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zbb(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zbs(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zcmp(stack) => fmt::Display::fmt(stack, f),
            Instruction::Zifencei => f.write_str("fence.i"),
            Instruction::TrapReturn(trap_return) => fmt::Display::fmt(trap_return, f),
            Instruction::Wfi => f.write_str("wfi"),
        }
    }
}

/// The length of an instruction this crate can read: 16 or 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Length {
    Bits16,
    Bits32,
}

impl Length {
    /// The length in bytes: 2 or 4.
    pub const fn bytes(self) -> usize {
        match self {
            Self::Bits16 => 2,
            Self::Bits32 => 4,
        }
    }
}

impl From<Length> for oer_portable_values_address_space::Offset {
    /// An instruction's length: the offset of the next one.
    fn from(length: Length) -> Self {
        Self::new(match length {
            Length::Bits16 => 2,
            Length::Bits32 => 4,
        })
    }
}

/// An instruction whose low bits encode a length above 32 bits (48, 64,
/// 80 to 176, or the space reserved for 192 bits and more): no ratified
/// extension defines one, and where it ends is not this crate's to guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LongerThan32Bits;

/// The length of the instruction whose first byte is `low`, from its low
/// bits alone: whether the encoding is one this crate decodes does not
/// matter.
///
/// SOURCE: the unprivileged ISA, "Expanded Instruction-Length Encoding"
/// (its figure of instruction lengths): bits `[1:0]` other than `11` are a
/// 16-bit instruction; `11` with bits `[4:2]` other than `111` a 32-bit
/// one; bits `[4:0]` = `11111` begin every longer length.
pub const fn length(low: u8) -> Result<Length, LongerThan32Bits> {
    match (low & 0b11, low & 0b1_1100) {
        (0b11, 0b1_1100) => Err(LongerThan32Bits),
        (0b11, _) => Ok(Length::Bits32),
        _ => Ok(Length::Bits16),
    }
}

/// One decoded instruction: what it is, and its length, which the
/// instruction does not say (a compressed form and its expansion are one
/// [`Instruction`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Decoded {
    instruction: Instruction,
    length: Length,
}

impl Decoded {
    pub const fn instruction(self) -> Instruction {
        self.instruction
    }

    pub const fn length(self) -> Length {
        self.length
    }
}

/// Why the bytes at the start of a slice are no instruction this crate
/// describes, with the length wherever the encoding gives one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Undecoded {
    /// No bytes.
    Empty,
    /// Fewer bytes than the `length` the first byte encodes.
    Truncated { length: Length },
    /// The first byte encodes a length above 32 bits ([`LongerThan32Bits`]).
    LongerThan32Bits,
    /// A reserved encoding, or one no extension of this crate defines.
    Outside { length: Length },
    /// An encoding of this crate whose extensions, `needs`, are outside the
    /// caller's set.
    NotSelected { length: Length, needs: Extensions },
    /// A Zcmt table jump, in a set with Zcmt and C: 16 bits.
    TableJump(TableJump),
}

impl Undecoded {
    /// The length the encoding gives: none for no bytes and for an
    /// encoding longer than 32 bits.
    pub const fn length(self) -> Option<Length> {
        match self {
            Self::Empty | Self::LongerThan32Bits => None,
            Self::Truncated { length }
            | Self::Outside { length }
            | Self::NotSelected { length, .. } => Some(length),
            Self::TableJump(_) => Some(Length::Bits16),
        }
    }
}

/// Decode the instruction at the start of `bytes` within `extensions`.
/// `bytes` may extend past the instruction.
pub fn decode(bytes: &[u8], extensions: Extensions) -> Result<Decoded, Undecoded> {
    let &low = bytes.first().ok_or(Undecoded::Empty)?;
    let length = length(low).map_err(|LongerThan32Bits| Undecoded::LongerThan32Bits)?;
    let bytes = bytes
        .get(..length.bytes())
        .ok_or(Undecoded::Truncated { length })?;
    let Some((instruction, needs)) = decode_any(bytes, length) else {
        return Err(match extensions::table_jump(bytes, length) {
            Some(jump) if extensions.includes(Extension::Zcmt.set().union(Extension::C.set())) => {
                Undecoded::TableJump(jump)
            }
            Some(_) | None => Undecoded::Outside { length },
        });
    };
    let needs = match length {
        Length::Bits16 => needs.union(Extension::C.set()),
        Length::Bits32 => needs,
    };
    if extensions.includes(needs) {
        Ok(Decoded {
            instruction,
            length,
        })
    } else {
        Err(Undecoded::NotSelected { length, needs })
    }
}

/// Every form this crate decodes, before the extension selection: the
/// instruction in `bytes`, exactly `length` long, and the extensions beside
/// the base (and C for a 16-bit encoding) that the matched encoding needs.
/// The set is named where the encoding is matched, never derived from the
/// instruction: a 16-bit `andi` is C's `c.andi` or Zcb's `c.zext.b`.
fn decode_any(bytes: &[u8], length: Length) -> Option<(Instruction, Extensions)> {
    let illegal = match length {
        Length::Bits16 => bytes
            .first_chunk()
            .is_some_and(|half| compressed::illegal(u16::from_le_bytes(*half))),
        Length::Bits32 => bytes
            .first_chunk()
            .is_some_and(|word| zicsr::unimp(u32::from_le_bytes(*word))),
    };
    if illegal {
        return Some((Instruction::Unimp, Extensions::EMPTY));
    }
    match extensions::classify(bytes, length) {
        extensions::Classified::Found(instruction, needs) => return Some((instruction, needs)),
        extensions::Classified::Reserved | extensions::Classified::TableJump(_) => return None,
        extensions::Classified::Base => {}
    }
    let &[low, high] = bytes.first_chunk()?;
    let half = u16::from_le_bytes([low, high]);
    let float = match length {
        Length::Bits16 => float::compressed(half),
        Length::Bits32 => bytes
            .first_chunk()
            .and_then(|word| float::word(u32::from_le_bytes(*word))),
    };
    if let Some(float) = float {
        return Some((Instruction::F(float), Extension::F.set()));
    }
    match length {
        Length::Bits16 => {
            compressed::half(half).map(|base| (Instruction::I(base), Extensions::EMPTY))
        }
        Length::Bits32 => {
            let word = u32::from_le_bytes(*bytes.first_chunk()?);
            if let Some(base) = base::word(word) {
                Some((Instruction::I(base), Extensions::EMPTY))
            } else if let Some(multiply) = multiply::word(word) {
                Some((Instruction::M(multiply), Extension::M.set()))
            } else {
                atomic::word(word).map(|atomic| (Instruction::A(atomic), Extension::A.set()))
            }
        }
    }
}

#[cfg(test)]
mod tests;
