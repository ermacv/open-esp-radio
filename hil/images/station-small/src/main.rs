#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a Wi-Fi station with the least memory of its radio: `oer-hil-images-station` with other
//! numbers in its manifest.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
