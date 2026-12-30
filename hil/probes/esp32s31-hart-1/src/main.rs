#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]

//! Two harts whose tasks wake each other (`hil/services/hart-1`). See the README.

#[cfg(target_arch = "riscv32")]
mod clock;
#[cfg(target_arch = "riscv32")]
mod copies;
#[cfg(target_arch = "riscv32")]
mod doors;
#[cfg(target_arch = "riscv32")]
mod ends;
#[cfg(target_arch = "riscv32")]
mod harts;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod misses;
#[cfg(target_arch = "riscv32")]
mod stray;
#[cfg(target_arch = "riscv32")]
mod texts;
#[cfg(target_arch = "riscv32")]
mod waits;
#[cfg(target_arch = "riscv32")]
mod whole;
#[cfg(target_arch = "riscv32")]
mod words;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
