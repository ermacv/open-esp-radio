//! The RV32I base, the M extension and the A extension, each its own type.
//!
//! rv-asm 0.2.1 decodes all three into one `Inst`, which also admits the
//! RV64 forms. Here its RV32 forms are translated once into three types,
//! with the same variant and field names and this crate's fields
//! ([`crate::fields`]), so that a reader's `match` names the extension it
//! handles. The translation back gives rv-asm's assembler text unchanged.
//! The translation leaves when this crate decodes the forms itself.
use crate::Extensions;
use crate::Reg;
use crate::effects::{Access, AccessKind, Extend, LoadWidth, Memory, Registers, Width};
use crate::fields::{AmoOp, AmoOrdering, Fence, FenceSet, Imm};
use crate::float::Register;
use rv_asm::Inst;

/// An immediate shift's amount: 0 to 31, as RV32 shifts. An `Imm` also
/// holds RV64's 32 to 63; such a form is RV64's and is no `Base`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShiftAmount(u8);

impl ShiftAmount {
    /// The amount `amount` is, if RV32 shifts by it.
    const fn of(amount: u64) -> Option<Self> {
        let [low, _, _, _, _, _, _, _] = amount.to_le_bytes();
        if amount < 32 { Some(Self(low)) } else { None }
    }

    /// An amount of 0 to 31; none for a larger one.
    pub const fn new(amount: u32) -> Option<Self> {
        Self::of(amount as u64)
    }

    /// The amount.
    pub const fn get(self) -> u32 {
        u32::from_le_bytes([self.0, 0, 0, 0])
    }
}

/// A field of an rv-asm form and of this crate's: the same value, or for a
/// register this crate's type made from rv-asm's.
trait Field: Sized {
    type Asm;
    fn from_asm(asm: Self::Asm) -> Self;
    fn to_asm(self) -> Self::Asm;
}

/// rv-asm's register, `Reg(pub u8)`, which its decoder makes from a
/// five-bit field: this module is the one boundary to it, and the field's
/// value is the residue of its number by 32.
impl Field for Reg {
    type Asm = rv_asm::Reg;
    fn from_asm(asm: rv_asm::Reg) -> Self {
        Reg::field::<0>(u32::from(asm.0))
    }
    fn to_asm(self) -> rv_asm::Reg {
        rv_asm::Reg(self.number())
    }
}

/// rv-asm's immediate holds RV64's 64 bits; an RV32 form's is its low 32.
impl Field for Imm {
    type Asm = rv_asm::Imm;
    fn from_asm(asm: rv_asm::Imm) -> Self {
        Imm::new_u32(asm.as_u32())
    }
    fn to_asm(self) -> rv_asm::Imm {
        rv_asm::Imm::new_u32(self.as_u32())
    }
}

impl Field for FenceSet {
    type Asm = rv_asm::FenceSet;
    fn from_asm(asm: rv_asm::FenceSet) -> Self {
        let rv_asm::FenceSet {
            device_input,
            device_output,
            memory_read,
            memory_write,
        } = asm;
        Self {
            device_input,
            device_output,
            memory_read,
            memory_write,
        }
    }
    fn to_asm(self) -> rv_asm::FenceSet {
        let Self {
            device_input,
            device_output,
            memory_read,
            memory_write,
        } = self;
        rv_asm::FenceSet {
            device_input,
            device_output,
            memory_read,
            memory_write,
        }
    }
}

impl Field for Fence {
    type Asm = rv_asm::Fence;
    fn from_asm(asm: rv_asm::Fence) -> Self {
        Self {
            fm: asm.fm,
            pred: Field::from_asm(asm.pred),
            succ: Field::from_asm(asm.succ),
            dest: Field::from_asm(asm.dest),
            src: Field::from_asm(asm.src),
        }
    }
    fn to_asm(self) -> rv_asm::Fence {
        rv_asm::Fence {
            fm: self.fm,
            pred: self.pred.to_asm(),
            succ: self.succ.to_asm(),
            dest: self.dest.to_asm(),
            src: self.src.to_asm(),
        }
    }
}

