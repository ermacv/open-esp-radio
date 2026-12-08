//! RV32 instruction lifting. Compressed forms are expanded by the pinned decoder.
use super::*;
use oer_tools_analysis_riscv_decode::{
    AddressOp, Atomic, BasicOp, Integer, Multiply, SingleBitOp, list_registers,
};
impl FunctionSemantics for RiscvDecoder {
    fn branch(&self, bytes: &[u8]) -> Option<(BranchTest, Operand, Operand)> {
        let (Instruction::I(inst), _) = decode_instruction(bytes)? else {
            return None;
        };
        let (test, a, b) = match inst {
            Base::Beq { src1, src2, .. } => (BranchTest::Eq, src1, src2),
            Base::Bne { src1, src2, .. } => (BranchTest::Ne, src1, src2),
            Base::Blt { src1, src2, .. } => (BranchTest::Lt, src1, src2),
            Base::Bge { src1, src2, .. } => (BranchTest::Ge, src1, src2),
            Base::Bltu { src1, src2, .. } => (BranchTest::Ltu, src1, src2),
            Base::Bgeu { src1, src2, .. } => (BranchTest::Geu, src1, src2),
            _ => return None,
        };
        Some((
            test,
            Operand::Register(a.number()),
            Operand::Register(b.number()),
        ))
    }

    fn lift(&self, bytes: &[u8]) -> Lifted {
        Lifted::one(match decode_instruction(bytes) {
            Some((Instruction::Unimp, _)) => SemanticOp::None,
            Some((Instruction::I(base), _)) => lift_base(base),
            Some((Instruction::M(multiply), _)) => lift_multiply(multiply),
            Some((Instruction::A(atomic), _)) => lift_atomic(atomic),
            Some((Instruction::F(float), _)) => lift_float(float),
            Some((Instruction::Zba(integer), _)) => lift_integer(address_op(integer.op), integer),
            Some((Instruction::Zbb(integer), _)) => lift_basic(integer),
            Some((Instruction::Zbs(integer), _)) => lift_integer(bit_op(integer.op), integer),
            Some((Instruction::Zcmp(stack), _)) => return lift_stack(stack),
            // `fence.i` orders instruction fetches: no register and no
            // memory of the model changes.
            Some((Instruction::Zifencei, _)) => SemanticOp::None,
            // A trap return writes no register of the model; it ends the
            // path ([`InstructionFlow::TrapReturn`]).
            Some((Instruction::TrapReturn(_), _)) => SemanticOp::None,
            None => SemanticOp::Unsupported,
            // A CSR access's only integer-register effect is the old CSR
            // value, outside the integer model.
            Some((Instruction::Zicsr(csr), _)) => SemanticOp::Opaque {
                dest: csr.dest.number(),
            },
        })
    }

    fn value_relocation(&self, r: &FunctionRelocation, operation: SemanticOp) -> ValueRelocation {
        let store = matches!(
            operation,
            SemanticOp::Memory {
                kind: MemoryKind::Store | MemoryKind::FloatStore,
                ..
            }
        );
        let kind = rv32::kind(r.relocation_type);
        let low = matches!(kind.role, Role::AbsoluteLow | Role::PcRelativeLow);
        if low && kind.field == rv32::Field::Store && !store
            || low
                && kind.field == rv32::Field::Immediate
                && !matches!(
                    operation,
                    SemanticOp::Integer {
                        op: IntegerOp::Add,
                        right: Operand::Immediate(_),
                        ..
                    } | SemanticOp::Memory {
                        kind: MemoryKind::Load | MemoryKind::FloatLoad,
                        ..
                    }
                )
        {
            return ValueRelocation::Unsupported;
        }
        match kind.role {
            Role::Hint | Role::Branch | Role::Jump => ValueRelocation::Ignore,
            Role::Call => ValueRelocation::CallUpper,
            Role::AbsoluteHigh => ValueRelocation::UpperAbsolute,
            Role::PcRelativeHigh => ValueRelocation::UpperPcRelative,
            Role::AbsoluteLow => ValueRelocation::LowerAbsolute,
            Role::PcRelativeLow => ValueRelocation::LowerPcRelative,
            Role::Word | Role::Other => ValueRelocation::Unsupported,
        }
    }
}

/// The registers of the longest Zcmp list, `{ra, s0-s11}`.
const LONGEST_LIST: usize = 13;

