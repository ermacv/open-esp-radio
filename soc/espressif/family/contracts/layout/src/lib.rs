#![no_std]

//! Staged-boot layout contract of the Espressif chips.
//!
//! A staged image boots in two stages: the ESP-IDF second-stage bootloader
//! loads a Flash-resident bootstrap, which initializes PSRAM, copies the
//! separately linked stage-two runtime there and enters it. The bootstrap and
//! the stage-two runtime share these definitions, which are not known to each other.
//!
//! [`boot`] names the one hart that boots; [`handoff`] the entry of a secondary hart; [`zeroed`] the input sections the
//! boot zeroes; [`section!`] the input section names the code writes, each one a
//! row of the family's links places; [`statics`] the statics of the sections
//! whose first content the boot decides; `texts` the word that names an image's texts. The links read the same layout from the
//! chip's facts (`oer-build-chip-render`'s `link`).
//!
//! What separate programs read has packages of its own beside this one: the words a start leaves
//! (`oer-soc-espressif-family-starts`), the stage-two image's header (`oer-soc-espressif-family-stage-two`) and the address
//! map's type (`oer-soc-espressif-family-memory-map`).

pub mod boot;
pub mod handoff;
pub mod statics;
#[cfg(target_arch = "riscv32")]
pub mod texts;
pub mod zeroed;

include!(concat!(env!("OUT_DIR"), "/sections.rs"));
