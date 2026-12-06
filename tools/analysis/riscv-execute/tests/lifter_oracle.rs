//! The evaluator is the lifter's oracle: for every register-register and
//! register-immediate form of I and M that the lifter lifts to
//! `SemanticOp::Integer`, over operands at their edges, the lifted
//! operation's `IntegerOp::evaluate` equals the register the evaluator
//! writes. The two arithmetics stay two; this test only compares them.
//!
//! Compressed forms decode to these same operations and are not run again.
//! Zba, Zbb and Zbs have no evaluator yet and are not compared.

#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]

use oer_tools_analysis_riscv_execute::{
    Bus, Called, Contents, End, Loaded, M, Machine, Memory, Registers, Repeat, Runs, Segment,
    Stored, Width,
};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::{FunctionSemantics, Operand, SemanticOp};
use rv_asm::{Imm, Inst, Reg, Xlen};

const CODE: u32 = 0x1000;
const SENTINEL: u32 = 0xdead_0000;
const LEFT: Reg = Reg(10);
const RIGHT: Reg = Reg(11);
const DEST: Reg = Reg(12);

/// The machine's register for rv-asm's register `register`, which the
/// programs here are encoded with.
fn x(register: Reg) -> oer_tools_analysis_riscv_execute::Reg {
    *oer_tools_analysis_riscv_execute::Reg::every()
        .get(usize::from(register.0))
        .unwrap()
}

/// Register operands at their edges: 0, 1, -1, the minimum, the maximum,
/// and the shift amounts 31 and 32 (which a register shift takes modulo
/// 32). Every pair holds division by zero and the overflowing division.
const WORDS: [u32; 7] = [0, 1, u32::MAX, 0x8000_0000, 0x7fff_ffff, 31, 32];
/// Twelve-bit immediates at their edges.
const IMMEDIATES: [i32; 5] = [0, 1, -1, 2047, -2048];
/// The shift amounts an immediate shift encodes, at their edges.
const SHAMTS: [i32; 3] = [0, 1, 31];

type RegisterForm = fn(Reg, Reg, Reg) -> Inst;
type ImmediateForm = fn(Reg, Reg, Imm) -> Inst;

macro_rules! register_forms {
    ($($name:literal => $variant:ident),* $(,)?) => {
        [$(($name, (|dest, src1, src2| Inst::$variant { dest, src1, src2 }) as RegisterForm)),*]
    };
}

macro_rules! immediate_forms {
    ($($name:literal => $variant:ident),* $(,)?) => {
        [$(($name, (|dest, src1, imm| Inst::$variant { imm, dest, src1 }) as ImmediateForm)),*]
    };
}

/// A bus that owns nothing: the forms compared touch no memory.
struct NoBus;

impl Bus for NoBus {
    fn load(&mut self, _: u32, _: Width, _: u32, _: Repeat) -> Loaded {
        Loaded::NotMine
    }
    fn store(&mut self, _: u32, _: Width, _: u32, _: u32) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, _: u32, _: &mut Registers) -> Called {
        Called::NotTaken
    }
}

/// What the lifter says `inst` writes to `DEST` from `left` and `right`.
fn lifted(name: &str, inst: Inst, left: u32, right: u32) -> u32 {
    let bytes = inst.encode_normal(Xlen::Rv32).to_le_bytes();
    let SemanticOp::Integer {
        op,
        dest,
        left: lifted_left,
        right: lifted_right,
    } = RiscvDecoder.lift(&bytes).operation()
    else {
        panic!("{name}: lifts to {:?}", RiscvDecoder.lift(&bytes));
    };
    assert_eq!(dest, DEST.0, "{name}");
    let value = |operand| match operand {
        Operand::Register(register) if register == LEFT.0 => left,
        Operand::Register(register) if register == RIGHT.0 => right,
        Operand::Immediate(value) => value,
        Operand::Register(register) => panic!("{name}: reads x{register}"),
    };
    op.evaluate(value(lifted_left), value(lifted_right))
}

/// What the evaluator writes to `DEST` running `inst` and a return.
fn executed(name: &str, inst: Inst, left: u32, right: u32) -> u32 {
    let ret = Inst::Jalr {
        offset: Imm::new_i32(0),
        base: Reg::RA,
        dest: Reg::ZERO,
    };
    let code = [inst, ret]
        .iter()
        .flat_map(|inst| inst.encode_normal(Xlen::Rv32).to_le_bytes())
        .collect();
    let memory = Memory::new(vec![Segment::new(CODE, Contents::Code(code))]).unwrap();
    let mut machine = Machine::new(memory, CODE, SENTINEL, Runs::base().with(M)).unwrap();
    machine.registers_mut().set(x(LEFT), left);
    machine.registers_mut().set(x(RIGHT), right);
    match machine.run(&mut NoBus, 2) {
        End::Returned { registers, .. } => registers.get(x(DEST)).unwrap(),
        End::Stopped { pc, stop, .. } => panic!("{name}: stopped at {pc:#x}: {stop:?}"),
    }
}

/// Every difference of the two arithmetics over the forms and operands.
fn differences() -> Vec<String> {
    let mut differences = Vec::new();
    let mut compare = |name: &str, inst: Inst, left: u32, right: u32| {
        let (lifted, executed) = (
            lifted(name, inst, left, right),
            executed(name, inst, left, right),
        );
        if lifted != executed {
            differences.push(format!(
                "{name} {left:#x}, {right:#x}: lifted {lifted:#x}, executed {executed:#x}"
            ));
        }
    };
    let registers = register_forms![
        "add" => Add, "sub" => Sub, "sll" => Sll, "slt" => Slt, "sltu" => Sltu,
        "xor" => Xor, "srl" => Srl, "sra" => Sra, "or" => Or, "and" => And,
        "mul" => Mul, "mulh" => Mulh, "mulhsu" => Mulhsu, "mulhu" => Mulhu,
        "div" => Div, "divu" => Divu, "rem" => Rem, "remu" => Remu,
    ];
    for (name, form) in registers {
        for left in WORDS {
            for right in WORDS {
                compare(name, form(DEST, LEFT, RIGHT), left, right);
            }
        }
    }
    let immediates = immediate_forms![
        "addi" => Addi, "slti" => Slti, "sltiu" => Sltiu,
        "xori" => Xori, "ori" => Ori, "andi" => Andi,
    ];
    let shifts = immediate_forms!["slli" => Slli, "srli" => Srli, "srai" => Srai];
    for (forms, values) in [
        (&immediates[..], &IMMEDIATES[..]),
        (&shifts[..], &SHAMTS[..]),
    ] {
        for &(name, form) in forms {
            for left in WORDS {
                for &immediate in values {
                    compare(name, form(DEST, LEFT, Imm::new_i32(immediate)), left, 0);
                }
            }
        }
    }
    differences
}

#[test]
fn the_lifted_arithmetic_of_i_and_m_is_the_evaluator_s() {
    let differences = differences();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
