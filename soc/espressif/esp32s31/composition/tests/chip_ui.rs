//! The order of a program's start, which its types alone hold: each `tests/chip-ui` case compiles
//! as written and fails with its marked error when `ui_reject` is set.
#![cfg(not(target_os = "none"))]

#[test]
fn a_program_starts_in_its_order_alone() {
    oer_tools_test_ui_cases::run_chip(
        env!("CARGO_MANIFEST_DIR"),
        env!("CARGO_TARGET_TMPDIR"),
        "riscv32imafc-unknown-none-elf",
        &[("oer-soc-espressif-esp32s31-composition", None)],
    );
}
