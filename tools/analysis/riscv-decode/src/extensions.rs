//! RV32 bit-manipulation (Zba, Zbb, Zbs), code-size (Zcb, Zcmp) and CSR
//! access (Zicsr) encodings, which the pinned rv-asm 0.2.1 does not decode.
//!
//! Zcmp occupies the 16-bit encoding
//! space rv-asm reads as C.FSDSP, and Zcb the reserved space of quadrants 0
//! and 1, so those spaces are classified here before rv-asm sees them. Zcmt
//! table jumps need the `jvt` CSR and stay unsupported.
//! Encodings: <https://docs.riscv.org/reference/isa/unpriv/b-st-ext.html> and
//! <https://docs.riscv.org/reference/isa/unpriv/zc.html> and
//! <https://docs.riscv.org/reference/isa/unpriv/zicsr.html>.
use crate::Reg;
use crate::base::{Base, Multiply};
use crate::effects::{Direction, Memory, Registers, StackAccess};
use crate::fields::Imm;
use crate::{Extensions, Instruction, Operand, field};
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

/// A Zba operation: `shNadd`, the left operand shifted by N, plus the
/// right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddressOp {
    ShiftAdd1,
    ShiftAdd2,
    ShiftAdd3,
}

/// A Zbb operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BasicOp {
    /// Logic with an inverted right operand.
    AndNot,
    OrNot,
    XorNot,
    Min,
    Minu,
    Max,
    Maxu,
    RotateLeft,
    RotateRight,
    CountLeadingZeros,
    CountTrailingZeros,
    PopCount,
    SignExtendByte,
    SignExtendHalf,
    /// `zext.h`: the left operand's low half.
    ZeroExtendHalf,
    OrCombineBytes,
    ByteReverse,
}

/// A Zbs operation on the bit the right operand names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SingleBitOp {
    Set,
    Clear,
    Invert,
    Extract,
}

/// A Zcmp form: the stack forms have no 32-bit counterpart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Stack {
    /// `cm.push`: store the listed registers below `sp`, then lower `sp`.
    Push { list: RegisterList, adjustment: u32 },
    /// `cm.pop`, `cm.popret` and `cm.popretz`: raise `sp` after loading the
    /// listed registers; the returning forms zero `a0` when asked and return
    /// through `ra`.
    Pop {
        list: RegisterList,
        adjustment: u32,
        ret: Option<bool>,
    },
    /// `cm.mvsa01`: two saved registers take `a0` and `a1`.
    MoveToSaved { first: Reg, second: Reg },
    /// `cm.mva01s`: `a0` and `a1` take two saved registers.
    MoveFromSaved { first: Reg, second: Reg },
}

/// `csrrw`, `csrrs`, `csrrc` and their immediate forms: `dest` takes the
/// old value of `csr`, which `source` then writes, sets or clears.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Csr {
    pub op: CsrOp,
    pub dest: Reg,
    pub source: Operand,
    pub csr: u16,
}

impl Csr {
    /// Whether the access writes its CSR: a write always does, even one
    /// whose `dest` is `x0`; a set or a clear does unless its source is
    /// `x0` or the immediate 0.
    ///
    /// SOURCE: the unprivileged ISA, Zicsr, "CSR Instructions": "For both
    /// CSRRS and CSRRC, if rs1=x0, then the instruction will not write to
    /// the CSR at all"; "For CSRRSI and CSRRCI, if the uimm[4:0] field is
    /// zero, then these instructions will not write to the CSR".
    pub const fn writes_csr(self) -> bool {
        !matches!(
            (self.op, self.source),
            (
                CsrOp::Set | CsrOp::Clear,
                Operand::Register(Reg::ZERO) | Operand::Immediate(0)
            )
        )
    }
}

impl<Op> Integer<Op> {
    /// The registers the instruction writes: its destination.
    pub const fn writes(&self) -> Registers {
        Registers::integer(self.dest)
    }
}

impl Csr {
    /// The registers the access writes: its destination, which takes the
    /// CSR's old value.
    pub const fn writes(self) -> Registers {
        Registers::integer(self.dest)
    }
}

