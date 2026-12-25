#![no_std]
#![forbid(unsafe_code)]
//! What every image under a hardware test tells its host besides what a program over the
//! [host link](oer_protocols_host_link_wire) tells anybody: what its boot observed about itself,
//! and how the boot before it ended.
//!
//! The evidence is one target's: RISC-V trap registers (`mcause`, `mepc`, `mtval`, `mstatus`,
//! `mtvec`, `mtvt`), two harts, a CLIC line word, 192 interrupt sources and reset reasons named
//! after one vendor's reset sources. It contains no board paths, expected image hashes or vendor
//! ABI versions.

mod boot;

pub use boot::*;

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint GetBootStatus = "base/boot/get" => BootEvidence;
    topic BootEvidence = "base/boot";
}

/// Query the current boot without changing any radio state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetBootStatus;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
