#![cfg(not(target_os = "none"))]

#[test]
fn alarm_startup_requires_the_initialized_time_driver_authority_and_grants_move_alone() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    let scratch = tempfile::Builder::new()
        .prefix("time-driver-ready-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("own startup authority build directory");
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
            "soc/espressif/family/platform/executor/tests/chip-ui/time.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/time_lends_its_timer.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/alarm_grant.rs",
        ],
    );
}
