#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a Wi-Fi station ([`oer_hil_images_station`]).

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