impl Stack {
    /// The registers the form writes.
    ///
    /// SOURCE: the unprivileged ISA, Zcmp: `cm.push` lowers `sp`; `cm.pop`
    /// loads its list and raises `sp`, `cm.popretz` also zeroes `a0`, and
    /// the returning forms write no register by their jump; `cm.mvsa01`
    /// writes its two saved registers, `cm.mva01s` `a0` and `a1`.
    pub fn writes(self) -> Registers {
        let sp = Registers::integer(Reg::SP);
        match self {
            Self::Push { .. } => sp,
            Self::Pop { list, ret, .. } => {
                let zeroed = match ret {
                    Some(true) => Registers::integer(Reg::A0),
                    Some(false) | None => Registers::NONE,
                };
                list_registers(list)
                    .map(Registers::integer)
                    .fold(sp.union(zeroed), Registers::union)
            }
            Self::MoveToSaved { first, second } => {
                Registers::integer(first).union(Registers::integer(second))
            }
            Self::MoveFromSaved { .. } => {
                Registers::integer(Reg::A0).union(Registers::integer(Reg::A1))
            }
        }
    }

    /// The form's memory accesses: the stack forms' list, the moves none.
    pub const fn memory(self) -> Memory {
        match self {
            Self::Push { list, adjustment } => Memory::Stack(StackAccess {
                list,
                adjustment,
                direction: Direction::Push,
            }),
            Self::Pop {
                list, adjustment, ..
            } => Memory::Stack(StackAccess {
                list,
                adjustment,
                direction: Direction::Pop,
            }),
            Self::MoveToSaved { .. } | Self::MoveFromSaved { .. } => Memory::None,
        }
    }
}

/// How a Zicsr access changes its CSR.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CsrOp {
    Write,
    Set,
    Clear,
}

/// How a word falls into the extension spaces.
pub(crate) enum Classified {
    /// The instruction and the extensions its encoding needs beside the
    /// base and, for a 16-bit encoding, C.
    Found(Instruction, Extensions),
    /// A Zcmt table jump: named, not decoded.
    TableJump(TableJump),
    /// Inside a space this module owns but not a supported encoding.
    Reserved,
    /// Not an extension encoding; the base decoder applies.
    Base,
}

/// The saved registers `s0`..`s11`, in their order.
const SAVED: [Reg; 12] = [
    Reg::constant::<8>(),
    Reg::constant::<9>(),
    Reg::constant::<18>(),
    Reg::constant::<19>(),
    Reg::constant::<20>(),
    Reg::constant::<21>(),
    Reg::constant::<22>(),
    Reg::constant::<23>(),
    Reg::constant::<24>(),
    Reg::constant::<25>(),
    Reg::constant::<26>(),
    Reg::constant::<27>(),
];

/// Zcmp's three-bit saved-register field at bit `AT`: `s0`..`s7`.
fn saved_prime<const AT: u32>(word: u32) -> Reg {
    match field::<AT, 3>(word) {
        0 => Reg::constant::<8>(),
        1 => Reg::constant::<9>(),
        2 => Reg::constant::<18>(),
        3 => Reg::constant::<19>(),
        4 => Reg::constant::<20>(),
        5 => Reg::constant::<21>(),
        6 => Reg::constant::<22>(),
        _ => Reg::constant::<23>(),
    }
}

/// The registers a Zcmp stack form stores or loads: `ra` alone, or `ra` and
/// the saved registers from `s0` to the one the variant names. No list ends
/// at `s10`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum RegisterList {
    Ra,
    S0,
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
    S7,
    S8,
    S9,
    S11,
}

impl RegisterList {
    /// The list the four-bit `rlist` field of `word` names; the values
    /// below 4 name none.
    const fn of(word: u32) -> Option<Self> {
        Some(match field::<4, 4>(word) {
            4 => Self::Ra,
            5 => Self::S0,
            6 => Self::S1,
            7 => Self::S2,
            8 => Self::S3,
            9 => Self::S4,
            10 => Self::S5,
            11 => Self::S6,
            12 => Self::S7,
            13 => Self::S8,
            14 => Self::S9,
            15 => Self::S11,
            _ => return None,
        })
    }

    /// The saved registers the list names besides `ra`.
    const fn saved(self) -> usize {
        match self {
            Self::Ra => 0,
            Self::S0 => 1,
            Self::S1 => 2,
            Self::S2 => 3,
            Self::S3 => 4,
            Self::S4 => 5,
            Self::S5 => 6,
            Self::S6 => 7,
            Self::S7 => 8,
            Self::S8 => 9,
            Self::S9 => 10,
            Self::S11 => 12,
        }
    }

