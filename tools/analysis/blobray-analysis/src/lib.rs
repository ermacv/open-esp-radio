//! Blobray analyses over the function records of `oer-tools-analysis-riscv-model`:
//! register-access recognition and record navigation. No filesystem, project
//! or ISA implementation.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::enum_glob_use,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_lossless,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::large_types_passed_by_value,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]
pub mod navigation;
pub mod registers;

/// Work whose limit is already passed: every checkpoint refuses.
#[cfg(test)]
fn exhausted() -> oer_tools_analysis_riscv_model::Work {
    let mut work = oer_tools_analysis_riscv_model::Work::new(0);
    work.checkpoint(1).expect_err("the limit is passed");
    work
}
