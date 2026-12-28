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
    endpoint GetStackDepths = "base/stacks/get" => StackDepths;
    topic StackDepths = "base/stacks";
    endpoint GetUnservedLines = "base/unserved/get" => UnservedLines;
    topic UnservedLines = "base/unserved";
}

/// Query the current boot without changing any radio state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetBootStatus;

/// Ask how deep the image's stacks were written since its start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetStackDepths;

/// How deep each hart's stacks were written since the start, by the hart's number: at least so
/// much of them was used. A hart that the image does not run has zeros.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StackDepths {
    pub harts: [HartStacks; 2],
}

/// The octets of one hart's two stacks, from the top down to the deepest word written.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HartStacks {
    pub task: u32,
    pub interrupt: u32,
}

/// Ask which interrupts came though nobody serves them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetUnservedLines;

/// The lines of each hart's interrupt controller that raised an interrupt since the chip's reset though
/// the image has no handler for them, by the hart's number: a bit a line, the first line's the lowest.
/// Each was closed at its first entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct UnservedLines {
    pub harts: [u64; 2],
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
