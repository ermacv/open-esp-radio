#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! The chip asked to sleep lightly, with its console off USB (`hil/services/light-sleep`). See the
//! README.

#[cfg(target_arch = "riscv32")]
mod both;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod late;
#[cfg(target_arch = "riscv32")]
mod record;
#[cfg(target_arch = "riscv32")]
mod rest;
#[cfg(target_arch = "riscv32")]
mod second;
#[cfg(target_arch = "riscv32")]
mod voltage;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
