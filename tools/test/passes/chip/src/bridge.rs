//! Passes of the data engine over the chip's own port with the bridge to a network behind it, for `oer-tools-test-passes-count`, which runs
//! them on the evaluator with models of the devices behind its bus. Nothing of it runs on a chip. It is a
//! program of its own so that each has one engine, as an image has: a second one is compiled otherwise.
#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "riscv32")]
extern crate alloc;

/// What the network of the cases keeps its frames in.
#[cfg(target_arch = "riscv32")]
#[global_allocator]
static HEAP: emballoc::Allocator<0x20_0000> = emballoc::Allocator::new();

#[cfg(target_arch = "riscv32")]
mod cases;
#[cfg(target_arch = "riscv32")]
#[path = "bridged.rs"]
mod network;
#[cfg(target_arch = "riscv32")]
mod port;
#[cfg(target_arch = "riscv32")]
mod radio;
#[cfg(target_arch = "riscv32")]
#[path = "access_point.rs"]
mod role;
#[cfg(target_arch = "riscv32")]
mod says;
#[cfg(target_arch = "riscv32")]
mod ways;

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
