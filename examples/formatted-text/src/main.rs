#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! Text formatted on the chip: once a second the application reads its
//! sources through trait objects and writes a line of each that changed to the
//! console, built with `core::fmt`.
//!
//! Library code does none of this ("Static call graph"): an application may,
//! in its own tasks, with the size of its task's stack declared in the
//! manifest. The image's interrupt stacks stay proven beside it.

#[cfg(target_arch = "riscv32")]
mod report;
#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}

#[cfg(any(target_arch = "riscv32", test))]
mod line;
#[cfg(any(target_arch = "riscv32", test))]
mod whole;
