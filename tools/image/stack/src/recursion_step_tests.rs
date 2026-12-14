//! An operation the proof does not know ends it. No instruction the
//! decoder passes on as `Next` lifts to `Unsupported` today, and no
//! multi-step form holds such a step (`lift_stack` builds loads, stores,
//! copies and a link), so these cases are made as values, not bytes.
use super::*;
use crate::tests::at;
use crate::tests::{Symbol, executable, with_facts};
use oer_tools_analysis_riscv_decode::IntegerOp;

const AT: u32 = 0x1000;

/// `a0 = 5`.
const KNOWN: SemanticOp = SemanticOp::Integer {
    op: IntegerOp::Add,
    dest: Reg::A0,
    left: Operand::Register(Reg::ZERO),
    right: Operand::Immediate(5),
};

/// Whether `effect` lets the proof go on over an instruction of `steps`.
fn goes_on(steps: &[SemanticOp]) -> bool {
    let elf = executable(&[Symbol {
        name: "leaf",
        words: vec![0x0000_8067],
        frame: None,
    }]);
    with_facts(&elf, |image| {
        let execution = Execution {
            image,
            operations: &[],
            jumps: &[],
            function: at(AT),
            self_sites: &[],
        };
        let operation = Operation {
            pc: at(AT),
            length: oer_tools_analysis_riscv_decode::Length::Bits32,
            flow: InstructionFlow::Next,
            steps: Lifted::steps_of(steps.iter().copied()),
            branch: None,
        };
        execution.effect(&mut State::entry(), &operation, &mut Work::new(u64::MAX))
    })
    .unwrap()
}

#[test]
fn an_unknown_operation_ends_the_proof() {
    assert!(goes_on(&[KNOWN]));
    assert!(!goes_on(&[SemanticOp::Unsupported]));
}

#[test]
fn an_unknown_step_inside_a_form_ends_the_proof() {
    assert!(goes_on(&[KNOWN, KNOWN]));
    assert!(!goes_on(&[KNOWN, SemanticOp::Unsupported, KNOWN]));
}

#[test]
fn zero_reads_zero_whatever_is_written_to_it() {
    let mut state = State::entry();
    state.write(Reg::ZERO, Value::Constant(5));
    state.write(Reg::A0, Value::Constant(5));
    assert_eq!(state.register(Reg::ZERO), Value::Constant(0));
    assert_eq!(state.register(Reg::A0), Value::Constant(5));
}
