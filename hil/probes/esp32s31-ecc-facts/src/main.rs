#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![forbid(unsafe_code)]

//! The ECC accelerator's facts on the stand (`tasks/718`): the host asks for
//! one calculation at a time over HIL; the image runs it and answers with
//! what the hardware showed and its time in the hart's cycles. See the
//! README.

#[cfg(target_arch = "riscv32")]
mod bench;
#[cfg(target_arch = "riscv32")]
mod clocks;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod operate;
#[cfg(target_arch = "riscv32")]
mod software;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
