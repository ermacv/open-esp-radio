#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]

//! Which of the ISA extensions the chip facts name the S31's boot hart
//! executes: one instruction of each of Zba, Zbb, Zbs and Zcb, every Zcmp
//! form (the order of a push's words, the returning pops, the moves, a push
//! at `MIE` = 0 with an interrupt pending), Zcmt's two table jumps and
//! Zifencei's `fence.i`, each under the probe's own trap handler, which
//! answers an illegal instruction as the case's result. See the README.

#[cfg(any(target_arch = "riscv32", test))]
mod report;

#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe owns its cases' machine code and trap handler"
)]
mod cases;

#[cfg(target_arch = "riscv32")]
include!("entry.rs");
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