// A returning pop of the longest list is its loads, the zeroed `a0`, the
// raised `sp` and the return: every form fits a `Lifted`.
const _: () = {
    if LONGEST_LIST + 3 > MAX_STEPS {
        panic!("a Zcmp form has more steps than a lifted instruction holds")
    }
};

/// A Zcmp form as the plain operations its specification performs, in its
/// order.
///
/// SOURCE: the RISC-V Code Size Reduction (Zc) specification v1.0, Zcmp,
/// the pseudo-code of each instruction:
/// - `cm.push`: `addr = sp - 4`; for `i` in 27, 26, ..., 8, 1, each listed
///   `x[i]` is stored by `sw x[i], 0(addr)` and `addr -= 4`; then
///   `sp -= stack_adj`;
/// - `cm.pop`: `addr = sp + stack_adj - 4`; the same order of registers,
///   each loaded by `lw x[i], 0(addr)` and `addr -= 4`; then
///   `sp += stack_adj`;
/// - `cm.popretz`: as `cm.pop`, with `li a0, 0` after the loads and before
///   `sp += stack_adj`, then `ret`;
/// - `cm.popret`: as `cm.pop`, then `ret`;
/// - `cm.mvsa01 r1s', r2s'`: `x[r1s'] = x[10]; x[r2s'] = x[11]`;
/// - `cm.mva01s r1s', r2s'`: `x[10] = x[r1s']; x[11] = x[r2s']`.
///
/// The registers 27 down to 8 and then 1 are the list's from its last saved
/// register down to `ra` ([`list_registers`]); `stack_adj` is the decoded
/// `adjustment`. `ret` is `jalr x0, 0(ra)`, which writes no register.
fn lift_stack(stack: Stack) -> Lifted {
    use Operand::{Immediate as Imm, Register as Reg};
    let sp = oer_tools_analysis_riscv_decode::Reg::SP.number();
    let word = |kind, displacement: i32, register: u8| SemanticOp::Memory {
        kind,
        base: sp,
        displacement,
        width: 4,
        dest: (kind == MemoryKind::Load).then_some(register),
        source: (kind == MemoryKind::Store).then_some(register),
        swap: false,
        signed: false,
    };
    let copy = |dest: u8, source: u8| SemanticOp::Integer {
        op: IntegerOp::Add,
        dest,
        left: Reg(source),
        right: Imm(0),
    };
    // `sp` moved by `by`, a two's-complement immediate as `addi` holds it.
    let move_sp = |by: u32| SemanticOp::Integer {
        op: IntegerOp::Add,
        dest: sp,
        left: Reg(sp),
        right: Imm(by),
    };
    // The list's words, the first at `top - 4`, each next one word lower:
    // at most 13 words below a top of at most 112 bytes.
    let words = |list, kind, top: u32| {
        list_registers(list)
            .zip((1..).map(move |k: u32| top.wrapping_sub(k.wrapping_mul(4)).cast_signed()))
            .map(move |(register, at)| word(kind, at, register.number()))
    };
    let a0 = oer_tools_analysis_riscv_decode::Reg::A0.number();
    let a1 = oer_tools_analysis_riscv_decode::Reg::A1.number();
    match stack {
        Stack::Push { list, adjustment } => Lifted::steps_of(
            words(list, MemoryKind::Store, 0)
                .chain(core::iter::once(move_sp(adjustment.wrapping_neg()))),
        ),
        Stack::Pop {
            list,
            adjustment,
            ret,
        } => {
            let zero = match ret {
                Some(true) => Some(copy(a0, 0)),
                Some(false) | None => None,
            };
            let ret = ret.map(|_| SemanticOp::Link { dest: 0 });
            Lifted::steps_of(
                words(list, MemoryKind::Load, adjustment)
                    .chain(zero)
                    .chain(core::iter::once(move_sp(adjustment)))
                    .chain(ret),
            )
        }
        Stack::MoveToSaved { first, second } => {
            Lifted::steps_of([copy(first.number(), a0), copy(second.number(), a1)])
        }
        Stack::MoveFromSaved { first, second } => {
            Lifted::steps_of([copy(a0, first.number()), copy(a1, second.number())])
        }
    }
}

