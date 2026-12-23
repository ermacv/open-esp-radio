#![cfg(not(target_os = "none"))]

#[test]
fn what_the_blocks_trust_no_safe_code_forges() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    let scratch = tempfile::Builder::new()
        .prefix("trusted-types-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("own build directory");
    oer_tools_test_ui_cases::run_chip(
        &root,
        scratch.path(),
        "riscv32imafc-unknown-none-elf",
        &[
            ("oer-soc-espressif-family-platform-executor", Some("chip")),
            (
                "oer-soc-espressif-family-contracts-platform",
                Some("esp32s31"),
            ),
        ],
        &[
            "soc/espressif/family/platform/executor/tests/chip-ui/round_needs_its_vector.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/waker_functions.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/level_place.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/level_rest.rs",
        ],
    );
}
