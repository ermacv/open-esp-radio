#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a network on hart 1: `oer-hil-images-network` with another start
//! (`start.rs`), which alone names the chip. Hart 0 runs the console, hart 1 the network's
//! service and its users.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
