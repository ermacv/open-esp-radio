#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a network without a radio: its Ethernet frames come from the
//! host over the HIL console. The start (`start.rs`), which alone names the chip,
//! places the network and gives the executor three futures: the network's service,
//! its users, which echo over UDP and over TCP, and the console.

#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}

#[cfg(any(target_arch = "riscv32", test))]
mod cable;
#[cfg(any(target_arch = "riscv32", test))]
mod channel;
#[cfg(any(target_arch = "riscv32", test))]
mod echo;
#[cfg(any(target_arch = "riscv32", test))]
mod place;
#[cfg(any(target_arch = "riscv32", test))]
mod port;
#[cfg(any(target_arch = "riscv32", test))]
mod services;
#[cfg(test)]
mod tests;
