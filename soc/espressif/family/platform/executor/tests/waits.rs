#![cfg(not(target_os = "none"))]

#[test]
fn an_executor_waits_by_its_own_alarm_and_its_timers_stay_with_the_place_of_their_deadlines() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    let scratch = tempfile::Builder::new()
        .prefix("executor-waits-")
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
            "soc/espressif/family/platform/executor/tests/chip-ui/time.rs",
            "soc/espressif/family/platform/executor/tests/chip-ui/time_lends_its_timer.rs",
        ],
    );
}