    /// The stack adjustment of the list with the two-bit `spimm` field of
    /// `word`: the frame the registers need, rounded to the 16-byte stack
    /// alignment, and up to three further 16-byte blocks.
    const fn adjustment(self, word: u32) -> u32 {
        let [none, one, two, three] = match self {
            Self::Ra | Self::S0 | Self::S1 | Self::S2 => [16, 32, 48, 64],
            Self::S3 | Self::S4 | Self::S5 | Self::S6 => [32, 48, 64, 80],
            Self::S7 | Self::S8 | Self::S9 => [48, 64, 80, 96],
            Self::S11 => [64, 80, 96, 112],
        };
        match field::<2, 2>(word) {
            0 => none,
            1 => one,
            2 => two,
            _ => three,
        }
    }

    /// The assembler's register-list syntax.
    const fn name(self) -> &'static str {
        match self {
            Self::Ra => "{ra}",
            Self::S0 => "{ra, s0}",
            Self::S1 => "{ra, s0-s1}",
            Self::S2 => "{ra, s0-s2}",
            Self::S3 => "{ra, s0-s3}",
            Self::S4 => "{ra, s0-s4}",
            Self::S5 => "{ra, s0-s5}",
            Self::S6 => "{ra, s0-s6}",
            Self::S7 => "{ra, s0-s7}",
            Self::S8 => "{ra, s0-s8}",
            Self::S9 => "{ra, s0-s9}",
            Self::S11 => "{ra, s0-s11}",
        }
    }
}

/// Registers of a Zcmp list in the order the specification stores them from
/// the top of the frame down: the last saved register first, `ra` last.
pub fn list_registers(list: RegisterList) -> impl Iterator<Item = Reg> {
    SAVED
        .into_iter()
        .take(list.saved())
        .rev()
        .chain(core::iter::once(Reg::RA))
}

/// Classify one instruction's bytes, `length` long.
pub(crate) fn classify(bytes: &[u8], length: crate::Length) -> Classified {
    let found = match length {
        crate::Length::Bits16 => bytes
            .first_chunk()
            .map(|half| compressed(u16::from_le_bytes(*half))),
        crate::Length::Bits32 => {
            bytes
                .first_chunk()
                .map(|raw| match word(u32::from_le_bytes(*raw)) {
                    Some((instruction, needs)) => Classified::Found(instruction, needs),
                    None => Classified::Base,
                })
        }
    };
    found.unwrap_or(Classified::Base)
}

