//! The PHY's ownership on the chip: each `tests/chip-ui` case compiles as
//! written and fails with its marked error when `ui_reject` is set.

#[test]
fn the_guards_hold_what_the_types_say() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .expect("the PHY is below chips/esp32s31/radio");
    let scratch = tempfile::Builder::new()
        .prefix("phy-ownership-chip-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("own chip UI build directory");
    oer_tools_test_ui_cases::run_chip(
        root,
        scratch.path(),
        "riscv32imafc-unknown-none-elf",
        &[("oer-chips-esp32s31-radio-phy", None)],
        &[
            "chips/esp32s31/radio/phy/tests/chip-ui/an_operation_cannot_keep_the_registers.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_second_registration_while_a_guard_lives.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_view_after_a_channel_selection.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_operation_with_a_view_the_close_took.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_reunion_while_a_guard_lives.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_forged_guard.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_close_of_closed_rf.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_view_beside_a_view.rs",
            "chips/esp32s31/radio/phy/tests/chip-ui/no_channel_registers_without_the_right.rs",
        ],
    );
}
