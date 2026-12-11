//! The encoder of the base, M and A forms against the pinned
//! `llvm-objdump`: one word a form, whose text LLVM prints from it.
#[path = "../../tests/support/objdump.rs"]
mod objdump;

use super::*;
use crate::EVERY_FORM;

fn r(n: usize) -> Reg {
    Reg::every()[n]
}

/// One instance of every form, its fields apart from each other.
fn forms() -> Vec<Instruction> {
    use Instruction::{A, I, M};
    let (a0, a1, a2) = (r(10), r(11), r(12));
    let i = Imm::new_i32;
    let shamt = |n| ShiftAmount::new(n).unwrap();
    let set = |device_input, device_output, memory_read, memory_write| FenceSet {
        device_input,
        device_output,
        memory_read,
        memory_write,
    };
    let mut forms = vec![
        I(Base::Lui {
            uimm: Imm::new_u32(0x1234_5000),
            dest: a0,
        }),
        I(Base::Auipc {
            uimm: Imm::new_u32(0xfedc_b000),
            dest: a1,
        }),
        I(Base::Jal {
            offset: i(-2048),
            dest: r(1),
        }),
        I(Base::Jalr {
            offset: i(-17),
            base: a1,
            dest: a0,
        }),
        I(Base::Beq {
            offset: i(-4094),
            src1: a0,
            src2: a1,
        }),
        I(Base::Bne {
            offset: i(4094),
            src1: a1,
            src2: a2,
        }),
        I(Base::Blt {
            offset: i(-12),
            src1: a2,
            src2: a0,
        }),
        I(Base::Bge {
            offset: i(20),
            src1: a0,
            src2: a2,
        }),
        I(Base::Bltu {
            offset: i(-260),
            src1: a1,
            src2: a0,
        }),
        I(Base::Bgeu {
            offset: i(1030),
            src1: a2,
            src2: a1,
        }),
        I(Base::Lb {
            offset: i(-2048),
            dest: a0,
            base: a1,
        }),
        I(Base::Lbu {
            offset: i(2047),
            dest: a1,
            base: a2,
        }),
        I(Base::Lh {
            offset: i(-2),
            dest: a2,
            base: a0,
        }),
        I(Base::Lhu {
            offset: i(6),
            dest: a0,
            base: a2,
        }),
        I(Base::Lw {
            offset: i(-1028),
            dest: a1,
            base: a0,
        }),
        I(Base::Sb {
            offset: i(-2048),
            src: a0,
            base: a1,
        }),
        I(Base::Sh {
            offset: i(2047),
            src: a1,
            base: a2,
        }),
        I(Base::Sw {
            offset: i(-36),
            src: a2,
            base: a0,
        }),
        I(Base::Addi {
            imm: i(-5),
            dest: a0,
            src1: a1,
        }),
        I(Base::Slti {
            imm: i(9),
            dest: a1,
            src1: a2,
        }),
        I(Base::Sltiu {
            imm: i(-1),
            dest: a2,
            src1: a0,
        }),
        I(Base::Xori {
            imm: i(1365),
            dest: a0,
            src1: a2,
        }),
        I(Base::Ori {
            imm: i(-1366),
            dest: a1,
            src1: a0,
        }),
        I(Base::Andi {
            imm: i(255),
            dest: a2,
            src1: a1,
        }),
        I(Base::Slli {
            shamt: shamt(31),
            dest: a0,
            src1: a1,
        }),
        I(Base::Srli {
            shamt: shamt(1),
            dest: a1,
            src1: a2,
        }),
        I(Base::Srai {
            shamt: shamt(17),
            dest: a2,
            src1: a0,
        }),
        I(Base::Add {
            dest: a0,
            src1: a1,
            src2: a2,
        }),
        I(Base::Sub {
            dest: a1,
            src1: a2,
            src2: a0,
        }),
        I(Base::Sll {
            dest: a2,
            src1: a0,
            src2: a1,
        }),
        I(Base::Slt {
            dest: a0,
            src1: a2,
            src2: a1,
        }),
        I(Base::Sltu {
            dest: a1,
            src1: a0,
            src2: a2,
        }),
        I(Base::Xor {
            dest: a2,
            src1: a1,
            src2: a0,
        }),
        I(Base::Srl {
            dest: a0,
            src1: a1,
            src2: a2,
        }),
        I(Base::Sra {
            dest: a1,
            src1: a2,
            src2: a0,
        }),
        I(Base::Or {
            dest: a2,
            src1: a0,
            src2: a1,
        }),
        I(Base::And {
            dest: a0,
            src1: a2,
            src2: a1,
        }),
        I(Base::Fence {
            fence: Fence {
                fm: 0,
                pred: set(true, false, true, false),
                succ: set(false, true, false, true),
                dest: Reg::ZERO,
                src: Reg::ZERO,
            },
        }),
        I(Base::Fence {
            fence: Fence {
                fm: 0b1000,
                pred: set(false, false, true, true),
                succ: set(false, false, true, true),
                dest: Reg::ZERO,
                src: Reg::ZERO,
            },
        }),
        I(Base::Ecall),
        I(Base::Ebreak),
        M(Multiply::Mul {
            dest: a0,
            src1: a1,
            src2: a2,
        }),
        M(Multiply::Mulh {
            dest: a1,
            src1: a2,
            src2: a0,
        }),
        M(Multiply::Mulhsu {
            dest: a2,
            src1: a0,
            src2: a1,
        }),
        M(Multiply::Mulhu {
            dest: a0,
            src1: a2,
            src2: a1,
        }),
        M(Multiply::Div {
            dest: a1,
            src1: a0,
            src2: a2,
        }),
        M(Multiply::Divu {
            dest: a2,
            src1: a1,
            src2: a0,
        }),
        M(Multiply::Rem {
            dest: a0,
            src1: a1,
            src2: a2,
        }),
        M(Multiply::Remu {
            dest: a1,
            src1: a2,
            src2: a0,
        }),
        A(Atomic::LrW {
            order: AmoOrdering::Acquire,
            dest: a0,
            addr: a1,
        }),
        A(Atomic::ScW {
            order: AmoOrdering::Release,
            dest: a1,
            addr: a2,
            src: a0,
        }),
    ];
    let orders = [
        AmoOrdering::Relaxed,
        AmoOrdering::Acquire,
        AmoOrdering::Release,
        AmoOrdering::SeqCst,
    ];
    let ops = [
        AmoOp::Swap,
        AmoOp::Add,
        AmoOp::Xor,
        AmoOp::And,
        AmoOp::Or,
        AmoOp::Min,
        AmoOp::Max,
        AmoOp::Minu,
        AmoOp::Maxu,
    ];
    for (k, op) in ops.into_iter().enumerate() {
        forms.push(A(Atomic::AmoW {
            order: orders[k % 4],
            op,
            dest: a2,
            addr: a0,
            src: a1,
        }));
    }
    forms
}

