#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! A program that logs: once a second its task says how long it runs. The line's text stays in
//! the ELF, and `cargo fw monitor log` shows it. After three seconds it says its verdict, by which
//! `cargo fw run log` ends.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
