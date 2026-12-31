#![cfg_attr(
    target_arch = "riscv32",
    expect(clippy::cast_possible_truncation, reason = "761/4")
)]
#![cfg_attr(target_arch = "riscv32", no_main, no_std)]

//! S31 cold boot: one reset root, bounded boot sequences, then stage two.

#[cfg_attr(
    not(target_arch = "riscv32"),
    expect(dead_code, reason = "the chip's entry alone calls it")
)]
mod profile;

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(target_arch = "riscv32")]
include!("entry.rs");

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