fn compressed(half: u16) -> Classified {
    let word = u32::from(half);
    let found = |instruction, needs| Classified::Found(instruction, needs);
    let zcb = |instruction| found(instruction, Extensions::ZCB);
    match (field::<0, 2>(word), field::<13, 3>(word)) {
        // Zcb loads and stores: the base loads and stores they encode.
        (0, 4) => {
            let (base, register) = (Reg::prime::<7>(word), Reg::prime::<2>(word));
            let (bit5, bit6) = (field::<5, 1>(word), field::<6, 1>(word));
            let byte = Imm::new_u32(u32::from(bit6 | (bit5 << 1)));
            let half = Imm::new_u32(u32::from(bit5 << 1));
            let load_store = |form| zcb(Instruction::I(form));
            match field::<10, 6>(word) {
                0b100000 => load_store(Base::Lbu {
                    offset: byte,
                    dest: register,
                    base,
                }),
                0b100001 if bit6 == 0 => load_store(Base::Lhu {
                    offset: half,
                    dest: register,
                    base,
                }),
                0b100001 => load_store(Base::Lh {
                    offset: half,
                    dest: register,
                    base,
                }),
                0b100010 => load_store(Base::Sb {
                    offset: byte,
                    src: register,
                    base,
                }),
                0b100011 if bit6 == 0 => load_store(Base::Sh {
                    offset: half,
                    src: register,
                    base,
                }),
                _ => Classified::Reserved,
            }
        }
        // Zcb arithmetic; other quadrant-1 funct3=4 forms are base C.
        (1, 4) if field::<10, 6>(word) == 0b100111 => {
            let dest = Reg::prime::<7>(word);
            let basic = |op| {
                found(
                    Instruction::Zbb(Integer {
                        op,
                        dest,
                        left: dest,
                        right: Operand::Immediate(0),
                    }),
                    Extensions::ZCB.union(Extensions::ZBB),
                )
            };
            let (rd, rs2) = (dest, Reg::prime::<2>(word));
            match (field::<5, 2>(word), field::<2, 3>(word)) {
                (3, 0) => zcb(Instruction::I(Base::Andi {
                    imm: Imm::new_i32(0xff),
                    dest: rd,
                    src1: rd,
                })),
                (3, 1) => basic(BasicOp::SignExtendByte),
                (3, 2) => basic(BasicOp::ZeroExtendHalf),
                (3, 3) => basic(BasicOp::SignExtendHalf),
                (3, 5) => zcb(Instruction::I(Base::Xori {
                    imm: Imm::new_i32(-1),
                    dest: rd,
                    src1: rd,
                })),
                (2, _) => found(
                    Instruction::M(Multiply::Mul {
                        dest: rd,
                        src1: rd,
                        src2: rs2,
                    }),
                    Extensions::ZCB.union(Extensions::M),
                ),
                _ => Classified::Reserved,
            }
        }
        // Zcmp and Zcmt.
        (2, 5) => {
            let zcmp = |stack| found(Instruction::Zcmp(stack), Extensions::ZCMP);
            let frame = RegisterList::of(word).map(|list| (list, list.adjustment(word)));
            let stack = |form: Option<Stack>| form.map_or(Classified::Reserved, zcmp);
            let pop = |ret| {
                stack(frame.map(|(list, adjustment)| Stack::Pop {
                    list,
                    adjustment,
                    ret,
                }))
            };
            match (
                field::<8, 5>(word),
                field::<10, 6>(word),
                field::<5, 2>(word),
            ) {
                (0b11000, ..) => {
                    stack(frame.map(|(list, adjustment)| Stack::Push { list, adjustment }))
                }
                (0b11010, ..) => pop(None),
                (0b11100, ..) => pop(Some(true)),
                (0b11110, ..) => pop(Some(false)),
                (_, 0b101011, 1) if field::<7, 3>(word) != field::<2, 3>(word) => {
                    zcmp(Stack::MoveToSaved {
                        first: saved_prime::<7>(word),
                        second: saved_prime::<2>(word),
                    })
                }
                (_, 0b101011, 3) => zcmp(Stack::MoveFromSaved {
                    first: saved_prime::<7>(word),
                    second: saved_prime::<2>(word),
                }),
                (_, 0b101000, _) => Classified::TableJump(TableJump {
                    index: field::<2, 8>(word),
                }),
                _ => Classified::Reserved,
            }
        }
        _ => Classified::Base,
    }
}

/// A Zcmt table jump: `cm.jt` or `cm.jalt`, a jump or a call through the
/// table whose base the CSR `jvt` holds. This crate names it and decodes
/// it into no instruction.
///
/// SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA
/// (version 20250508), "Zcmt" (`cm.jt`, `cm.jalt`): one 16-bit encoding in
/// quadrant 2 with `funct3` 101 and bits 12:10 000, the table's index in
/// bits 9:2; an index below 32 is `cm.jt`, from 32 `cm.jalt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TableJump {
    pub index: u8,
}

impl TableJump {
    /// Whether it links `ra`: `cm.jalt`.
    pub const fn links(self) -> bool {
        self.index >= 32
    }
}

/// The table jump `bytes` encode, if they encode one.
pub(crate) fn table_jump(bytes: &[u8], length: crate::Length) -> Option<TableJump> {
    match classify(bytes, length) {
        Classified::TableJump(jump) => Some(jump),
        Classified::Found(..) | Classified::Reserved | Classified::Base => None,
    }
}

/// The twelve bits of a CSR's number, the word's highest.
const fn csr(word: u32) -> u16 {
    let [low, high, ..] = (word >> 20).to_le_bytes();
    u16::from_le_bytes([low, high])
}

