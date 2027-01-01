//! A station and an access point on one radio, whole, for `oer-tools-test-passes-count`: the engine of both over the chip's own port, a
//! bridge to a network of each, and the network's service with a socket behind the one that works. Nothing of it runs on a chip. It is a
//! program of its own, for an image of both roles has an engine of its own.
#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "riscv32")]
extern crate alloc;

/// What the cases keep their frames and their network in.
#[cfg(target_arch = "riscv32")]
#[global_allocator]
static HEAP: emballoc::Allocator<0x20_0000> = emballoc::Allocator::new();

#[cfg(target_arch = "riscv32")]
#[path = "served/clients.rs"]
mod clients;
#[cfg(target_arch = "riscv32")]
#[path = "station/link.rs"]
mod link;
#[cfg(target_arch = "riscv32")]
#[path = "both/network.rs"]
mod network;
#[cfg(target_arch = "riscv32")]
mod port;
#[cfg(target_arch = "riscv32")]
mod radio;
#[cfg(target_arch = "riscv32")]
#[path = "a_radio_of_both.rs"]
mod role;
#[cfg(target_arch = "riscv32")]
mod says;
#[cfg(target_arch = "riscv32")]
mod told;
#[cfg(target_arch = "riscv32")]
#[allow(dead_code, reason = "each of the two programs has ways of its own")]
mod whole;

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
