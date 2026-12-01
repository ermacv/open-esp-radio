#![allow(
    clippy::disallowed_methods,
    reason = "test code: what the in-tests options of clippy.toml do not cover"
)]
//! Each `tests/ui` case compiles as written and fails with its marked errors
//! when `ui_reject` is set.

#[test]
fn ui() {
    oer_tools_test_ui_cases::run(env!("CARGO_MANIFEST_DIR"), env!("CARGO_TARGET_TMPDIR"), &[]);
}
