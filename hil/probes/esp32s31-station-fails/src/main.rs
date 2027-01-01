#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! The image of `hil-station` whose radio is made to fail: the same start, the same settings, the same services, and one
//! service more that makes each cause of a stop that the radio asks for itself. See the README.

#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe writes a word that is its owner's, which is how the cause comes about"
)]
mod provoke;
#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
