#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]

//! What the flash controller's reset clears (tasks/711, Q-C3). The host
//! asks over HIL for the flash controllers' words, the flash MMU's
//! entries, the reset's pulse and a word read through the flash's window,
//! and for a flash page read by loads while core 0's instruction bus to
//! the cache is shut (Q3); the image answers each. See the README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod shut;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe reads words through the flash's window, at addresses the MMU maps"
)]
mod window;
#[cfg(target_arch = "riscv32")]
mod words;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