/// An RV32I operation: compressed forms are the operations they encode.
fn lift_base(base: Base) -> SemanticOp {
    use Operand::{Immediate as Imm, Register as Reg};
    match base {
        Base::Lui { uimm, dest } => SemanticOp::Upper {
            dest: dest.number(),
            value: uimm.as_u32(),
            pc_relative: false,
        },
        Base::Auipc { uimm, dest } => SemanticOp::Upper {
            dest: dest.number(),
            value: uimm.as_u32(),
            pc_relative: true,
        },
        Base::Jal { dest, .. } | Base::Jalr { dest, .. } => SemanticOp::Link {
            dest: dest.number(),
        },
        Base::Addi { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Add,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Slti { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Lt,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Sltiu { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Ltu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Xori { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Xor,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Ori { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Or,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Andi { imm, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::And,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(imm.as_u32()),
        },
        Base::Slli { shamt, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Shl,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(shamt.get()),
        },
        Base::Srli { shamt, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Shr,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(shamt.get()),
        },
        Base::Srai { shamt, dest, src1 } => SemanticOp::Integer {
            op: IntegerOp::Sar,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Imm(shamt.get()),
        },
        Base::Add { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Add,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Sub { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Sub,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Slt { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Lt,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Sltu { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Ltu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Xor { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Xor,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Or { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Or,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::And { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::And,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Sll { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Shl,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Srl { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Shr,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Sra { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Sar,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Base::Lb { offset, dest, base } => SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 1,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: true,
        },
        Base::Lbu { offset, dest, base } => SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 1,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: false,
        },
        Base::Lh { offset, dest, base } => SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 2,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: true,
        },
        Base::Lhu { offset, dest, base } => SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 2,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: false,
        },
        Base::Lw { offset, dest, base } => SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 4,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: false,
        },
        Base::Sb { offset, src, base } => SemanticOp::Memory {
            kind: MemoryKind::Store,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 1,
            dest: None,
            source: Some(src.number()),
            swap: false,
            signed: false,
        },
        Base::Sh { offset, src, base } => SemanticOp::Memory {
            kind: MemoryKind::Store,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 2,
            dest: None,
            source: Some(src.number()),
            swap: false,
            signed: false,
        },
        Base::Sw { offset, src, base } => SemanticOp::Memory {
            kind: MemoryKind::Store,
            base: base.number(),
            displacement: offset.as_i32(),
            width: 4,
            dest: None,
            source: Some(src.number()),
            swap: false,
            signed: false,
        },
        Base::Beq { .. }
        | Base::Bne { .. }
        | Base::Blt { .. }
        | Base::Bge { .. }
        | Base::Bltu { .. }
        | Base::Bgeu { .. } => SemanticOp::None,
        Base::Fence { fence } => {
            let bits = |s: oer_tools_analysis_riscv_decode::FenceSet| {
                u8::from(s.device_input) * 8
                    + u8::from(s.device_output) * 4
                    + u8::from(s.memory_read) * 2
                    + u8::from(s.memory_write)
            };
            SemanticOp::Fence {
                fm: fence.fm,
                predecessor: bits(fence.pred),
                successor: bits(fence.succ),
            }
        }
        Base::Ecall | Base::Ebreak => SemanticOp::Unsupported,
    }
}

/// An M operation.
fn lift_multiply(multiply: Multiply) -> SemanticOp {
    use Operand::Register as Reg;
    match multiply {
        Multiply::Mul { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Mul,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Mulh { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Mulh,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Mulhsu { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Mulhsu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Mulhu { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Mulhu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Div { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Div,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Divu { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Divu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Rem { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Rem,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
        Multiply::Remu { dest, src1, src2 } => SemanticOp::Integer {
            op: IntegerOp::Remu,
            dest: dest.number(),
            left: Reg(src1.number()),
            right: Reg(src2.number()),
        },
    }
}

/// An A operation.
fn lift_atomic(atomic: Atomic) -> SemanticOp {
    match atomic {
        Atomic::LrW { dest, addr, .. } => SemanticOp::Memory {
            kind: MemoryKind::LoadReserved,
            base: addr.number(),
            displacement: 0,
            width: 4,
            dest: Some(dest.number()),
            source: None,
            swap: false,
            signed: false,
        },
        Atomic::ScW {
            dest, addr, src, ..
        } => SemanticOp::Memory {
            kind: MemoryKind::StoreConditional,
            base: addr.number(),
            displacement: 0,
            width: 4,
            dest: Some(dest.number()),
            source: Some(src.number()),
            swap: false,
            signed: false,
        },
        Atomic::AmoW {
            op,
            dest,
            addr,
            src,
            ..
        } => SemanticOp::Memory {
            kind: MemoryKind::Atomic,
            base: addr.number(),
            displacement: 0,
            width: 4,
            dest: Some(dest.number()),
            source: Some(src.number()),
            swap: op == oer_tools_analysis_riscv_decode::AmoOp::Swap,
            signed: false,
        },
    }
}

/// A Zba, Zbb or Zbs integer form lifted as the domain operation `op`.
fn lift_integer<Op>(op: IntegerOp, integer: Integer<Op>) -> SemanticOp {
    let right = match integer.right {
        oer_tools_analysis_riscv_decode::Operand::Register(r) => Operand::Register(r.number()),
        oer_tools_analysis_riscv_decode::Operand::Immediate(v) => Operand::Immediate(v),
    };
    SemanticOp::Integer {
        op,
        dest: integer.dest.number(),
        left: Operand::Register(integer.left.number()),
        right,
    }
}

/// The domain operation of a Zba operation.
fn address_op(op: AddressOp) -> IntegerOp {
    match op {
        AddressOp::ShiftAdd1 => IntegerOp::ShiftAdd1,
        AddressOp::ShiftAdd2 => IntegerOp::ShiftAdd2,
        AddressOp::ShiftAdd3 => IntegerOp::ShiftAdd3,
    }
}

/// The domain operation of a Zbs operation.
fn bit_op(op: SingleBitOp) -> IntegerOp {
    match op {
        SingleBitOp::Set => IntegerOp::BitSet,
        SingleBitOp::Clear => IntegerOp::BitClear,
        SingleBitOp::Invert => IntegerOp::BitInvert,
        SingleBitOp::Extract => IntegerOp::BitExtract,
    }
}

/// A Zbb form: a zero extension is an `and` with the mask of the bits it
/// keeps.
fn lift_basic(integer: Integer<BasicOp>) -> SemanticOp {
    use BasicOp as B;
    let op = match integer.op {
        B::ZeroExtendHalf => {
            return SemanticOp::Integer {
                op: IntegerOp::And,
                dest: integer.dest.number(),
                left: Operand::Register(integer.left.number()),
                right: Operand::Immediate(0xffff),
            };
        }
        B::AndNot => IntegerOp::AndNot,
        B::OrNot => IntegerOp::OrNot,
        B::XorNot => IntegerOp::XorNot,
        B::Min => IntegerOp::Min,
        B::Minu => IntegerOp::Minu,
        B::Max => IntegerOp::Max,
        B::Maxu => IntegerOp::Maxu,
        B::RotateLeft => IntegerOp::RotateLeft,
        B::RotateRight => IntegerOp::RotateRight,
        B::CountLeadingZeros => IntegerOp::CountLeadingZeros,
        B::CountTrailingZeros => IntegerOp::CountTrailingZeros,
        B::PopCount => IntegerOp::PopCount,
        B::SignExtendByte => IntegerOp::SignExtendByte,
        B::SignExtendHalf => IntegerOp::SignExtendHalf,
        B::OrCombineBytes => IntegerOp::OrCombineBytes,
        B::ByteReverse => IntegerOp::ByteReverse,
    };
    lift_integer(op, integer)
}

/// FP loads and stores address memory through an integer base; an
/// operation's only integer effect is an integer destination.
fn lift_float(float: oer_tools_analysis_riscv_decode::Float) -> SemanticOp {
    let memory = |kind, base, displacement| SemanticOp::Memory {
        kind,
        base,
        displacement,
        width: 4,
        dest: None,
        source: None,
        swap: false,
        signed: false,
    };
    match float {
        oer_tools_analysis_riscv_decode::Float::Load { base, offset, .. } => {
            memory(MemoryKind::FloatLoad, base.number(), offset)
        }
        oer_tools_analysis_riscv_decode::Float::Store { base, offset, .. } => {
            memory(MemoryKind::FloatStore, base.number(), offset)
        }
        oer_tools_analysis_riscv_decode::Float::Operation {
            operands:
                [
                    Some(oer_tools_analysis_riscv_decode::Register::Integer(dest)),
                    ..,
                ],
            ..
        } => SemanticOp::Opaque {
            dest: dest.number(),
        },
        oer_tools_analysis_riscv_decode::Float::Operation { .. } => SemanticOp::None,
    }
}

#[cfg(test)]
mod tests;
