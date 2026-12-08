//! RV32 instruction decoding: instruction bytes to a typed instruction and its
//! length, with its assembler text.
//!
//! The pinned rv-asm 0.2.1 decodes the RV32I base with M, A and C, and this
//! crate decodes the forms it lacks: the Zba, Zbb and Zbs integer forms, the
//! Zcb loads, stores and arithmetic, the Zcmp push, pop and register moves,
//! the Zicsr CSR accesses, Zifencei's `fence.i` and the single-precision F
//! extension with its compressed loads and stores.
//! The caller selects the instruction set with [`Extensions`]; what does
//! not decode is an [`Undecoded`] that says why, with the length wherever
//! the encoding gives one. Neither this crate nor rv-asm has I/O, ELF
//! knowledge or a `std` dependency.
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

mod base;
mod declared;
mod effects;
mod extensions;
mod fields;
mod float;
mod reg;

pub use base::{Atomic, Base, Multiply, ShiftAmount};
pub use declared::{Declared, DeclaredError, FileSet, NotDecoded};
pub use effects::{
    Access, AccessKind, Direction, Extend, LoadWidth, Memory, Registers, StackAccess, Width,
};
pub use extensions::{
    AddressOp, BasicOp, Csr, CsrOp, Integer, RegisterList, SingleBitOp, Stack, TableJump,
    list_registers, register_name,
};
pub use fields::{AmoOp, AmoOrdering, Fence, FenceSet, Imm};
pub use float::{Float, Register, Rounding};
pub use reg::{FReg, Reg};

/// A set of instruction-set extensions beside the RV32I base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extensions(u16);

impl Extensions {
    /// The RV32I base alone.
    pub const NONE: Self = Self(0);
    pub const M: Self = Self(1 << 0);
    pub const A: Self = Self(1 << 1);
    /// Single precision; with C, also the compressed FP loads and stores.
    pub const F: Self = Self(1 << 2);
    pub const C: Self = Self(1 << 3);
    pub const ZBA: Self = Self(1 << 4);
    pub const ZBB: Self = Self(1 << 5);
    pub const ZBS: Self = Self(1 << 6);
    /// Requires C; `c.sext.b`, `c.zext.h` and `c.sext.h` also need Zbb and
    /// `c.mul` M. A Zcb form decodes to the operation it encodes.
    pub const ZCB: Self = Self(1 << 7);
    /// Requires C.
    pub const ZCMP: Self = Self(1 << 8);
    pub const ZICSR: Self = Self(1 << 9);
    /// Requires C. Its table jumps are named and not decoded: in a set
    /// with Zcmt, [`decode`] refuses one as [`Undecoded::TableJump`];
    /// without it, the same bits are [`Undecoded::Outside`].
    pub const ZCMT: Self = Self(1 << 10);
    pub const ZIFENCEI: Self = Self(1 << 11);
    /// RV32IMAC.
    pub const RV32IMAC: Self = Self::M.union(Self::A).union(Self::C);
    /// Every extension this crate decodes:
    /// `rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp` without Zcmt.
    pub const ALL: Self = Self::RV32IMAC
        .union(Self::F)
        .union(Self::ZICSR)
        .union(Self::ZIFENCEI)
        .union(Self::ZBA)
        .union(Self::ZBB)
        .union(Self::ZBS)
        .union(Self::ZCB)
        .union(Self::ZCMP);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// The `WIDTH` bits of `word` from bit `AT` up, one to eight of them, as a
/// byte: every field of an instruction is taken through here.
pub(crate) const fn field<const AT: u32, const WIDTH: u32>(word: u32) -> u8 {
    let (shift, mask) = const {
        match (AT.checked_add(WIDTH), 8_u32.checked_sub(WIDTH)) {
            (Some(end), Some(spare)) if WIDTH != 0 && end <= u32::BITS => (AT, u8::MAX >> spare),
            _ => panic!("an instruction field is one to eight bits inside its word"),
        }
    };
    let [low, ..] = (word >> shift).to_le_bytes();
    low & mask
}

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
}

/// Which trap a trap return ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrapReturn {
    /// `mret`.
    Machine,
    /// `sret`.
    Supervisor,
    /// `dret`, the end of debug mode.
    Debug,
}

impl Instruction {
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
            Self::Zifencei | Self::TrapReturn(_) => Registers::NONE,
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
            | Self::TrapReturn(_) => Memory::None,
        }
    }
}

impl fmt::Display for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Instruction::Unimp => f.write_str("unimp"),
            Instruction::I(base) => fmt::Display::fmt(&base.inst(), f),
            Instruction::M(multiply) => fmt::Display::fmt(&multiply.inst(), f),
            Instruction::A(atomic) => fmt::Display::fmt(&atomic.inst(), f),
            Instruction::F(float) => fmt::Display::fmt(float, f),
            Instruction::Zicsr(csr) => fmt::Display::fmt(csr, f),
            Instruction::Zba(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zbb(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zbs(integer) => fmt::Display::fmt(integer, f),
            Instruction::Zcmp(stack) => fmt::Display::fmt(stack, f),
            Instruction::Zifencei => f.write_str("fence.i"),
            Instruction::TrapReturn(TrapReturn::Machine) => f.write_str("mret"),
            Instruction::TrapReturn(TrapReturn::Supervisor) => f.write_str("sret"),
            Instruction::TrapReturn(TrapReturn::Debug) => f.write_str("dret"),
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
            Some(jump) if extensions.contains(Extensions::ZCMT.union(Extensions::C)) => {
                Undecoded::TableJump(jump)
            }
            Some(_) | None => Undecoded::Outside { length },
        });
    };
    let needs = match length {
        Length::Bits16 => needs.union(Extensions::C),
        Length::Bits32 => needs,
    };
    if extensions.contains(needs) {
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
    if bytes == [0, 0] || bytes == 0xc000_1073u32.to_le_bytes() {
        return Some((Instruction::Unimp, Extensions::NONE));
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
        return Some((Instruction::F(float), Extensions::F));
    }
    // The instruction's bytes as a word: a 16-bit encoding is its low half.
    let code = match length {
        Length::Bits16 => [low, high, 0, 0],
        Length::Bits32 => *bytes.first_chunk()?,
    };
    // C.ADDI16SP with a zero immediate is reserved; rv-asm 0.2.1 decodes it
    // as `addi sp, sp, 0`.
    if half == 0x6101 {
        return None;
    }
    let (inst, compressed) =
        rv_asm::Inst::decode(u32::from_le_bytes(code), rv_asm::Xlen::Rv32).ok()?;
    if (compressed == rv_asm::IsCompressed::Yes) != (length == Length::Bits16) {
        return None;
    }
    // rv-asm 0.2.1 zero-extends C.ANDI's six-bit immediate. Normalize here so
    // every consumer sees the ISA's signed immediate (C extension, integer ALU).
    let inst = match (length, inst) {
        (Length::Bits16, rv_asm::Inst::Andi { imm, dest, src1 }) => rv_asm::Inst::Andi {
            imm: rv_asm::Imm::new_i32((imm.as_u32() << 26).cast_signed() >> 26),
            dest,
            src1,
        },
        (_, inst) => inst,
    };
    base::of(inst)
}

#[cfg(test)]
mod tests;
