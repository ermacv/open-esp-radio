#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a network without a radio, on one hart. The start (`start.rs`),
//! which alone names the chip, places the network and gives the executor three futures:
//! the network's service, its users, which echo over UDP and over TCP, and the console.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
