#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! Two harts whose tasks wake each other (`hil/services/hart-1`). See the README.

#[cfg(target_arch = "riscv32")]
mod clock;
#[cfg(target_arch = "riscv32")]
mod harts;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod misses;
#[cfg(target_arch = "riscv32")]
mod stray;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
mod words;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