impl Field for AmoOrdering {
    type Asm = rv_asm::AmoOrdering;
    fn from_asm(asm: rv_asm::AmoOrdering) -> Self {
        match asm {
            rv_asm::AmoOrdering::Relaxed => Self::Relaxed,
            rv_asm::AmoOrdering::Acquire => Self::Acquire,
            rv_asm::AmoOrdering::Release => Self::Release,
            rv_asm::AmoOrdering::SeqCst => Self::SeqCst,
        }
    }
    fn to_asm(self) -> rv_asm::AmoOrdering {
        match self {
            Self::Relaxed => rv_asm::AmoOrdering::Relaxed,
            Self::Acquire => rv_asm::AmoOrdering::Acquire,
            Self::Release => rv_asm::AmoOrdering::Release,
            Self::SeqCst => rv_asm::AmoOrdering::SeqCst,
        }
    }
}

impl Field for AmoOp {
    type Asm = rv_asm::AmoOp;
    fn from_asm(asm: rv_asm::AmoOp) -> Self {
        match asm {
            rv_asm::AmoOp::Swap => Self::Swap,
            rv_asm::AmoOp::Add => Self::Add,
            rv_asm::AmoOp::Xor => Self::Xor,
            rv_asm::AmoOp::And => Self::And,
            rv_asm::AmoOp::Or => Self::Or,
            rv_asm::AmoOp::Min => Self::Min,
            rv_asm::AmoOp::Max => Self::Max,
            rv_asm::AmoOp::Minu => Self::Minu,
            rv_asm::AmoOp::Maxu => Self::Maxu,
        }
    }
    fn to_asm(self) -> rv_asm::AmoOp {
        match self {
            Self::Swap => rv_asm::AmoOp::Swap,
            Self::Add => rv_asm::AmoOp::Add,
            Self::Xor => rv_asm::AmoOp::Xor,
            Self::And => rv_asm::AmoOp::And,
            Self::Or => rv_asm::AmoOp::Or,
            Self::Min => rv_asm::AmoOp::Min,
            Self::Max => rv_asm::AmoOp::Max,
            Self::Minu => rv_asm::AmoOp::Minu,
            Self::Maxu => rv_asm::AmoOp::Maxu,
        }
    }
}

/// One type of rv-asm forms: each variant with its fields, translated into
/// and out of `Inst` by name.
macro_rules! forms {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($variant:ident { $($field:ident: $type:ty),* $(,)? }),* $(,)?
        }
        $(shifts { $($shift:ident),* $(,)? })?
        $(units { $($unit:ident),* $(,)? })?
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant { $($field: $type),* },)*
            $($($shift { shamt: ShiftAmount, dest: Reg, src1: Reg },)*)?
            $($($unit,)*)?
        }

        impl $name {
            /// The form `inst` is, if it is one of this type's.
            fn of(inst: Inst) -> Option<Self> {
                match inst {
                    $(Inst::$variant { $($field),* } => Some(Self::$variant {
                        $($field: <$type as Field>::from_asm($field)),*
                    }),)*
                    $($(Inst::$shift { imm, dest, src1 } => Some(Self::$shift {
                        shamt: ShiftAmount::of(imm.as_u64())?,
                        dest: Field::from_asm(dest),
                        src1: Field::from_asm(src1),
                    }),)*)?
                    $($(Inst::$unit => Some(Self::$unit),)*)?
                    _ => None,
                }
            }

            /// rv-asm's form of the instruction, for its assembler text.
            pub(crate) fn inst(self) -> Inst {
                match self {
                    $(Self::$variant { $($field),* } => Inst::$variant {
                        $($field: Field::to_asm($field)),*
                    },)*
                    $($(Self::$shift { shamt, dest, src1 } => Inst::$shift {
                        imm: rv_asm::Imm::new_u32(shamt.get()),
                        dest: Field::to_asm(dest),
                        src1: Field::to_asm(src1),
                    },)*)?
                    $($(Self::$unit => Inst::$unit,)*)?
                }
            }
        }

        /// rv-asm's own form, whose fields have no `Debug` of their own.
        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                core::fmt::Debug::fmt(&self.inst(), f)
            }
        }
    };
}

