#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The profile's own check on the stand: a hart that spends known
//! shares of its time in two functions, one at an interrupt's level. See the
//! README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod spins;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
