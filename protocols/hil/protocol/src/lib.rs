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

use oer_protocols_host_link_wire::CRASH_ADDRESSES;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint GetBootStatus = "base/boot/get" => BootEvidence;
    topic BootEvidence = "base/boot";
    endpoint GetStackDepths = "base/stacks/get" => StackDepths;
    topic StackDepths = "base/stacks";
    endpoint GetUnservedLines = "base/unserved/get" => UnservedLines;
    topic UnservedLines = "base/unserved";
    endpoint GetTime = "base/time/get" => DeviceTime;
    topic DeviceTime = "base/time";
    endpoint GetCrashStack = "base/crash-stack/get" => CrashStack;
    topic CrashStack = "base/crash-stack";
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

/// Ask for the device's time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetTime;

/// What the device's clock has counted since its zero, whole; none where it says a time before that.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct DeviceTime {
    pub micros: Option<u64>,
}

/// Ask which addresses of code lay on the stack of the exception that ended the last start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetCrashStack;

/// The addresses of the image's code that lay above `sp`, from there up, in an interrupt that an
/// exception ended: those of live frames among older ones, which the host tells apart by the
/// image's ELF. Empty where the last start ended otherwise, or on the stack of a task.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct CrashStack {
    pub found: heapless::Vec<FoundAddress, CRASH_ADDRESSES>,
}

/// An address of code on a stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FoundAddress {
    /// The words of four octets between `sp` and it.
    pub words: u16,
    pub address: u32,
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
