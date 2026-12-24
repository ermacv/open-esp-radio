#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! A program that ends as the host asks, each way a start is told of
//! (`hil/services/last-boot`). See the README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe loads from a page that nothing maps, which is what it asks of the hart"
)]
mod unmapped;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
