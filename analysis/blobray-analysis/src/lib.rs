//! Blobray analyses over the function records of `oer-analysis-riscv-model`:
//! register-access recognition and record navigation. No filesystem, project
//! or ISA implementation.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "the sites are the host line's debt"
)]
#![expect(clippy::cast_sign_loss, reason = "the sites are the host line's debt")]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the sites are the host line's debt"
    )
)]
#![cfg_attr(
    not(test),
    expect(clippy::enum_glob_use, reason = "the sites are the host line's debt")
)]
#![expect(
    clippy::else_if_without_else,
    reason = "the sites are the host line's debt"
)]
#![expect(clippy::cast_lossless, reason = "the sites are the host line's debt")]
#![forbid(unsafe_code)]
pub mod navigation;
pub mod registers;

/// Work whose limit is already passed: every checkpoint refuses.
#[cfg(test)]
fn exhausted() -> oer_analysis_riscv_model::Work {
    let mut work = oer_analysis_riscv_model::Work::new(0);
    work.checkpoint(1).expect_err("the limit is passed");
    work
}
