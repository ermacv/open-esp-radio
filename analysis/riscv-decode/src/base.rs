//! The RV32I base: its forms, their 32-bit encodings, their text and what
//! they read, write and do to memory. C's forms expand into these
//! ([`crate::compressed`]).
//!
//! SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA,
//! "RV32I Base Integer Instruction Set" (its instruction formats and the
//! table of RV32I opcodes) and "Memory Ordering Instructions" (`fence`).
use crate::effects::{Access, AccessKind, Extend, LoadWidth, Memory, Registers, Width};
use crate::fields::{Imm, bits, immediate};
use crate::float::Register;
use crate::flow::{Comparison, Flow, Link, Target, Trap};
use crate::value::{Computation, Input, Value};
use crate::{IntegerOp, Reg, register_name};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// An immediate shift's amount: 0 to 31, as RV32 shifts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShiftAmount(u8);

impl ShiftAmount {
    /// An amount of 0 to 31; none for a larger one.
    pub const fn new(amount: u32) -> Option<Self> {
        if amount < 32 {
            Some(Self(U8::<5>::field_u32::<0>(amount).get()))
        } else {
            None
        }
    }

    /// The amount.
    pub const fn get(self) -> u32 {
        u32::from_le_bytes([self.0, 0, 0, 0])
    }

    /// The five-bit amount of `word` at bit 20.
    const fn of(word: u32) -> Self {
        Self(U8::<5>::field_u32::<20>(word).get())
    }
}

/// A `fence`'s fields.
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
    pub dest: Reg,
    /// The `rs1` field, reserved: zero in every standard fence.
    pub src: Reg,
}

/// A fence's set: device input and output, memory reads and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FenceSet {
    pub device_input: bool,
    pub device_output: bool,
    pub memory_read: bool,
    pub memory_write: bool,
}

impl FenceSet {
    /// The set of the four bits of `word` from bit `AT` up: I, O, R, W
    /// from the highest.
    fn of<const AT: u32>(word: u32) -> Self {
        let set = U8::<4>::field_u32::<AT>(word).get();
        Self {
            device_input: set & 0b1000 != 0,
            device_output: set & 0b0100 != 0,
            memory_read: set & 0b0010 != 0,
            memory_write: set & 0b0001 != 0,
        }
    }

    /// The set's four bits, I, O, R, W from the highest: [`Self::of`]'s
    /// inverse, for the encoder.
    #[cfg(any(test, feature = "test-support"))]
    fn bits(self) -> u32 {
        u32::from(self.device_input) << 3
            | u32::from(self.device_output) << 2
            | u32::from(self.memory_read) << 1
            | u32::from(self.memory_write)
    }

    /// Reads and writes memory, whatever its device bits.
    const fn reads_and_writes_memory(self) -> bool {
        self.memory_read && self.memory_write
    }
}

impl Fence {
    /// `fence.tso`: mode `0b1000`, and both sets order memory reads and
    /// writes.
    const fn is_tso(self) -> bool {
        self.fm == 0b1000
            && self.pred.reads_and_writes_memory()
            && self.succ.reads_and_writes_memory()
    }

    /// Zihintpause's `pause`: `fence w,0` with its reserved fields zero.
    fn is_pause(self) -> bool {
        let none = FenceSet {
            device_input: false,
            device_output: false,
            memory_read: false,
            memory_write: false,
        };
        self.fm == 0
            && self.pred
                == FenceSet {
                    memory_write: true,
                    ..none
                }
            && self.succ == none
            && self.dest == Reg::ZERO
            && self.src == Reg::ZERO
    }
}

