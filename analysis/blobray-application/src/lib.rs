//! Blobray operations inside the calling process.
//!
//! Callers supply captured executables as bytes, each identified by the
//! SHA-256 of its content; requests name executables, objects and symbols by
//! that identity. No project, store, journal or worker participates, and every
//! result stays with the caller.
#![expect(clippy::string_slice, reason = "the sites are the host line's debt")]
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
#![expect(
    clippy::else_if_without_else,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(clippy::cast_lossless, reason = "the sites are the host line's debt")]
#![forbid(unsafe_code)]

use oer_analysis_blobray_artifacts::inspect_source;
use oer_analysis_blobray_domain::*;
use oer_analysis_riscv_model::*;

/// Runs `$body` once, with `$space` the space of the positions `$start`
/// names: a function's records are read in one space, chosen here by its
/// file's kind, and the body is written once for both.
macro_rules! in_space {
    ($start:expr, $space:ident => $body:block) => {
        match $start {
            oer_analysis_riscv_model::CodeStart::Image(_) => {
                type $space = oer_portable_values_address_space::Image;
                $body
            }
            oer_analysis_riscv_model::CodeStart::Section(_) => {
                type $space = oer_portable_values_address_space::Section;
                $body
            }
        }
    };
}

pub mod access_groups;
pub mod call_arguments;
pub mod captured;
pub mod data;
pub mod declarations;
pub mod field;
pub mod in_process;
pub mod instruction_sets;
pub mod library;
pub mod mmio_diff;
pub mod names;
pub mod parameter_origins;
pub mod references;
mod registers;
pub mod sets;
pub mod symbols;

pub mod signatures;

/// Work whose limit is already passed: every checkpoint refuses.
#[cfg(test)]
fn exhausted() -> Work {
    let mut work = Work::new(0);
    work.checkpoint(1).expect_err("the limit is passed");
    work
}
