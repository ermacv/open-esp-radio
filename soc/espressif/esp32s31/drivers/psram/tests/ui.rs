//! The loan of the PSRAM's bytes, compiled for the chip: each case builds
//! as written and fails with its marked error when `ui_reject` is set.

#[test]
fn psram_mapping_owns_its_single_loan() {
    oer_tools_test_ui_cases::run_chip(
        env!("CARGO_MANIFEST_DIR"),
        env!("CARGO_TARGET_TMPDIR"),
        "riscv32imafc-unknown-none-elf",
        &[("oer-soc-espressif-esp32s31-drivers-psram", None)],
    );
}
