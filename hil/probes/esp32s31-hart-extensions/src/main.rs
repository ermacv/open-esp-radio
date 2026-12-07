#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]

//! Which of the ISA extensions the chip facts name the S31's hart 1
//! executes: one instruction of each of Zba, Zbb, Zbs and Zcb, every Zcmp
//! form (the order of a push's words, the returning pops, the moves, a push
//! at `MIE` = 0 with an interrupt pending), Zcmt's two table jumps and
//! Zifencei's `fence.i`, each under the probe's own trap handler. The host
//! asks for a case over HIL; hart 1 runs it and the image answers with what
//! it left. See the README.

#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe owns its cases' machine code and trap handler"
)]
mod cases;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
