use super::*;

#[test]
fn an_examination_names_each_hart_s_registers_or_why_it_was_not_read() {
    let examination = BoardExamination {
        harts: vec![
            HartView {
                target: String::from("chip.cpu0"),
                state: HartState::Examined(vec![
                    (String::from("pc"), Some(0x2f81_f5a2)),
                    (String::from("mtval"), None),
                ]),
            },
            HartView {
                target: String::from("chip.cpu1"),
                state: HartState::Unexamined(String::from("Target not examined yet")),
            },
        ],
        reset_cause: Some(3),
        boot_stage: Some(BootStageRead {
            word: RUNTIME_ENTERED,
            stage: BootStage::read(RUNTIME_ENTERED),
        }),
    };
    assert_eq!(
        examination.record(),
        serde_json::json!({
            "harts": [
                {"target": "chip.cpu0", "registers": {"pc": 0x2f81_f5a2_u32, "mtval": null}},
                {"target": "chip.cpu1", "unexamined": "Target not examined yet"},
            ],
            "reset_cause": 3,
            "boot_stage": {"word": "0xb0070009", "stage": "RUNTIME"},
        })
    );
    // A word that records no stage keeps its raw value; an unread word is
    // null.
    let garbage = BoardExamination {
        harts: Vec::new(),
        reset_cause: None,
        boot_stage: Some(BootStageRead {
            word: 0xdead_beef,
            stage: None,
        }),
    };
    assert_eq!(
        garbage.record()["boot_stage"],
        serde_json::json!({"word": "0xdeadbeef", "stage": null})
    );
    let unread = BoardExamination {
        boot_stage: None,
        ..garbage
    };
    assert!(unread.record()["boot_stage"].is_null());
}

/// The word of the runtime's entry (`BootStage::RuntimeEntered`).
const RUNTIME_ENTERED: u32 = 0xb007_0009;

/// The reset cause's word and the boot's stage word of one examination.
const CAUSE: Address<Image> = Address::new(0x2070_1030);
const STAGE: Address<Image> = Address::new(0x2e00_7fe4);

#[test]
fn a_stage_word_that_records_no_stage_is_kept_with_no_stage() {
    for word in [
        0,
        0xdead_beef,
        0xb007_ffff,
        BootStage::RuntimeEntered.word() ^ 0x0100_0000,
    ] {
        assert_eq!(
            boot_stage_at(&[(CAUSE, Some(3)), (STAGE, Some(word))], STAGE),
            Some(BootStageRead { word, stage: None }),
            "{word:#x}"
        );
    }
}

#[test]
fn the_stage_is_read_at_its_own_address_never_at_the_reset_cause_s() {
    let (start, runtime) = (BootStage::Start.word(), BootStage::RuntimeEntered.word());
    for (cause, stage, expected) in [
        (runtime, start, BootStage::Start),
        (start, runtime, BootStage::RuntimeEntered),
    ] {
        for words in [
            [(CAUSE, Some(cause)), (STAGE, Some(stage))],
            [(STAGE, Some(stage)), (CAUSE, Some(cause))],
        ] {
            assert_eq!(
                boot_stage_at(&words, STAGE),
                Some(BootStageRead {
                    word: stage,
                    stage: Some(expected),
                })
            );
        }
    }
    assert_eq!(
        boot_stage_at(&[(CAUSE, Some(runtime)), (STAGE, None)], STAGE),
        None
    );
    assert_eq!(boot_stage_at(&[(CAUSE, Some(runtime))], STAGE), None);
}

#[test]
fn the_power_on_code_is_the_field_s_value_of_the_profile_s_name() {
    use oer_build_registers_model::synthetic;
    let fs = synthetic::edited::<&str, &str, &str>(&[]).expect("the synthetic chip");
    let model = synthetic::load(&fs).expect("the synthetic chip loads").0;
    let profile = |power_on: &str| oer_build_chip_facts::ResetCause {
        field: "RADIO0.RAD_CONFIG.MODE".into(),
        power_on: power_on.into(),
    };
    let field = ResetCauseField::of(&model, &profile("TURBO")).expect("TURBO is a value");
    assert_eq!(
        (
            field.bit_offset.get(),
            field.bit_width.get(),
            field.power_on
        ),
        (8, 2, 2)
    );
    let refusal = ResetCauseField::of(&model, &profile("WARP")).expect_err("WARP is none");
    assert!(refusal.contains("has no value WARP"), "{refusal}");
}
