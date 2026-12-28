#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The ECC accelerator's facts on the stand: the host asks for
//! one calculation at a time over HIL; the image runs it and answers with
//! what the hardware showed and its time in the hart's cycles. See the
//! README.

#[cfg(target_arch = "riscv32")]
mod bench;
#[cfg(target_arch = "riscv32")]
mod clocks;
#[cfg(target_arch = "riscv32")]
mod hashes;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod operate;
#[cfg(target_arch = "riscv32")]
mod software;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
