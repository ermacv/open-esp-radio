use super::*;

const CLEAN: Record = Record {
    value: 0,
    words: [0; 4],
    end: End::Returned,
    interrupts: 0,
};

fn returned(value: u32, words: [u32; 4]) -> Record {
    Record {
        value,
        words,
        ..CLEAN
    }
}

fn trapped(cause: u32) -> Record {
    Record {
        end: End::Trapped {
            cause,
            pc: 0x4000_0100,
            value: 0xb842,
        },
        ..CLEAN
    }
}

const ALL: [Instruction; 15] = [
    Instruction::Misa,
    Instruction::Zba,
    Instruction::Zbb,
    Instruction::Zbs,
    Instruction::ZcbMul,
    Instruction::ZcbLbu,
    Instruction::Push,
    Instruction::PopRet,
    Instruction::PopRetZ,
    Instruction::MoveToArguments,
    Instruction::MoveToSaved,
    Instruction::FenceI,
    Instruction::Control,
    Instruction::PushMasked,
    Instruction::MtvtLowBits,
];

#[test]
fn an_illegal_instruction_is_its_own_verdict_and_any_other_exception_a_fault() {
    // CLIC keeps `mpp`, `mpie` and `mpil` above the code: the code is the
    // low 12 bits.
    let illegal = trapped(0x3880_0000 | ILLEGAL_INSTRUCTION);
    let misaligned = trapped(0x3880_0006);
    for instruction in ALL {
        assert_eq!(
            verdict(instruction, &illegal),
            Verdict::Illegal,
            "{instruction:?}"
        );
        assert_eq!(
            verdict(instruction, &misaligned),
            Verdict::Fault,
            "{instruction:?}"
        );
    }
}

#[test]
fn each_extension_s_value_is_the_specification_s() {
    let expect = |instruction, value, verdict_| {
        assert_eq!(verdict(instruction, &returned(value, [0; 4])), verdict_);
    };
    expect(Instruction::Zba, 11, Verdict::Expected);
    expect(Instruction::Zba, 13, Verdict::Unexpected);
    expect(Instruction::Zbb, 15, Verdict::Expected);
    expect(Instruction::Zbs, 0x8000_0000, Verdict::Expected);
    expect(Instruction::ZcbMul, 42, Verdict::Expected);
    expect(Instruction::ZcbLbu, 0x33, Verdict::Expected);
    expect(Instruction::ZcbLbu, 0x44, Verdict::Unexpected);
    expect(Instruction::FenceI, 1, Verdict::Expected);
    expect(Instruction::Misa, 0x4000_1105, Verdict::Reported);
}

#[test]
fn a_push_s_words_lie_from_ra_up_to_the_highest_saved_register() {
    let order = [RA_MARK, S0_MARK, S1_MARK, S2_MARK];
    assert_eq!(
        verdict(Instruction::Push, &returned(1, order)),
        Verdict::Expected
    );
    // The order a sibling chip's `PUSH_REVERSED` names.
    let reversed = [S2_MARK, S1_MARK, S0_MARK, RA_MARK];
    assert_eq!(
        verdict(Instruction::Push, &returned(1, reversed)),
        Verdict::Unexpected
    );
    // The words in order, but the pop did not give the registers back.
    assert_eq!(
        verdict(Instruction::Push, &returned(0, order)),
        Verdict::Unexpected
    );
}

#[test]
fn a_returning_pop_returns_with_s0_restored_and_popretz_clears_a0() {
    let restored = [S0_MARK, 0, 0, 0];
    assert_eq!(
        verdict(Instruction::PopRet, &returned(CALLEE_A0, restored)),
        Verdict::Expected
    );
    assert_eq!(
        verdict(Instruction::PopRet, &returned(CALLEE_A0, [0x77, 0, 0, 0])),
        Verdict::Unexpected
    );
    assert_eq!(
        verdict(Instruction::PopRetZ, &returned(0, restored)),
        Verdict::Expected
    );
    assert_eq!(
        verdict(Instruction::PopRetZ, &returned(CALLEE_A0, restored)),
        Verdict::Unexpected
    );
}

#[test]
fn the_moves_leave_their_marks() {
    let pair = [S0_MARK, S1_MARK, 0, 0];
    assert_eq!(
        verdict(Instruction::MoveToArguments, &returned(0, pair)),
        Verdict::Expected
    );
    assert_eq!(
        verdict(Instruction::MoveToSaved, &returned(0, pair)),
        Verdict::Expected
    );
    assert_eq!(
        verdict(
            Instruction::MoveToSaved,
            &returned(0, [S1_MARK, S0_MARK, 0, 0])
        ),
        Verdict::Unexpected
    );
}

#[test]
fn the_control_ends_in_its_interrupt_and_a_masked_push_takes_none() {
    let taken = Record {
        interrupts: 1,
        ..trapped(INTERRUPT | 0x3800_0000 | 58)
    };
    assert_eq!(verdict(Instruction::Control, &taken), Verdict::Expected);
    // The control returned: the line was not taken.
    assert_eq!(verdict(Instruction::Control, &CLEAN), Verdict::Unexpected);
    let held = returned(0x1800, [1, 0, 0, 0]);
    assert_eq!(verdict(Instruction::PushMasked, &held), Verdict::Expected);
    // `cm.push` set MIE.
    let enabled = returned(0x1800 | MSTATUS_MIE, [1, 0, 0, 0]);
    assert_eq!(
        verdict(Instruction::PushMasked, &enabled),
        Verdict::Unexpected
    );
    // The pended interrupt was taken and ended the case.
    assert_eq!(
        verdict(Instruction::PushMasked, &taken),
        Verdict::Unexpected
    );
    // An interrupt ends no other case as expected.
    assert_eq!(verdict(Instruction::Zba, &taken), Verdict::Unexpected);
}

#[test]
fn a_trap_is_measured_with_its_code_and_kind() {
    let value = measured(&trapped(INTERRUPT | 58), Verdict::Expected);
    assert_eq!(value["end"]["code"], 58);
    assert_eq!(value["end"]["interrupt"], true);
    assert_eq!(value["end"]["mcause"], "0x8000003a");
    assert_eq!(value["verdict"], "expected");
    let value = measured(&returned(11, [1, 0, 0, 0]), Verdict::Expected);
    assert_eq!(value["end"], "returned");
    assert_eq!(value["value"], "0x0000000b");
}

#[test]
fn every_case_has_its_own_name_and_every_instruction_its_case() {
    for (index, case) in CASES.iter().enumerate() {
        for other in CASES.iter().skip(index + 1) {
            assert_ne!(case.name, other.name);
        }
    }
    assert_eq!(CASES.len(), ALL.len());
}

#[test]
fn mtvt_s_low_bits_are_reported_only_with_the_address_written_back() {
    let table = 0x2f00_0100;
    let written = table | 0xfff;
    assert_eq!(
        verdict(
            Instruction::MtvtLowBits,
            &returned(0x2f00_01c0, [table, written, table, 0])
        ),
        Verdict::Reported
    );
    assert_eq!(
        verdict(
            Instruction::MtvtLowBits,
            &returned(0x2f00_01c0, [table, written, written, 0])
        ),
        Verdict::Unexpected
    );
}
