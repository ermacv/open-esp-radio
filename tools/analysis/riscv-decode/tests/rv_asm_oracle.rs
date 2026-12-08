//! The decoding of the base, M, A and C forms against the external decoder
//! it replaced (rv-asm 0.2.1), field by field: every 16-bit half, and the
//! 32-bit words of every major opcode with every funct3 and funct7 and
//! their register fields varied. rv-asm's forms are translated into this
//! crate's as the decoder did before it decoded them itself, with its two
//! corrections (C.ANDI's immediate is signed; C.ADDI16SP with a zero
//! immediate is reserved). The structure digests of `tests/golden.rs` were
//! held again on the day this test showed both decodings equal.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: a test may panic"
)]

use oer_tools_analysis_riscv_decode::{
    AmoOp, AmoOrdering, Atomic, Base, Extensions, Fence, FenceSet, Imm, Instruction, Multiply, Reg,
    ShiftAmount, decode,
};
use rv_asm::{Inst, IsCompressed, Xlen};

fn reg(asm: rv_asm::Reg) -> Reg {
    Reg::every()[usize::from(asm.0) % 32]
}

fn imm(asm: rv_asm::Imm) -> Imm {
    Imm::new_u32(asm.as_u32())
}

fn set(asm: rv_asm::FenceSet) -> FenceSet {
    FenceSet {
        device_input: asm.device_input,
        device_output: asm.device_output,
        memory_read: asm.memory_read,
        memory_write: asm.memory_write,
    }
}

fn order(asm: rv_asm::AmoOrdering) -> AmoOrdering {
    match asm {
        rv_asm::AmoOrdering::Relaxed => AmoOrdering::Relaxed,
        rv_asm::AmoOrdering::Acquire => AmoOrdering::Acquire,
        rv_asm::AmoOrdering::Release => AmoOrdering::Release,
        rv_asm::AmoOrdering::SeqCst => AmoOrdering::SeqCst,
    }
}

fn op(asm: rv_asm::AmoOp) -> AmoOp {
    match asm {
        rv_asm::AmoOp::Swap => AmoOp::Swap,
        rv_asm::AmoOp::Add => AmoOp::Add,
        rv_asm::AmoOp::Xor => AmoOp::Xor,
        rv_asm::AmoOp::And => AmoOp::And,
        rv_asm::AmoOp::Or => AmoOp::Or,
        rv_asm::AmoOp::Min => AmoOp::Min,
        rv_asm::AmoOp::Max => AmoOp::Max,
        rv_asm::AmoOp::Minu => AmoOp::Minu,
        rv_asm::AmoOp::Maxu => AmoOp::Maxu,
    }
}

