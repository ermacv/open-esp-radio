#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! A program that ends as the host asks, each way a start is told of
//! (`hil/services/last-boot`). See the README.

#[cfg(target_arch = "riscv32")]
mod analog;
#[cfg(target_arch = "riscv32")]
mod baseband;
#[cfg(target_arch = "riscv32")]
mod ends;
#[cfg(target_arch = "riscv32")]
mod flash;
#[cfg(target_arch = "riscv32")]
mod gates;
#[cfg(target_arch = "riscv32")]
mod harts;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe loads from a page that nothing maps, which is what it asks of the hart"
)]
mod unmapped;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