/// A Zba, Zbb, Zbs, Zicsr or Zifencei word, or a trap return, with the
/// extension it needs.
fn word(word: u32) -> Option<(Instruction, Extensions)> {
    // SOURCE: the privileged ISA, "Trap-Return Instructions": MRET and SRET
    // are SYSTEM with funct3 PRIV and rd and rs1 zero, funct12 0x302 and
    // 0x102; the debug specification, "Debug Mode": DRET is funct12 0x7b2.
    // Privileged instructions need no unprivileged extension.
    let trap_return = match word {
        0x3020_0073 => Some(crate::TrapReturn::Machine),
        0x1020_0073 => Some(crate::TrapReturn::Supervisor),
        0x7b20_0073 => Some(crate::TrapReturn::Debug),
        _ => None,
    };
    if let Some(trap_return) = trap_return {
        return Some((Instruction::TrapReturn(trap_return), Extensions::NONE));
    }
    let dest = Reg::field::<7>(word);
    let funct3 = field::<12, 3>(word);
    let left = Reg::field::<15>(word);
    let rs2 = field::<20, 5>(word);
    let funct7 = field::<25, 7>(word);
    let register = Operand::Register(Reg::field::<20>(word));
    let shamt = Operand::Immediate(u32::from(rs2));
    let none = Operand::Immediate(0);
    let address = |op| {
        Some((
            Instruction::Zba(Integer {
                op,
                dest,
                left,
                right: register,
            }),
            Extensions::ZBA,
        ))
    };
    let basic = |op, right| {
        Some((
            Instruction::Zbb(Integer {
                op,
                dest,
                left,
                right,
            }),
            Extensions::ZBB,
        ))
    };
    let bit = |op, right| {
        Some((
            Instruction::Zbs(Integer {
                op,
                dest,
                left,
                right,
            }),
            Extensions::ZBS,
        ))
    };
    use BasicOp::*;
    match (field::<0, 7>(word), funct7, funct3) {
        (0x33, 0x10, 2) => address(AddressOp::ShiftAdd1),
        (0x33, 0x10, 4) => address(AddressOp::ShiftAdd2),
        (0x33, 0x10, 6) => address(AddressOp::ShiftAdd3),
        (0x33, 0x20, 7) => basic(AndNot, register),
        (0x33, 0x20, 6) => basic(OrNot, register),
        (0x33, 0x20, 4) => basic(XorNot, register),
        (0x33, 0x05, 4) => basic(Min, register),
        (0x33, 0x05, 5) => basic(Minu, register),
        (0x33, 0x05, 6) => basic(Max, register),
        (0x33, 0x05, 7) => basic(Maxu, register),
        (0x33, 0x30, 1) => basic(RotateLeft, register),
        (0x33, 0x30, 5) => basic(RotateRight, register),
        (0x33, 0x04, 4) if rs2 == 0 => basic(ZeroExtendHalf, none),
        (0x33, 0x14, 1) => bit(SingleBitOp::Set, register),
        (0x33, 0x24, 1) => bit(SingleBitOp::Clear, register),
        (0x33, 0x34, 1) => bit(SingleBitOp::Invert, register),
        (0x33, 0x24, 5) => bit(SingleBitOp::Extract, register),
        (0x13, 0x30, 1) => match rs2 {
            0 => basic(CountLeadingZeros, none),
            1 => basic(CountTrailingZeros, none),
            2 => basic(PopCount, none),
            4 => basic(SignExtendByte, none),
            5 => basic(SignExtendHalf, none),
            _ => None,
        },
        (0x13, 0x14, 1) => bit(SingleBitOp::Set, shamt),
        (0x13, 0x24, 1) => bit(SingleBitOp::Clear, shamt),
        (0x13, 0x34, 1) => bit(SingleBitOp::Invert, shamt),
        (0x13, 0x24, 5) => bit(SingleBitOp::Extract, shamt),
        (0x13, 0x30, 5) => basic(RotateRight, shamt),
        (0x13, 0x14, 5) if rs2 == 7 => basic(OrCombineBytes, none),
        (0x13, 0x34, 5) if rs2 == 0x18 => basic(ByteReverse, none),
        (0x73, _, 1..=3 | 5..=7) => Some((
            Instruction::Zicsr(Csr {
                op: match funct3 & 3 {
                    1 => CsrOp::Write,
                    2 => CsrOp::Set,
                    _ => CsrOp::Clear,
                },
                dest,
                source: if funct3 & 4 == 0 {
                    Operand::Register(left)
                } else {
                    Operand::Immediate(u32::from(left.number()))
                },
                csr: csr(word),
            }),
            Extensions::ZICSR,
        )),
        // SOURCE: the unprivileged ISA, Zifencei: `fence.i` is MISC-MEM with
        // funct3 001. "The unused fields in the FENCE.I instruction,
        // imm[11:0], rs1, and rd, are reserved for finer-grain fences in
        // future extensions. For forward compatibility, base implementations
        // shall ignore these fields": any value of them is `fence.i`.
        (0x0f, _, 1) => Some((Instruction::Zifencei, Extensions::ZIFENCEI)),
        _ => None,
    }
}

