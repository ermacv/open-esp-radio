#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a Wi-Fi access point whose network runs on hart 1: `oer-hil-images-access-point` with another
//! start (`start.rs`), which alone names the chip.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