/// rv-asm's RV32 form as this crate's instruction; none for an RV64 form.
#[rustfmt::skip]
fn translated(inst: Inst) -> Option<Instruction> {
    use Instruction::{A, I, M};
    let r = reg;
    let shamt = |amount: rv_asm::Imm| ShiftAmount::new(u32::try_from(amount.as_u64()).ok()?);
    Some(match inst {
        Inst::Lui { uimm, dest } => I(Base::Lui { uimm: imm(uimm), dest: r(dest) }),
        Inst::Auipc { uimm, dest } => I(Base::Auipc { uimm: imm(uimm), dest: r(dest) }),
        Inst::Jal { offset, dest } => I(Base::Jal { offset: imm(offset), dest: r(dest) }),
        Inst::Jalr { offset, base, dest } => I(Base::Jalr { offset: imm(offset), base: r(base), dest: r(dest) }),
        Inst::Beq { offset, src1, src2 } => I(Base::Beq { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Bne { offset, src1, src2 } => I(Base::Bne { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Blt { offset, src1, src2 } => I(Base::Blt { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Bge { offset, src1, src2 } => I(Base::Bge { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Bltu { offset, src1, src2 } => I(Base::Bltu { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Bgeu { offset, src1, src2 } => I(Base::Bgeu { offset: imm(offset), src1: r(src1), src2: r(src2) }),
        Inst::Lb { offset, dest, base } => I(Base::Lb { offset: imm(offset), dest: r(dest), base: r(base) }),
        Inst::Lbu { offset, dest, base } => I(Base::Lbu { offset: imm(offset), dest: r(dest), base: r(base) }),
        Inst::Lh { offset, dest, base } => I(Base::Lh { offset: imm(offset), dest: r(dest), base: r(base) }),
        Inst::Lhu { offset, dest, base } => I(Base::Lhu { offset: imm(offset), dest: r(dest), base: r(base) }),
        Inst::Lw { offset, dest, base } => I(Base::Lw { offset: imm(offset), dest: r(dest), base: r(base) }),
        Inst::Sb { offset, src, base } => I(Base::Sb { offset: imm(offset), src: r(src), base: r(base) }),
        Inst::Sh { offset, src, base } => I(Base::Sh { offset: imm(offset), src: r(src), base: r(base) }),
        Inst::Sw { offset, src, base } => I(Base::Sw { offset: imm(offset), src: r(src), base: r(base) }),
        Inst::Addi { imm: i, dest, src1 } => I(Base::Addi { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Slti { imm: i, dest, src1 } => I(Base::Slti { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Sltiu { imm: i, dest, src1 } => I(Base::Sltiu { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Xori { imm: i, dest, src1 } => I(Base::Xori { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Ori { imm: i, dest, src1 } => I(Base::Ori { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Andi { imm: i, dest, src1 } => I(Base::Andi { imm: imm(i), dest: r(dest), src1: r(src1) }),
        Inst::Slli { imm: i, dest, src1 } => I(Base::Slli { shamt: shamt(i)?, dest: r(dest), src1: r(src1) }),
        Inst::Srli { imm: i, dest, src1 } => I(Base::Srli { shamt: shamt(i)?, dest: r(dest), src1: r(src1) }),
        Inst::Srai { imm: i, dest, src1 } => I(Base::Srai { shamt: shamt(i)?, dest: r(dest), src1: r(src1) }),
        Inst::Add { dest, src1, src2 } => I(Base::Add { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Sub { dest, src1, src2 } => I(Base::Sub { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Sll { dest, src1, src2 } => I(Base::Sll { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Slt { dest, src1, src2 } => I(Base::Slt { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Sltu { dest, src1, src2 } => I(Base::Sltu { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Xor { dest, src1, src2 } => I(Base::Xor { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Srl { dest, src1, src2 } => I(Base::Srl { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Sra { dest, src1, src2 } => I(Base::Sra { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Or { dest, src1, src2 } => I(Base::Or { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::And { dest, src1, src2 } => I(Base::And { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Fence { fence } => I(Base::Fence { fence: Fence { fm: fence.fm, pred: set(fence.pred), succ: set(fence.succ), dest: r(fence.dest), src: r(fence.src) } }),
        Inst::Ecall => I(Base::Ecall),
        Inst::Ebreak => I(Base::Ebreak),
        Inst::Mul { dest, src1, src2 } => M(Multiply::Mul { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Mulh { dest, src1, src2 } => M(Multiply::Mulh { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Mulhsu { dest, src1, src2 } => M(Multiply::Mulhsu { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Mulhu { dest, src1, src2 } => M(Multiply::Mulhu { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Div { dest, src1, src2 } => M(Multiply::Div { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Divu { dest, src1, src2 } => M(Multiply::Divu { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Rem { dest, src1, src2 } => M(Multiply::Rem { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::Remu { dest, src1, src2 } => M(Multiply::Remu { dest: r(dest), src1: r(src1), src2: r(src2) }),
        Inst::LrW { order: o, dest, addr } => A(Atomic::LrW { order: order(o), dest: r(dest), addr: r(addr) }),
        Inst::ScW { order: o, dest, addr, src } => A(Atomic::ScW { order: order(o), dest: r(dest), addr: r(addr), src: r(src) }),
        Inst::AmoW { order: o, op: p, dest, addr, src } => A(Atomic::AmoW { order: order(o), op: op(p), dest: r(dest), addr: r(addr), src: r(src) }),
        _ => return None,
    })
}

/// What the decoder answered for `code` before it decoded the base, M, A
/// and C forms itself: rv-asm's RV32 form, of the length the low bits give,
/// with its two corrections.
fn before(code: u32, compressed: bool) -> Option<Instruction> {
    if compressed && code == 0x6101 {
        return None;
    }
    let (inst, length) = Inst::decode(code, Xlen::Rv32).ok()?;
    if (length == IsCompressed::Yes) != compressed {
        return None;
    }
    let inst = match (compressed, inst) {
        (true, Inst::Andi { imm, dest, src1 }) => Inst::Andi {
            imm: rv_asm::Imm::new_i32((imm.as_u32() << 26).cast_signed() >> 26),
            dest,
            src1,
        },
        (_, inst) => inst,
    };
    translated(inst)
}

/// The decoder's answer, where it is a base, M or A form. Zcb is left out
/// of the set: its forms are base forms too, which the external decoder
/// never read (the Zcb spaces are sorted out before it).
fn now(bytes: &[u8]) -> Option<Instruction> {
    let without_zcb = Extensions::RV32IMAC
        .union(Extensions::F)
        .union(Extensions::ZICSR)
        .union(Extensions::ZIFENCEI)
        .union(Extensions::ZBA)
        .union(Extensions::ZBB)
        .union(Extensions::ZBS)
        .union(Extensions::ZCMP);
    match decode(bytes, without_zcb).ok()?.instruction() {
        instruction @ (Instruction::I(_) | Instruction::M(_) | Instruction::A(_)) => {
            Some(instruction)
        }
        _ => None,
    }
}

#[test]
fn every_half_decodes_as_the_external_decoder_did() {
    let mut forms = 0;
    for half in 0..=u16::MAX {
        if half & 0b11 == 0b11 {
            continue;
        }
        let expected = before(u32::from(half), true);
        assert_eq!(now(&half.to_le_bytes()), expected, "{half:#06x}");
        forms += usize::from(expected.is_some());
    }
    // The halves that are C's base, M or A forms, as both decoders read
    // them: the comparison ran over them, not over an empty space.
    assert_eq!(forms, 28_823);
}

#[test]
fn every_32_bit_form_decodes_as_the_external_decoder_did() {
    const REGISTERS: [u32; 4] = [0, 2, 9, 31];
    let mut forms = 0;
    for major in 0..32_u32 {
        if major & 0b111 == 0b111 {
            continue;
        }
        let opcode = major << 2 | 0b11;
        for funct3 in 0..8 {
            for funct7 in 0..128 {
                for rs2 in 0..32 {
                    for rd in REGISTERS {
                        for rs1 in REGISTERS {
                            let word = funct7 << 25
                                | rs2 << 20
                                | rs1 << 15
                                | funct3 << 12
                                | rd << 7
                                | opcode;
                            let expected = before(word, false);
                            assert_eq!(now(&word.to_le_bytes()), expected, "{word:#010x}");
                            forms += usize::from(expected.is_some());
                        }
                    }
                }
            }
        }
    }
    // The words that are base, M or A forms, as both decoders read them.
    assert_eq!(forms, 3_045_954);
}