forms! {
    /// An RV32I base instruction.
    Base {
        Lui { uimm: Imm, dest: Reg },
        Auipc { uimm: Imm, dest: Reg },
        Jal { offset: Imm, dest: Reg },
        Jalr { offset: Imm, base: Reg, dest: Reg },
        Beq { offset: Imm, src1: Reg, src2: Reg },
        Bne { offset: Imm, src1: Reg, src2: Reg },
        Blt { offset: Imm, src1: Reg, src2: Reg },
        Bge { offset: Imm, src1: Reg, src2: Reg },
        Bltu { offset: Imm, src1: Reg, src2: Reg },
        Bgeu { offset: Imm, src1: Reg, src2: Reg },
        Lb { offset: Imm, dest: Reg, base: Reg },
        Lbu { offset: Imm, dest: Reg, base: Reg },
        Lh { offset: Imm, dest: Reg, base: Reg },
        Lhu { offset: Imm, dest: Reg, base: Reg },
        Lw { offset: Imm, dest: Reg, base: Reg },
        Sb { offset: Imm, src: Reg, base: Reg },
        Sh { offset: Imm, src: Reg, base: Reg },
        Sw { offset: Imm, src: Reg, base: Reg },
        Addi { imm: Imm, dest: Reg, src1: Reg },
        Slti { imm: Imm, dest: Reg, src1: Reg },
        Sltiu { imm: Imm, dest: Reg, src1: Reg },
        Xori { imm: Imm, dest: Reg, src1: Reg },
        Ori { imm: Imm, dest: Reg, src1: Reg },
        Andi { imm: Imm, dest: Reg, src1: Reg },
        Add { dest: Reg, src1: Reg, src2: Reg },
        Sub { dest: Reg, src1: Reg, src2: Reg },
        Sll { dest: Reg, src1: Reg, src2: Reg },
        Slt { dest: Reg, src1: Reg, src2: Reg },
        Sltu { dest: Reg, src1: Reg, src2: Reg },
        Xor { dest: Reg, src1: Reg, src2: Reg },
        Srl { dest: Reg, src1: Reg, src2: Reg },
        Sra { dest: Reg, src1: Reg, src2: Reg },
        Or { dest: Reg, src1: Reg, src2: Reg },
        And { dest: Reg, src1: Reg, src2: Reg },
        Fence { fence: Fence },
    }
    shifts { Slli, Srli, Srai }
    units { Ecall, Ebreak }
}

forms! {
    /// An M-extension instruction: integer multiplication and division.
    Multiply {
        Mul { dest: Reg, src1: Reg, src2: Reg },
        Mulh { dest: Reg, src1: Reg, src2: Reg },
        Mulhsu { dest: Reg, src1: Reg, src2: Reg },
        Mulhu { dest: Reg, src1: Reg, src2: Reg },
        Div { dest: Reg, src1: Reg, src2: Reg },
        Divu { dest: Reg, src1: Reg, src2: Reg },
        Rem { dest: Reg, src1: Reg, src2: Reg },
        Remu { dest: Reg, src1: Reg, src2: Reg },
    }
}

forms! {
    /// An A-extension instruction: a reserved load, a conditional store or
    /// an atomic memory operation, each on a word.
    Atomic {
        LrW { order: AmoOrdering, dest: Reg, addr: Reg },
        ScW { order: AmoOrdering, dest: Reg, addr: Reg, src: Reg },
        AmoW { order: AmoOrdering, op: AmoOp, dest: Reg, addr: Reg, src: Reg },
    }
}

/// The instruction an RV32 form of rv-asm is, with the extension its
/// encoding needs beside the base: none for an RV64 form.
pub(crate) fn of(inst: Inst) -> Option<(crate::Instruction, Extensions)> {
    if let Some(base) = Base::of(inst) {
        return Some((crate::Instruction::I(base), Extensions::NONE));
    }
    if let Some(multiply) = Multiply::of(inst) {
        return Some((crate::Instruction::M(multiply), Extensions::M));
    }
    Atomic::of(inst).map(|atomic| (crate::Instruction::A(atomic), Extensions::A))
}

impl Base {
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
                dest, addr, src, ..
            } => (
                addr,
                AccessKind::Atomic {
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
