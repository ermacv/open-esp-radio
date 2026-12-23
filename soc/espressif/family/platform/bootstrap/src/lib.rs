#![expect(clippy::cast_possible_truncation, reason = "the rows no step rewrites")]
#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the rows no step rewrites"
)]
//! Staged bootstrap entry, application descriptor and payload relocation.
#[cfg(test)]
extern crate std;

mod app_descriptor;
pub use app_descriptor::{AppDescriptor, DescriptorError};
mod runtime;
pub mod stage_word;
pub mod startup;
pub use runtime::*;

#[doc(hidden)]
pub use oer_soc_espressif_family_contracts_layout::section;
#[cfg(target_arch = "riscv32")]
#[expect(unsafe_code, reason = "reset entry before the Rust stack exists")]
mod entry;
