//! What the executor's types refuse on the chip: a start's handle beside the future made around
//! it, another executor's alarm and timer, and what the `unsafe` blocks trust, forged. Each case
//! compiles as written and fails with its marked errors when `ui_reject` is set.
#![cfg(not(target_os = "none"))]

#[test]
fn each_case_is_refused() {
    oer_tools_test_ui_cases::run_chip(
        env!("CARGO_MANIFEST_DIR"),
        env!("CARGO_TARGET_TMPDIR"),
        "riscv32imafc-unknown-none-elf",
        &[
            ("oer-soc-espressif-family-platform-executor", Some("chip")),
            (
                "oer-soc-espressif-family-contracts-platform",
                Some("esp32s31"),
            ),
        ],
    );
}
