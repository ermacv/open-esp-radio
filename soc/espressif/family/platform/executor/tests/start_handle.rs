#![cfg(not(target_os = "none"))]

#[test]
fn a_start_s_handle_does_not_outlive_the_future_made_around_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    let scratch = tempfile::Builder::new()
        .prefix("start-handle-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("own start handle build directory");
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
        &["soc/espressif/family/platform/executor/tests/chip-ui/start_handle.rs"],
    );
}