fn encode(instruction: Instruction) -> u32 {
    instruction.encode().unwrap()
}

/// An immediate as LLVM prints one: hexadecimal, signed.
fn hex(value: i32) -> String {
    if value < 0 {
        format!("-0x{:x}", value.unsigned_abs())
    } else {
        format!("0x{value:x}")
    }
}

/// A PC-relative target as LLVM prints one in a relocatable object: the
/// address in 32 bits, and beside it in 64.
fn target(at: usize, offset: Imm) -> String {
    let address = i64::try_from(at).unwrap() + i64::from(offset.as_i32());
    let wide = address.cast_unsigned();
    format!("0x{:x} <.text+0x{wide:x}>", wide & u64::from(u32::MAX))
}

fn name(register: Reg) -> &'static str {
    const ABI: [&str; 32] = [
        "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
        "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
        "t5", "t6",
    ];
    ABI[register.get()]
}

fn fence_set(set: FenceSet) -> String {
    [
        (set.device_input, 'i'),
        (set.device_output, 'o'),
        (set.memory_read, 'r'),
        (set.memory_write, 'w'),
    ]
    .into_iter()
    .filter_map(|(present, letter)| present.then_some(letter))
    .collect()
}

/// What LLVM prints for `form` at `at`, written from the form's fields by
/// the ISA's assembler syntax (LLVM's spelling, `-M no-aliases`), not by
/// this crate's text.
fn expected(form: Instruction, at: usize) -> String {
    let n = name;
    let r3 = |m: &str, d, s1, s2| format!("{m}\t{}, {}, {}", n(d), n(s1), n(s2));
    let imm = |m: &str, d, s1, v: Imm| format!("{m}\t{}, {}, {}", n(d), n(s1), hex(v.as_i32()));
    let mem = |m: &str, reg, off: Imm, base| {
        format!("{m}\t{}, {}({})", n(reg), hex(off.as_i32()), n(base))
    };
    let branch = |m: &str, s1, s2, off| format!("{m}\t{}, {}, {}", n(s1), n(s2), target(at, off));
    let shift =
        |m: &str, d, s1, a: ShiftAmount| format!("{m}\t{}, {}, 0x{:x}", n(d), n(s1), a.get());
    let order = |o| match o {
        AmoOrdering::Relaxed => "",
        AmoOrdering::Acquire => ".aq",
        AmoOrdering::Release => ".rl",
        AmoOrdering::SeqCst => ".aqrl",
    };
    match form {
        Instruction::I(base) => match base {
            Base::Lui { uimm, dest } => format!("lui\t{}, 0x{:x}", n(dest), uimm.as_u32() >> 12),
            Base::Auipc { uimm, dest } => {
                format!("auipc\t{}, 0x{:x}", n(dest), uimm.as_u32() >> 12)
            }
            Base::Jal { offset, dest } => format!("jal\t{}, {}", n(dest), target(at, offset)),
            Base::Jalr { offset, base, dest } => mem("jalr", dest, offset, base),
            Base::Beq { offset, src1, src2 } => branch("beq", src1, src2, offset),
            Base::Bne { offset, src1, src2 } => branch("bne", src1, src2, offset),
            Base::Blt { offset, src1, src2 } => branch("blt", src1, src2, offset),
            Base::Bge { offset, src1, src2 } => branch("bge", src1, src2, offset),
            Base::Bltu { offset, src1, src2 } => branch("bltu", src1, src2, offset),
            Base::Bgeu { offset, src1, src2 } => branch("bgeu", src1, src2, offset),
            Base::Lb { offset, dest, base } => mem("lb", dest, offset, base),
            Base::Lbu { offset, dest, base } => mem("lbu", dest, offset, base),
            Base::Lh { offset, dest, base } => mem("lh", dest, offset, base),
            Base::Lhu { offset, dest, base } => mem("lhu", dest, offset, base),
            Base::Lw { offset, dest, base } => mem("lw", dest, offset, base),
            Base::Sb { offset, src, base } => mem("sb", src, offset, base),
            Base::Sh { offset, src, base } => mem("sh", src, offset, base),
            Base::Sw { offset, src, base } => mem("sw", src, offset, base),
            Base::Addi { imm: v, dest, src1 } => imm("addi", dest, src1, v),
            Base::Slti { imm: v, dest, src1 } => imm("slti", dest, src1, v),
            Base::Sltiu { imm: v, dest, src1 } => imm("sltiu", dest, src1, v),
            Base::Xori { imm: v, dest, src1 } => imm("xori", dest, src1, v),
            Base::Ori { imm: v, dest, src1 } => imm("ori", dest, src1, v),
            Base::Andi { imm: v, dest, src1 } => imm("andi", dest, src1, v),
            Base::Slli { shamt, dest, src1 } => shift("slli", dest, src1, shamt),
            Base::Srli { shamt, dest, src1 } => shift("srli", dest, src1, shamt),
            Base::Srai { shamt, dest, src1 } => shift("srai", dest, src1, shamt),
            Base::Add { dest, src1, src2 } => r3("add", dest, src1, src2),
            Base::Sub { dest, src1, src2 } => r3("sub", dest, src1, src2),
            Base::Sll { dest, src1, src2 } => r3("sll", dest, src1, src2),
            Base::Slt { dest, src1, src2 } => r3("slt", dest, src1, src2),
            Base::Sltu { dest, src1, src2 } => r3("sltu", dest, src1, src2),
            Base::Xor { dest, src1, src2 } => r3("xor", dest, src1, src2),
            Base::Srl { dest, src1, src2 } => r3("srl", dest, src1, src2),
            Base::Sra { dest, src1, src2 } => r3("sra", dest, src1, src2),
            Base::Or { dest, src1, src2 } => r3("or", dest, src1, src2),
            Base::And { dest, src1, src2 } => r3("and", dest, src1, src2),
            Base::Fence { fence } if fence.fm == 0b1000 => "fence.tso".into(),
            Base::Fence { fence } => format!(
                "fence\t{}, {}",
                fence_set(fence.pred),
                fence_set(fence.succ)
            ),
            Base::Ecall => "ecall".into(),
            Base::Ebreak => "ebreak".into(),
        },
        Instruction::M(multiply) => match multiply {
            Multiply::Mul { dest, src1, src2 } => r3("mul", dest, src1, src2),
            Multiply::Mulh { dest, src1, src2 } => r3("mulh", dest, src1, src2),
            Multiply::Mulhsu { dest, src1, src2 } => r3("mulhsu", dest, src1, src2),
            Multiply::Mulhu { dest, src1, src2 } => r3("mulhu", dest, src1, src2),
            Multiply::Div { dest, src1, src2 } => r3("div", dest, src1, src2),
            Multiply::Divu { dest, src1, src2 } => r3("divu", dest, src1, src2),
            Multiply::Rem { dest, src1, src2 } => r3("rem", dest, src1, src2),
            Multiply::Remu { dest, src1, src2 } => r3("remu", dest, src1, src2),
        },
        Instruction::A(atomic) => match atomic {
            Atomic::LrW {
                order: o,
                dest,
                addr,
            } => format!("lr.w{}\t{}, ({})", order(o), n(dest), n(addr)),
            Atomic::ScW {
                order: o,
                dest,
                addr,
                src,
            } => {
                format!("sc.w{}\t{}, {}, ({})", order(o), n(dest), n(src), n(addr))
            }
            Atomic::AmoW {
                order: o,
                op,
                dest,
                addr,
                src,
            } => {
                let op = match op {
                    AmoOp::Swap => "swap",
                    AmoOp::Add => "add",
                    AmoOp::Xor => "xor",
                    AmoOp::And => "and",
                    AmoOp::Or => "or",
                    AmoOp::Min => "min",
                    AmoOp::Max => "max",
                    AmoOp::Minu => "minu",
                    AmoOp::Maxu => "maxu",
                };
                format!(
                    "amo{op}.w{}\t{}, {}, ({})",
                    order(o),
                    n(dest),
                    n(src),
                    n(addr)
                )
            }
        },
        other => panic!("no encoder for {other:?}"),
    }
}

#[test]
fn every_encoded_form_is_the_word_llvm_disassembles_and_decodes_back() {
    let forms = forms();
    let code: Vec<u8> = forms
        .iter()
        .flat_map(|form| encode(*form).to_le_bytes())
        .collect();
    let texts = objdump::disassemble(&code, 4);
    assert_eq!(texts.len(), forms.len());
    for (index, (form, text)) in forms.iter().zip(texts).enumerate() {
        assert_eq!(text, Some(expected(*form, 4 * index)), "{form}");
        let word = encode(*form).to_le_bytes();
        assert_eq!(
            decode(&word, EVERY_FORM).map(Decoded::instruction),
            Ok(*form),
            "{form}"
        );
    }
}