const ABI: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

/// The ABI name of integer register `register` (`x0`..`x31`).
pub fn register_name(register: Reg) -> &'static str {
    ABI[register.get()]
}

/// `mnemonic dest, left[, right]`: an integer form's text; a unary
/// operation prints no right operand.
fn integer(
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

impl fmt::Display for Integer<AddressOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mnemonic = match self.op {
            AddressOp::ShiftAdd1 => "sh1add",
            AddressOp::ShiftAdd2 => "sh2add",
            AddressOp::ShiftAdd3 => "sh3add",
        };
        integer(f, mnemonic, false, self.dest, self.left, self.right)
    }
}

impl fmt::Display for Integer<BasicOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use BasicOp::*;
        let immediate = matches!(self.right, Operand::Immediate(_));
        let (mnemonic, unary) = match self.op {
            AndNot => ("andn", false),
            OrNot => ("orn", false),
            XorNot => ("xnor", false),
            Min => ("min", false),
            Minu => ("minu", false),
            Max => ("max", false),
            Maxu => ("maxu", false),
            RotateLeft => ("rol", false),
            RotateRight if immediate => ("rori", false),
            RotateRight => ("ror", false),
            CountLeadingZeros => ("clz", true),
            CountTrailingZeros => ("ctz", true),
            PopCount => ("cpop", true),
            SignExtendByte => ("sext.b", true),
            SignExtendHalf => ("sext.h", true),
            ZeroExtendHalf => ("zext.h", true),
            OrCombineBytes => ("orc.b", true),
            ByteReverse => ("rev8", true),
        };
        integer(f, mnemonic, unary, self.dest, self.left, self.right)
    }
}

impl fmt::Display for Integer<SingleBitOp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let immediate = matches!(self.right, Operand::Immediate(_));
        let mnemonic = match (self.op, immediate) {
            (SingleBitOp::Set, true) => "bseti",
            (SingleBitOp::Set, false) => "bset",
            (SingleBitOp::Clear, true) => "bclri",
            (SingleBitOp::Clear, false) => "bclr",
            (SingleBitOp::Invert, true) => "binvi",
            (SingleBitOp::Invert, false) => "binv",
            (SingleBitOp::Extract, true) => "bexti",
            (SingleBitOp::Extract, false) => "bext",
        };
        integer(f, mnemonic, false, self.dest, self.left, self.right)
    }
}

impl fmt::Display for Csr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            op,
            dest,
            source,
            csr,
        } = *self;
        let mnemonic = match op {
            CsrOp::Write => "csrrw",
            CsrOp::Set => "csrrs",
            CsrOp::Clear => "csrrc",
        };
        match source {
            Operand::Register(r) => write!(
                f,
                "{mnemonic} {}, {csr:#x}, {}",
                register_name(dest),
                register_name(r)
            ),
            Operand::Immediate(v) => {
                write!(f, "{mnemonic}i {}, {csr:#x}, {v}", register_name(dest))
            }
        }
    }
}

impl fmt::Display for Stack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Stack::Push { list, adjustment } => {
                write!(f, "cm.push {}, -{adjustment}", list.name())
            }
            Stack::Pop {
                list,
                adjustment,
                ret,
            } => {
                let kind = match ret {
                    None => "cm.pop",
                    Some(false) => "cm.popret",
                    Some(true) => "cm.popretz",
                };
                write!(f, "{kind} {}, {adjustment}", list.name())
            }
            Stack::MoveToSaved { first, second } => write!(
                f,
                "cm.mvsa01 {}, {}",
                register_name(first),
                register_name(second)
            ),
            Stack::MoveFromSaved { first, second } => write!(
                f,
                "cm.mva01s {}, {}",
                register_name(first),
                register_name(second)
            ),
        }
    }
}

#[cfg(test)]
mod tests;
