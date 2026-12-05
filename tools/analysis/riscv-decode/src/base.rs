//! The RV32I base, the M extension and the A extension, each its own type.
//!
//! rv-asm 0.2.1 decodes all three into one `Inst`, which also admits the
//! RV64 forms. Here its RV32 forms are translated once into three types,
//! with the same variant and field names, so that a reader's `match` names
//! the extension it handles. The translation back gives rv-asm's assembler
//! text unchanged.
use crate::Extensions;
use rv_asm::{AmoOp, AmoOrdering, Fence, Imm, Inst, Reg};

/// An immediate shift's amount: 0 to 31, as RV32 shifts. rv-asm keeps it
/// as an `Imm`, which also holds RV64's 32 to 63; such a form is RV64's
/// and is no `Base`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShiftAmount(u8);

impl ShiftAmount {
    /// The amount `imm` holds, if RV32 shifts by it.
    const fn of(imm: Imm) -> Option<Self> {
        let amount = imm.as_u32();
        let [low, _, _, _] = amount.to_le_bytes();
        if amount < 32 { Some(Self(low)) } else { None }
    }

    /// An amount of 0 to 31; none for a larger one.
    pub const fn new(amount: u32) -> Option<Self> {
        Self::of(Imm::new_u32(amount))
    }

    /// The amount.
    pub const fn get(self) -> u32 {
        u32::from_le_bytes([self.0, 0, 0, 0])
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
            const fn of(inst: Inst) -> Option<Self> {
                match inst {
                    $(Inst::$variant { $($field),* } => Some(Self::$variant { $($field),* }),)*
                    $($(Inst::$shift { imm, dest, src1 } => match ShiftAmount::of(imm) {
                        Some(shamt) => Some(Self::$shift { shamt, dest, src1 }),
                        None => None,
                    },)*)?
                    $($(Inst::$unit => Some(Self::$unit),)*)?
                    _ => None,
                }
            }

            /// rv-asm's form of the instruction, for its assembler text.
            pub(crate) const fn inst(self) -> Inst {
                match self {
                    $(Self::$variant { $($field),* } => Inst::$variant { $($field),* },)*
                    $($(Self::$shift { shamt, dest, src1 } => Inst::$shift {
                        imm: Imm::new_u32(shamt.get()),
                        dest,
                        src1,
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
pub(crate) const fn of(inst: Inst) -> Option<(crate::Instruction, Extensions)> {
    if let Some(base) = Base::of(inst) {
        return Some((crate::Instruction::I(base), Extensions::NONE));
    }
    if let Some(multiply) = Multiply::of(inst) {
        return Some((crate::Instruction::M(multiply), Extensions::M));
    }
    match Atomic::of(inst) {
        Some(atomic) => Some((crate::Instruction::A(atomic), Extensions::A)),
        None => None,
    }
}