/// An RV32I base instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base {
    Lui {
        uimm: Imm,
        dest: Reg,
    },
    Auipc {
        uimm: Imm,
        dest: Reg,
    },
    Jal {
        offset: Imm,
        dest: Reg,
    },
    Jalr {
        offset: Imm,
        base: Reg,
        dest: Reg,
    },
    Beq {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Bne {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Blt {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Bge {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Bltu {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Bgeu {
        offset: Imm,
        src1: Reg,
        src2: Reg,
    },
    Lb {
        offset: Imm,
        dest: Reg,
        base: Reg,
    },
    Lbu {
        offset: Imm,
        dest: Reg,
        base: Reg,
    },
    Lh {
        offset: Imm,
        dest: Reg,
        base: Reg,
    },
    Lhu {
        offset: Imm,
        dest: Reg,
        base: Reg,
    },
    Lw {
        offset: Imm,
        dest: Reg,
        base: Reg,
    },
    Sb {
        offset: Imm,
        src: Reg,
        base: Reg,
    },
    Sh {
        offset: Imm,
        src: Reg,
        base: Reg,
    },
    Sw {
        offset: Imm,
        src: Reg,
        base: Reg,
    },
    Addi {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Slti {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Sltiu {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Xori {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Ori {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Andi {
        imm: Imm,
        dest: Reg,
        src1: Reg,
    },
    Add {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Sub {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Sll {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Slt {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Sltu {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Xor {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Srl {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Sra {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Or {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    And {
        dest: Reg,
        src1: Reg,
        src2: Reg,
    },
    Fence {
        fence: Fence,
    },
    Slli {
        shamt: ShiftAmount,
        dest: Reg,
        src1: Reg,
    },
    Srli {
        shamt: ShiftAmount,
        dest: Reg,
        src1: Reg,
    },
    Srai {
        shamt: ShiftAmount,
        dest: Reg,
        src1: Reg,
    },
    Ecall,
    Ebreak,
}

immediate! {
    /// The I-type immediate: bits 31:20, signed.
    imm_i, put_i, 12: (20, 12, 0)
}

immediate! {
    /// The S-type immediate: bits 31:25 and 11:7, signed.
    imm_s, put_s, 12: (25, 7, 5), (7, 5, 0)
}

immediate! {
    /// The B-type offset: bits 31, 7, 30:25 and 11:8 as 12, 11, 10:5 and
    /// 4:1, signed.
    imm_b, put_b, 13: (31, 1, 12), (7, 1, 11), (25, 6, 5), (8, 4, 1)
}

immediate! {
    /// The U-type immediate: bits 31:12 in place.
    imm_u, put_u, 32: (12, 20, 12)
}

immediate! {
    /// The J-type offset: bits 31, 30:21, 20 and 19:12 as 20, 10:1, 11 and
    /// 19:12, signed.
    imm_j, put_j, 21: (31, 1, 20), (21, 10, 1), (20, 1, 11), (12, 8, 12)
}

/// The base instruction a 32-bit `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<Base> {
    let dest = Reg::field::<7>(word);
    let src1 = Reg::field::<15>(word);
    let src2 = Reg::field::<20>(word);
    let funct3 = U8::<3>::field_u32::<12>(word).get();
    let funct7 = U8::<7>::field_u32::<25>(word).get();
    let base = src1;
    let form = match U8::<7>::field_u32::<0>(word).get() {
        0b011_0111 => Base::Lui {
            uimm: imm_u(word),
            dest,
        },
        0b001_0111 => Base::Auipc {
            uimm: imm_u(word),
            dest,
        },
        0b110_1111 => Base::Jal {
            offset: imm_j(word),
            dest,
        },
        0b110_0111 if funct3 == 0 => Base::Jalr {
            offset: imm_i(word),
            base,
            dest,
        },
        0b110_0011 => {
            let offset = imm_b(word);
            match funct3 {
                0b000 => Base::Beq { offset, src1, src2 },
                0b001 => Base::Bne { offset, src1, src2 },
                0b100 => Base::Blt { offset, src1, src2 },
                0b101 => Base::Bge { offset, src1, src2 },
                0b110 => Base::Bltu { offset, src1, src2 },
                0b111 => Base::Bgeu { offset, src1, src2 },
                _ => return None,
            }
        }
        0b000_0011 => {
            let offset = imm_i(word);
            match funct3 {
                0b000 => Base::Lb { offset, dest, base },
                0b001 => Base::Lh { offset, dest, base },
                0b010 => Base::Lw { offset, dest, base },
                0b100 => Base::Lbu { offset, dest, base },
                0b101 => Base::Lhu { offset, dest, base },
                _ => return None,
            }
        }
        0b010_0011 => {
            let (offset, src) = (imm_s(word), src2);
            match funct3 {
                0b000 => Base::Sb { offset, src, base },
                0b001 => Base::Sh { offset, src, base },
                0b010 => Base::Sw { offset, src, base },
                _ => return None,
            }
        }
        0b001_0011 => {
            let imm = imm_i(word);
            let shamt = ShiftAmount::of(word);
            match (funct3, funct7) {
                (0b000, _) => Base::Addi { imm, dest, src1 },
                (0b010, _) => Base::Slti { imm, dest, src1 },
                (0b011, _) => Base::Sltiu { imm, dest, src1 },
                (0b100, _) => Base::Xori { imm, dest, src1 },
                (0b110, _) => Base::Ori { imm, dest, src1 },
                (0b111, _) => Base::Andi { imm, dest, src1 },
                (0b001, 0b000_0000) => Base::Slli { shamt, dest, src1 },
                (0b101, 0b000_0000) => Base::Srli { shamt, dest, src1 },
                (0b101, 0b010_0000) => Base::Srai { shamt, dest, src1 },
                _ => return None,
            }
        }
        0b011_0011 => match (funct3, funct7) {
            (0b000, 0b000_0000) => Base::Add { dest, src1, src2 },
            (0b000, 0b010_0000) => Base::Sub { dest, src1, src2 },
            (0b001, 0b000_0000) => Base::Sll { dest, src1, src2 },
            (0b010, 0b000_0000) => Base::Slt { dest, src1, src2 },
            (0b011, 0b000_0000) => Base::Sltu { dest, src1, src2 },
            (0b100, 0b000_0000) => Base::Xor { dest, src1, src2 },
            (0b101, 0b000_0000) => Base::Srl { dest, src1, src2 },
            (0b101, 0b010_0000) => Base::Sra { dest, src1, src2 },
            (0b110, 0b000_0000) => Base::Or { dest, src1, src2 },
            (0b111, 0b000_0000) => Base::And { dest, src1, src2 },
            _ => return None,
        },
        // `fence` takes any value of its reserved fields (`fm`, `rd`,
        // `rs1`), as the ISA has implementations ignore them.
        0b000_1111 if funct3 == 0 => Base::Fence {
            fence: Fence {
                fm: U8::<4>::field_u32::<28>(word).get(),
                pred: FenceSet::of::<24>(word),
                succ: FenceSet::of::<20>(word),
                dest,
                src: src1,
            },
        },
        // ECALL and EBREAK: SYSTEM with funct3, rd and rs1 zero.
        0b111_0011 if funct3 == 0 && dest == Reg::ZERO && src1 == Reg::ZERO => {
            match bits::<20, 12, 0>(word) {
                0 => Base::Ecall,
                1 => Base::Ebreak,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(form)
}

/// The encoder of the tests that write programs: the one 32-bit word of
/// each form, its immediates written by the formats the decoding reads
/// ([`immediate!`]). It is held by the pinned `llvm-objdump`, not by this
/// crate's decoding alone (`tests::encoder`).
#[cfg(any(test, feature = "test-support"))]
impl Base {
    pub fn encode(self) -> u32 {
        use crate::fields::{place, register};
        let rd = register::<7>;
        let rs1 = register::<15>;
        let rs2 = register::<20>;
        let funct3 = place::<12, 3, 0>;
        let shift = |op: u32, funct7: u32, shamt: ShiftAmount, dest, src1| {
            0x13 | funct3(op)
                | place::<25, 7, 0>(funct7)
                | rd(dest)
                | rs1(src1)
                | place::<20, 5, 0>(shamt.get())
        };
        let branch =
            |op, offset, src1, src2| 0x63 | funct3(op) | rs1(src1) | rs2(src2) | put_b(offset);
        let load =
            |op, offset, dest, base| 0x03 | funct3(op) | rd(dest) | rs1(base) | put_i(offset);
        let store =
            |op, offset, src, base| 0x23 | funct3(op) | rs2(src) | rs1(base) | put_s(offset);
        let immediate = |op, imm, dest, src1| 0x13 | funct3(op) | rd(dest) | rs1(src1) | put_i(imm);
        let register_form = |op, funct7, dest, src1, src2| {
            0x33 | funct3(op) | place::<25, 7, 0>(funct7) | rd(dest) | rs1(src1) | rs2(src2)
        };
        match self {
            Self::Lui { uimm, dest } => 0x37 | rd(dest) | put_u(uimm),
            Self::Auipc { uimm, dest } => 0x17 | rd(dest) | put_u(uimm),
            Self::Jal { offset, dest } => 0x6f | rd(dest) | put_j(offset),
            Self::Jalr { offset, base, dest } => 0x67 | rd(dest) | rs1(base) | put_i(offset),
            Self::Beq { offset, src1, src2 } => branch(0, offset, src1, src2),
            Self::Bne { offset, src1, src2 } => branch(1, offset, src1, src2),
            Self::Blt { offset, src1, src2 } => branch(4, offset, src1, src2),
            Self::Bge { offset, src1, src2 } => branch(5, offset, src1, src2),
            Self::Bltu { offset, src1, src2 } => branch(6, offset, src1, src2),
            Self::Bgeu { offset, src1, src2 } => branch(7, offset, src1, src2),
            Self::Lb { offset, dest, base } => load(0, offset, dest, base),
            Self::Lh { offset, dest, base } => load(1, offset, dest, base),
            Self::Lw { offset, dest, base } => load(2, offset, dest, base),
            Self::Lbu { offset, dest, base } => load(4, offset, dest, base),
            Self::Lhu { offset, dest, base } => load(5, offset, dest, base),
            Self::Sb { offset, src, base } => store(0, offset, src, base),
            Self::Sh { offset, src, base } => store(1, offset, src, base),
            Self::Sw { offset, src, base } => store(2, offset, src, base),
            Self::Addi { imm, dest, src1 } => immediate(0, imm, dest, src1),
            Self::Slti { imm, dest, src1 } => immediate(2, imm, dest, src1),
            Self::Sltiu { imm, dest, src1 } => immediate(3, imm, dest, src1),
            Self::Xori { imm, dest, src1 } => immediate(4, imm, dest, src1),
            Self::Ori { imm, dest, src1 } => immediate(6, imm, dest, src1),
            Self::Andi { imm, dest, src1 } => immediate(7, imm, dest, src1),
            Self::Slli { shamt, dest, src1 } => shift(1, 0, shamt, dest, src1),
            Self::Srli { shamt, dest, src1 } => shift(5, 0, shamt, dest, src1),
            Self::Srai { shamt, dest, src1 } => shift(5, 0x20, shamt, dest, src1),
            Self::Add { dest, src1, src2 } => register_form(0, 0, dest, src1, src2),
            Self::Sub { dest, src1, src2 } => register_form(0, 0x20, dest, src1, src2),
            Self::Sll { dest, src1, src2 } => register_form(1, 0, dest, src1, src2),
            Self::Slt { dest, src1, src2 } => register_form(2, 0, dest, src1, src2),
            Self::Sltu { dest, src1, src2 } => register_form(3, 0, dest, src1, src2),
            Self::Xor { dest, src1, src2 } => register_form(4, 0, dest, src1, src2),
            Self::Srl { dest, src1, src2 } => register_form(5, 0, dest, src1, src2),
            Self::Sra { dest, src1, src2 } => register_form(5, 0x20, dest, src1, src2),
            Self::Or { dest, src1, src2 } => register_form(6, 0, dest, src1, src2),
            Self::And { dest, src1, src2 } => register_form(7, 0, dest, src1, src2),
            Self::Fence { fence } => {
                0x0f | rd(fence.dest)
                    | rs1(fence.src)
                    | place::<28, 4, 0>(u32::from(fence.fm))
                    | place::<24, 4, 0>(fence.pred.bits())
                    | place::<20, 4, 0>(fence.succ.bits())
            }
            Self::Ecall => 0x73,
            Self::Ebreak => 0x0010_0073,
        }
    }
}

impl fmt::Display for FenceSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bits = [
            (self.device_input, "i"),
            (self.device_output, "o"),
            (self.memory_read, "r"),
            (self.memory_write, "w"),
        ];
        let mut any = false;
        for (set, letter) in bits {
            if set {
                any = true;
                f.write_str(letter)?;
            }
        }
        if any { Ok(()) } else { f.write_str("0") }
    }
}

/// The text: the assembler's mnemonic and operands, with the aliases `j`,
/// `ret`, `nop`, `li`, `mv`, `fence.tso` and `pause`, immediates in
/// decimal and an upper immediate as its 20 bits.
impl fmt::Display for Base {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = register_name;
        let branch = |f: &mut fmt::Formatter<'_>, mnemonic, offset: Imm, src1, src2| {
            write!(
                f,
                "{mnemonic} {}, {}, {}",
                r(src1),
                r(src2),
                offset.as_i32()
            )
        };
        let memory = |f: &mut fmt::Formatter<'_>, mnemonic, register, offset: Imm, base| {
            write!(
                f,
                "{mnemonic} {}, {}({})",
                r(register),
                offset.as_i32(),
                r(base)
            )
        };
        let immediate = |f: &mut fmt::Formatter<'_>, mnemonic, dest, src1, imm: i32| {
            write!(f, "{mnemonic} {}, {}, {imm}", r(dest), r(src1))
        };
        let shift = |f: &mut fmt::Formatter<'_>, mnemonic, dest, src1, shamt: ShiftAmount| {
            write!(f, "{mnemonic} {}, {}, {}", r(dest), r(src1), shamt.get())
        };
        let register = |f: &mut fmt::Formatter<'_>, mnemonic, dest, src1, src2| {
            write!(f, "{mnemonic} {}, {}, {}", r(dest), r(src1), r(src2))
        };
        match *self {
            Self::Lui { uimm, dest } => write!(f, "lui {}, {}", r(dest), uimm.as_u32() >> 12),
            Self::Auipc { uimm, dest } => write!(f, "auipc {}, {}", r(dest), uimm.as_u32() >> 12),
            Self::Jal { offset, dest } if dest == Reg::ZERO => write!(f, "j {}", offset.as_i32()),
            Self::Jal { offset, dest } => write!(f, "jal {}, {}", r(dest), offset.as_i32()),
            Self::Jalr { offset, base, dest }
                if dest == Reg::ZERO && offset == Imm::ZERO && base == Reg::RA =>
            {
                f.write_str("ret")
            }
            Self::Jalr { offset, base, dest } => {
                write!(f, "jalr {}, {}({})", r(dest), offset.as_i32(), r(base))
            }
            Self::Beq { offset, src1, src2 } => branch(f, "beq", offset, src1, src2),
            Self::Bne { offset, src1, src2 } => branch(f, "bne", offset, src1, src2),
            Self::Blt { offset, src1, src2 } => branch(f, "blt", offset, src1, src2),
            Self::Bge { offset, src1, src2 } => branch(f, "bge", offset, src1, src2),
            Self::Bltu { offset, src1, src2 } => branch(f, "bltu", offset, src1, src2),
            Self::Bgeu { offset, src1, src2 } => branch(f, "bgeu", offset, src1, src2),
            Self::Lb { offset, dest, base } => memory(f, "lb", dest, offset, base),
            Self::Lbu { offset, dest, base } => memory(f, "lbu", dest, offset, base),
            Self::Lh { offset, dest, base } => memory(f, "lh", dest, offset, base),
            Self::Lhu { offset, dest, base } => memory(f, "lhu", dest, offset, base),
            Self::Lw { offset, dest, base } => memory(f, "lw", dest, offset, base),
            Self::Sb { offset, src, base } => memory(f, "sb", src, offset, base),
            Self::Sh { offset, src, base } => memory(f, "sh", src, offset, base),
            Self::Sw { offset, src, base } => memory(f, "sw", src, offset, base),
            Self::Addi { imm, dest, src1 }
                if dest == Reg::ZERO && src1 == Reg::ZERO && imm == Imm::ZERO =>
            {
                f.write_str("nop")
            }
            Self::Addi { imm, dest, src1 } if src1 == Reg::ZERO => {
                write!(f, "li {}, {}", r(dest), imm.as_i32())
            }
            Self::Addi { imm, dest, src1 } if imm == Imm::ZERO => {
                write!(f, "mv {}, {}", r(dest), r(src1))
            }
            Self::Addi { imm, dest, src1 } => immediate(f, "addi", dest, src1, imm.as_i32()),
            Self::Slti { imm, dest, src1 } => immediate(f, "slti", dest, src1, imm.as_i32()),
            Self::Sltiu { imm, dest, src1 } => immediate(f, "sltiu", dest, src1, imm.as_i32()),
            Self::Xori { imm, dest, src1 } => immediate(f, "xori", dest, src1, imm.as_i32()),
            Self::Ori { imm, dest, src1 } => immediate(f, "ori", dest, src1, imm.as_i32()),
            Self::Andi { imm, dest, src1 } => immediate(f, "andi", dest, src1, imm.as_i32()),
            Self::Slli { shamt, dest, src1 } => shift(f, "slli", dest, src1, shamt),
            Self::Srli { shamt, dest, src1 } => shift(f, "srli", dest, src1, shamt),
            Self::Srai { shamt, dest, src1 } => shift(f, "srai", dest, src1, shamt),
            Self::Add { dest, src1, src2 } => register(f, "add", dest, src1, src2),
            Self::Sub { dest, src1, src2 } => register(f, "sub", dest, src1, src2),
            Self::Sll { dest, src1, src2 } => register(f, "sll", dest, src1, src2),
            Self::Slt { dest, src1, src2 } => register(f, "slt", dest, src1, src2),
            Self::Sltu { dest, src1, src2 } => register(f, "sltu", dest, src1, src2),
            Self::Xor { dest, src1, src2 } => register(f, "xor", dest, src1, src2),
            Self::Srl { dest, src1, src2 } => register(f, "srl", dest, src1, src2),
            Self::Sra { dest, src1, src2 } => register(f, "sra", dest, src1, src2),
            Self::Or { dest, src1, src2 } => register(f, "or", dest, src1, src2),
            Self::And { dest, src1, src2 } => register(f, "and", dest, src1, src2),
            Self::Fence { fence } if fence.is_tso() => f.write_str("fence.tso"),
            Self::Fence { fence } if fence.is_pause() => f.write_str("pause"),
            Self::Fence { fence } => write!(f, "fence {},{}", fence.pred, fence.succ),
            Self::Ecall => f.write_str("ecall"),
            Self::Ebreak => f.write_str("ebreak"),
        }
    }
}

impl Base {
    /// Where control goes after the form.
    pub fn flow(self) -> Flow {
        let branch = |comparison, left, right, offset| Flow::Branch {
            comparison,
            left,
            right,
            offset,
        };
        match self {
            Self::Jal { offset, dest } => Flow::Jump {
                target: Target::Direct { offset },
                link: Link::of(dest),
            },
            Self::Jalr { offset, base, dest }
                if dest == Reg::ZERO
                    && offset == Imm::ZERO
                    && matches!(base, Reg::RA | Reg::T0) =>
            {
                Flow::Return { through: base }
            }
            Self::Jalr { offset, base, dest } => Flow::Jump {
                target: Target::Indirect { base, offset },
                link: Link::of(dest),
            },
            Self::Beq { offset, src1, src2 } => branch(Comparison::Equal, src1, src2, offset),
            Self::Bne { offset, src1, src2 } => branch(Comparison::NotEqual, src1, src2, offset),
            Self::Blt { offset, src1, src2 } => branch(Comparison::Less, src1, src2, offset),
            Self::Bge { offset, src1, src2 } => {
                branch(Comparison::GreaterOrEqual, src1, src2, offset)
            }
            Self::Bltu { offset, src1, src2 } => {
                branch(Comparison::LessUnsigned, src1, src2, offset)
            }
            Self::Bgeu { offset, src1, src2 } => {
                branch(Comparison::GreaterOrEqualUnsigned, src1, src2, offset)
            }
            Self::Ecall => Flow::Trap(Trap::EnvironmentCall),
            Self::Ebreak => Flow::Trap(Trap::Breakpoint),
            Self::Lui { .. }
            | Self::Auipc { .. }
            | Self::Lb { .. }
            | Self::Lbu { .. }
            | Self::Lh { .. }
            | Self::Lhu { .. }
            | Self::Lw { .. }
            | Self::Sb { .. }
            | Self::Sh { .. }
            | Self::Sw { .. }
            | Self::Addi { .. }
            | Self::Slti { .. }
            | Self::Sltiu { .. }
            | Self::Xori { .. }
            | Self::Ori { .. }
            | Self::Andi { .. }
            | Self::Slli { .. }
            | Self::Srli { .. }
            | Self::Srai { .. }
            | Self::Add { .. }
            | Self::Sub { .. }
            | Self::Sll { .. }
            | Self::Slt { .. }
            | Self::Sltu { .. }
            | Self::Xor { .. }
            | Self::Srl { .. }
            | Self::Sra { .. }
            | Self::Or { .. }
            | Self::And { .. }
            | Self::Fence { .. } => Flow::Next,
        }
    }

    /// The registers the instruction reads: its sources, a jump's or an
    /// access's base, a store's value. `fence`'s reserved `rs1` is no
    /// source: implementations ignore it.
    pub fn reads(self) -> Registers {
        let one = Registers::integer;
        let two = |a: Reg, b: Reg| Registers::integer(a).union(Registers::integer(b));
        match self {
            Self::Jalr { base, .. }
            | Self::Lb { base, .. }
            | Self::Lbu { base, .. }
            | Self::Lh { base, .. }
            | Self::Lhu { base, .. }
            | Self::Lw { base, .. } => one(base),
            Self::Sb { src, base, .. }
            | Self::Sh { src, base, .. }
            | Self::Sw { src, base, .. } => two(src, base),
            Self::Beq { src1, src2, .. }
            | Self::Bne { src1, src2, .. }
            | Self::Blt { src1, src2, .. }
            | Self::Bge { src1, src2, .. }
            | Self::Bltu { src1, src2, .. }
            | Self::Bgeu { src1, src2, .. }
            | Self::Add { src1, src2, .. }
            | Self::Sub { src1, src2, .. }
            | Self::Sll { src1, src2, .. }
            | Self::Slt { src1, src2, .. }
            | Self::Sltu { src1, src2, .. }
            | Self::Xor { src1, src2, .. }
            | Self::Srl { src1, src2, .. }
            | Self::Sra { src1, src2, .. }
            | Self::Or { src1, src2, .. }
            | Self::And { src1, src2, .. } => two(src1, src2),
            Self::Addi { src1, .. }
            | Self::Slti { src1, .. }
            | Self::Sltiu { src1, .. }
            | Self::Xori { src1, .. }
            | Self::Ori { src1, .. }
            | Self::Andi { src1, .. }
            | Self::Slli { src1, .. }
            | Self::Srli { src1, .. }
            | Self::Srai { src1, .. } => one(src1),
            Self::Lui { .. }
            | Self::Auipc { .. }
            | Self::Jal { .. }
            | Self::Fence { .. }
            | Self::Ecall
            | Self::Ebreak => Registers::NONE,
        }
    }

    /// The registers the instruction writes: its destination, if it has
    /// one.
    pub const fn writes(self) -> Registers {
        match self {
            Self::Lui { dest, .. }
            | Self::Auipc { dest, .. }
            | Self::Jal { dest, .. }
            | Self::Jalr { dest, .. }
            | Self::Lb { dest, .. }
            | Self::Lbu { dest, .. }
            | Self::Lh { dest, .. }
            | Self::Lhu { dest, .. }
            | Self::Lw { dest, .. }
            | Self::Addi { dest, .. }
            | Self::Slti { dest, .. }
            | Self::Sltiu { dest, .. }
            | Self::Xori { dest, .. }
            | Self::Ori { dest, .. }
            | Self::Andi { dest, .. }
            | Self::Slli { dest, .. }
            | Self::Srli { dest, .. }
            | Self::Srai { dest, .. }
            | Self::Add { dest, .. }
            | Self::Sub { dest, .. }
            | Self::Sll { dest, .. }
            | Self::Slt { dest, .. }
            | Self::Sltu { dest, .. }
            | Self::Xor { dest, .. }
            | Self::Srl { dest, .. }
            | Self::Sra { dest, .. }
            | Self::Or { dest, .. }
            | Self::And { dest, .. } => Registers::integer(dest),
            Self::Beq { .. }
            | Self::Bne { .. }
            | Self::Blt { .. }
            | Self::Bge { .. }
            | Self::Bltu { .. }
            | Self::Bgeu { .. }
            | Self::Sb { .. }
            | Self::Sh { .. }
            | Self::Sw { .. }
            | Self::Fence { .. }
            | Self::Ecall
            | Self::Ebreak => Registers::NONE,
        }
    }

    /// The instruction's memory access: a load or a store.
    pub fn memory(self) -> Memory {
        let access = |base: Reg, offset: Imm, kind| {
            Memory::Access(Access {
                base,
                displacement: offset.as_i32(),
                kind,
            })
        };
        let load = |dest: Reg, width| AccessKind::Load {
            into: Register::Integer(dest),
            width,
        };
        let store = |src: Reg, width| AccessKind::Store {
            from: Register::Integer(src),
            width,
        };
        match self {
            Self::Lb { offset, dest, base } => {
                access(base, offset, load(dest, LoadWidth::Byte(Extend::Sign)))
            }
            Self::Lbu { offset, dest, base } => {
                access(base, offset, load(dest, LoadWidth::Byte(Extend::Zero)))
            }
            Self::Lh { offset, dest, base } => {
                access(base, offset, load(dest, LoadWidth::Half(Extend::Sign)))
            }
            Self::Lhu { offset, dest, base } => {
                access(base, offset, load(dest, LoadWidth::Half(Extend::Zero)))
            }
            Self::Lw { offset, dest, base } => access(base, offset, load(dest, LoadWidth::Word)),
            Self::Sb { offset, src, base } => access(base, offset, store(src, Width::Byte)),
            Self::Sh { offset, src, base } => access(base, offset, store(src, Width::Half)),
            Self::Sw { offset, src, base } => access(base, offset, store(src, Width::Word)),
            Self::Lui { .. }
            | Self::Auipc { .. }
            | Self::Jal { .. }
            | Self::Jalr { .. }
            | Self::Beq { .. }
            | Self::Bne { .. }
            | Self::Blt { .. }
            | Self::Bge { .. }
            | Self::Bltu { .. }
            | Self::Bgeu { .. }
            | Self::Addi { .. }
            | Self::Slti { .. }
            | Self::Sltiu { .. }
            | Self::Xori { .. }
            | Self::Ori { .. }
            | Self::Andi { .. }
            | Self::Slli { .. }
            | Self::Srli { .. }
            | Self::Srai { .. }
            | Self::Add { .. }
            | Self::Sub { .. }
            | Self::Sll { .. }
            | Self::Slt { .. }
            | Self::Sltu { .. }
            | Self::Xor { .. }
            | Self::Srl { .. }
            | Self::Sra { .. }
            | Self::Or { .. }
            | Self::And { .. }
            | Self::Fence { .. }
            | Self::Ecall
            | Self::Ebreak => Memory::None,
        }
    }
}

impl Base {
    /// What the form computes into its destination: an operation of its
    /// sources, a `lui`'s constant or an `auipc`'s address. A link, an
    /// access, a branch, a fence and a trap compute none.
    pub fn value(self) -> Value {
        let r = |op, dest, src1, src2| Value::One(Computation::registers(op, dest, src1, src2));
        let i = |op, dest, src1, imm: Imm| {
            Value::One(Computation::immediate(op, dest, src1, imm.as_u32()))
        };
        let shift = |op, dest, src1, shamt: ShiftAmount| {
            Value::One(Computation::immediate(op, dest, src1, shamt.get()))
        };
        match self {
            Self::Lui { uimm, dest } => Value::One(Computation {
                op: IntegerOp::Add,
                dest,
                left: Input::Immediate(uimm.as_u32()),
                right: Input::Immediate(0),
            }),
            Self::Auipc { uimm, dest } => Value::One(Computation {
                op: IntegerOp::Add,
                dest,
                left: Input::Pc,
                right: Input::Immediate(uimm.as_u32()),
            }),
            Self::Addi { imm, dest, src1 } => i(IntegerOp::Add, dest, src1, imm),
            Self::Slti { imm, dest, src1 } => i(IntegerOp::Lt, dest, src1, imm),
            Self::Sltiu { imm, dest, src1 } => i(IntegerOp::Ltu, dest, src1, imm),
            Self::Xori { imm, dest, src1 } => i(IntegerOp::Xor, dest, src1, imm),
            Self::Ori { imm, dest, src1 } => i(IntegerOp::Or, dest, src1, imm),
            Self::Andi { imm, dest, src1 } => i(IntegerOp::And, dest, src1, imm),
            Self::Slli { shamt, dest, src1 } => shift(IntegerOp::Shl, dest, src1, shamt),
            Self::Srli { shamt, dest, src1 } => shift(IntegerOp::Shr, dest, src1, shamt),
            Self::Srai { shamt, dest, src1 } => shift(IntegerOp::Sar, dest, src1, shamt),
            Self::Add { dest, src1, src2 } => r(IntegerOp::Add, dest, src1, src2),
            Self::Sub { dest, src1, src2 } => r(IntegerOp::Sub, dest, src1, src2),
            Self::Slt { dest, src1, src2 } => r(IntegerOp::Lt, dest, src1, src2),
            Self::Sltu { dest, src1, src2 } => r(IntegerOp::Ltu, dest, src1, src2),
            Self::Xor { dest, src1, src2 } => r(IntegerOp::Xor, dest, src1, src2),
            Self::Or { dest, src1, src2 } => r(IntegerOp::Or, dest, src1, src2),
            Self::And { dest, src1, src2 } => r(IntegerOp::And, dest, src1, src2),
            Self::Sll { dest, src1, src2 } => r(IntegerOp::Shl, dest, src1, src2),
            Self::Srl { dest, src1, src2 } => r(IntegerOp::Shr, dest, src1, src2),
            Self::Sra { dest, src1, src2 } => r(IntegerOp::Sar, dest, src1, src2),
            Self::Jal { .. }
            | Self::Jalr { .. }
            | Self::Beq { .. }
            | Self::Bne { .. }
            | Self::Blt { .. }
            | Self::Bge { .. }
            | Self::Bltu { .. }
            | Self::Bgeu { .. }
            | Self::Lb { .. }
            | Self::Lbu { .. }
            | Self::Lh { .. }
            | Self::Lhu { .. }
            | Self::Lw { .. }
            | Self::Sb { .. }
            | Self::Sh { .. }
            | Self::Sw { .. }
            | Self::Fence { .. }
            | Self::Ecall
            | Self::Ebreak => Value::None,
        }
    }

    /// The form's fence, if it is one.
    pub const fn fence(self) -> Option<Fence> {
        match self {
            Self::Fence { fence } => Some(fence),
            _ => None,
        }
    }
}
