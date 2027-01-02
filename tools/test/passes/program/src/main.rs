//! Passes of the data engine over the model of a port, and of the network's service over a wire, for `oer-tools-test-passes-count`, which
//! runs each of [`cases::CASES`] on the evaluator and counts between two marks. Nothing of it runs
//! on a chip.
#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "riscv32")]
extern crate alloc;

#[cfg(target_arch = "riscv32")]
mod cases;
#[cfg(target_arch = "riscv32")]
mod mdns;
#[cfg(target_arch = "riscv32")]
mod network;

/// What the model keeps its queues and its records in.
#[cfg(target_arch = "riscv32")]
#[global_allocator]
static HEAP: emballoc::Allocator<0x20_0000> = emballoc::Allocator::new();

/// The evaluator tells where it stays, and the count fails.
#[cfg(target_arch = "riscv32")]
#[panic_handler]
fn stops(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
