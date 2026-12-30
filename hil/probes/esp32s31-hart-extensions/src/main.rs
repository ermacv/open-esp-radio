#![cfg_attr(target_arch = "riscv32", no_std, no_main)]

//! Which of the ISA extensions the chip facts name the S31's hart 1
//! executes: one instruction of each of Zba, Zbb, Zbs and Zcb, every Zcmp
//! form (the order of a push's words, the returning pops, the moves, a push
//! at `MIE` = 0 with an interrupt pending) and Zifencei's `fence.i`, each under the probe's own trap handler. The host
//! asks for a case over HIL; hart 1 runs it and the image answers with what
//! it left. See the README.

#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe owns its cases' machine code and trap handler"
)]
mod cases;
#[cfg(target_arch = "riscv32")]
#[allow(clippy::all, clippy::pedantic, clippy::restriction)]
#[expect(
    unsafe_code,
    reason = "MEASURE: the probe owns the lines of code that it walks"
)]
mod depth;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
