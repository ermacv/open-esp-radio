#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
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
    reason = "the rows no step rewrites"
)]

//! Staged-boot layout contract of the Espressif chips.
//!
//! A staged image boots in two stages: the ESP-IDF second-stage bootloader
//! loads a Flash-resident bootstrap, which initializes PSRAM, copies the
//! separately linked stage-two runtime there and enters it. The bootstrap,
//! the stage-two runtime and the host image packer share these definitions;
//! each chip's platform (`soc/<vendor>/<soc>/platform/layout`) states its address map as a [`Layout`].
//!
//! [`boot`] names the one hart that boots; [`boot_stage`] the word that
//! keeps the last stage a boot reached; [`memory`] owns the address map
//! type; [`stage_two`] the image header and the place of its checksum that the
//! bootstrap validates before handoff; [`zeroed`] the input sections the boot
//! zeroes; [`section!`] the input section names the code writes, each one a
//! row of the family's links places; [`statics`] the statics of the sections
//! whose first content the boot decides. The links read the same layout from the
//! chip's facts (`oer-build-chip-render`'s `link`).

pub mod boot;
pub mod boot_stage;
pub mod handoff;
pub mod memory;
pub mod stage_two;
pub mod statics;
pub mod zeroed;

pub use memory::{Layout, LayoutFault, LinkAlignments, Region};

include!(concat!(env!("OUT_DIR"), "/sections.rs"));
