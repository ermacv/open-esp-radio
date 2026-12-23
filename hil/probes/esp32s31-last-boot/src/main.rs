#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! A program that ends as the host asks, each way a start is told of
//! (`hil/services/last-boot`). See the README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
