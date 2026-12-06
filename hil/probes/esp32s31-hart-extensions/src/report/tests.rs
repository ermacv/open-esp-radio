use super::*;

const CLEAN: Run = Run {
    value: 0,
    words: [0; 4],
    trap: None,
    interrupts: 0,
};

fn run(value: u32, words: [u32; 4]) -> Run {
    Run {
        value,
        words,
        ..CLEAN
    }
}

#[test]
fn an_illegal_instruction_is_its_own_verdict_and_any_other_trap_a_fault() {
    let illegal = Run {
        trap: Some(Trap {
            cause: ILLEGAL_INSTRUCTION,
            pc: 0x4000_0100,
            value: 0xb842,
        }),
        ..CLEAN
    };
    let misaligned = Run {
        trap: Some(Trap {
            cause: 6,
            pc: 0x4000_0100,
            value: 0x4000_0002,
        }),
        ..CLEAN
    };
    for case in Case::ALL {
        assert_eq!(verdict(case, &illegal), Verdict::Illegal, "{case:?}");
        assert_eq!(verdict(case, &misaligned), Verdict::Fault, "{case:?}");
    }
}

#[test]
fn each_extension_s_value_is_the_specification_s() {
    assert_eq!(verdict(Case::Zba, &run(11, [0; 4])), Verdict::Expected);
    assert_eq!(verdict(Case::Zba, &run(13, [0; 4])), Verdict::Unexpected);
    assert_eq!(verdict(Case::Zbb, &run(15, [0; 4])), Verdict::Expected);
    assert_eq!(
        verdict(Case::Zbs, &run(0x8000_0000, [0; 4])),
        Verdict::Expected
    );
    assert_eq!(verdict(Case::ZcbMul, &run(42, [0; 4])), Verdict::Expected);
    assert_eq!(verdict(Case::ZcbLbu, &run(0x33, [0; 4])), Verdict::Expected);
    assert_eq!(
        verdict(Case::ZcbLbu, &run(0x44, [0; 4])),
        Verdict::Unexpected
    );
    assert_eq!(verdict(Case::FenceI, &run(1, [0; 4])), Verdict::Expected);
    assert_eq!(
        verdict(Case::Misa, &run(0x4000_1105, [0; 4])),
        Verdict::Reported
    );
}

#[test]
fn a_push_s_words_lie_from_ra_up_to_the_highest_saved_register() {
    let order = [RA_MARK, S0_MARK, S1_MARK, S2_MARK];
    assert_eq!(verdict(Case::Push, &run(1, order)), Verdict::Expected);
    // The order a sibling chip's `PUSH_REVERSED` names.
    let reversed = [S2_MARK, S1_MARK, S0_MARK, RA_MARK];
    assert_eq!(verdict(Case::Push, &run(1, reversed)), Verdict::Unexpected);
    // The words in order, but the pop did not give the registers back.
    assert_eq!(verdict(Case::Push, &run(0, order)), Verdict::Unexpected);
}

#[test]
fn a_returning_pop_returns_with_s0_restored_and_popretz_clears_a0() {
    let restored = [S0_MARK, 0, 0, 0];
    assert_eq!(
        verdict(Case::PopRet, &run(CALLEE_A0, restored)),
        Verdict::Expected
    );
    assert_eq!(
        verdict(Case::PopRet, &run(CALLEE_A0, [0x77, 0, 0, 0])),
        Verdict::Unexpected
    );
    assert_eq!(verdict(Case::PopRetZ, &run(0, restored)), Verdict::Expected);
    assert_eq!(
        verdict(Case::PopRetZ, &run(CALLEE_A0, restored)),
        Verdict::Unexpected
    );
}

#[test]
fn the_moves_and_the_table_jumps_leave_their_marks() {
    let pair = [S0_MARK, S1_MARK, 0, 0];
    assert_eq!(
        verdict(Case::MoveToArguments, &run(0, pair)),
        Verdict::Expected
    );
    assert_eq!(verdict(Case::MoveToSaved, &run(0, pair)), Verdict::Expected);
    assert_eq!(
        verdict(Case::MoveToSaved, &run(0, [S1_MARK, S0_MARK, 0, 0])),
        Verdict::Unexpected
    );
    let jumps = [JT_MARK, JALT_MARK, 0x40, 0x40];
    assert_eq!(verdict(Case::TableJump, &run(0, jumps)), Verdict::Expected);
    // `jvt` not restored.
    let kept = [JT_MARK, JALT_MARK, 0x4000_0040, 0];
    assert_eq!(verdict(Case::TableJump, &run(0, kept)), Verdict::Unexpected);
}

#[test]
fn a_masked_push_passes_only_beside_a_control_that_saw_a_take() {
    let taken = Run {
        interrupts: 1,
        ..CLEAN
    };
    assert_eq!(verdict(Case::Control, &taken), Verdict::Expected);
    assert_eq!(verdict(Case::Control, &CLEAN), Verdict::Unexpected);
    let held = run(0x1800, [1, 0, 0, 0]);
    assert_eq!(verdict(Case::PushMasked, &held), Verdict::Expected);
    // `cm.push` set MIE.
    let enabled = run(0x1800 | MSTATUS_MIE, [1, 0, 0, 0]);
    assert_eq!(verdict(Case::PushMasked, &enabled), Verdict::Unexpected);
    // The pended interrupt was taken.
    let took = Run {
        interrupts: 1,
        ..held
    };
    assert_eq!(verdict(Case::PushMasked, &took), Verdict::Unexpected);
}

#[test]
fn a_line_names_the_case_its_verdict_and_what_it_left() {
    let mut text = Line::new();
    line(Case::Zba, &run(11, [1, 2, 0xdead_beef, 0]), &mut text);
    assert_eq!(
        text.as_bytes(),
        b"OER-PROBE hart-extensions zba-sh1add expected value=0x0000000b \
words=0x00000001,0x00000002,0xdeadbeef,0x00000000 interrupts=0"
    );
    let trapped = Run {
        trap: Some(Trap {
            cause: ILLEGAL_INSTRUCTION,
            pc: 0x4200_1234,
            value: 0xbe42,
        }),
        interrupts: 2,
        ..CLEAN
    };
    let mut text = Line::new();
    line(Case::PopRet, &trapped, &mut text);
    assert_eq!(
        text.end(),
        b"OER-PROBE hart-extensions zcmp-popret illegal mcause=0x00000002 \
mepc=0x42001234 mtval=0x0000be42 interrupts=2\r\n"
    );
}

#[test]
fn every_case_has_its_own_name() {
    for (index, case) in Case::ALL.iter().enumerate() {
        for other in Case::ALL.iter().skip(index + 1) {
            assert_ne!(case.name(), other.name());
        }
    }
}
