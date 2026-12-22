//! The vendor SDK's boot chain after the ROM: the second-stage bootloader
//! ([`second_stage`]) and the partitions ([`partitions`]). Both are facts of
//! the SDK, not of the chip, and each is kept apart from the other and from
//! the ROM, the chip's first stage (`oer_tools_chip_facts::RomBoot`): no
//! type joins them, and a reader takes the one it needs.
//!
//! A chip's files lie in `soc/<vendor>/<soc>/vendor/esp-idf/` ([`directory`]):
//! `second-stage.toml` and `partitions/applications.csv`. Nothing here
//! touches the file system: a [`Source`] reads the files, the tracked one
//! ([`tracked`]) for the build scripts.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::arithmetic_side_effects,
        clippy::unwrap_in_result,
        clippy::cast_possible_truncation,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

extern crate alloc;

use alloc::{format, string::String};

pub use oer_tools_chip_facts::{Error, Result, Source};

pub mod partitions;
pub mod second_stage;
pub mod tracked;

/// The directory of chip `chip`'s boot chain after the ROM, relative to the
/// root: its SDK's, ESP-IDF's.
pub fn directory(chip: &str) -> String {
    format!("soc/espressif/{chip}/vendor/esp-idf")
}
