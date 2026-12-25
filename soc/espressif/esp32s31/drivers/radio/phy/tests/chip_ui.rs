//! The PHY's ownership on the chip: each `tests/chip-ui` case compiles as
//! written and fails with its marked error when `ui_reject` is set.

#[test]
fn the_guards_hold_what_the_types_say() {
    oer_tools_test_ui_cases::run_chip(
        env!("CARGO_MANIFEST_DIR"),
        env!("CARGO_TARGET_TMPDIR"),
        "riscv32imafc-unknown-none-elf",
        &[("oer-soc-espressif-esp32s31-drivers-radio-phy", None)],
    );
}
