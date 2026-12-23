#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of the radio-free scenarios: the HIL base module and the AES
//! service over the USB Serial/JTAG console, without Wi-Fi. Its start (`start.rs`),
//! which alone names the chip, makes the engine that answers.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}

#[cfg(any(target_arch = "riscv32", test))]
mod services;
