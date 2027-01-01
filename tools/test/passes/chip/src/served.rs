//! An access point whole, for `oer-tools-test-passes-count`: its engine with fifteen clients' places over the chip's own port, the bridge, the network's
//! service with a socket behind it, and one hart's own order. Nothing of it runs on a chip. It is a program of its own,
//! for an access point's image has the engine of an access point alone.
#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "riscv32")]
extern crate alloc;

/// What the cases keep their frames and their network in.
#[cfg(target_arch = "riscv32")]
#[global_allocator]
static HEAP: emballoc::Allocator<0x20_0000> = emballoc::Allocator::new();

#[cfg(target_arch = "riscv32")]
#[path = "served/bss.rs"]
mod bss;
#[cfg(target_arch = "riscv32")]
#[path = "served/clients.rs"]
mod clients;
#[cfg(target_arch = "riscv32")]
#[path = "served/network.rs"]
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
#[allow(dead_code, reason = "each of the two programs has ways of its own")]
mod whole;

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
