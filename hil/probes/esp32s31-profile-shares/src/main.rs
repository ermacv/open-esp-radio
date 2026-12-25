#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The profile's own check on the stand: a hart that spends known
//! shares of its time in two functions, one at an interrupt's level. See the
//! README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod spins;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
