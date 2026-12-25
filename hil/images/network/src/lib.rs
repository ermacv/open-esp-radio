#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What a HIL image of a network without a radio is made of: its Ethernet frames come
//! from the host over the HIL console. Two images start it: this package's own, with
//! one hart, and `oer-hil-images-network-two-harts`, whose network is hart 1's. A start
//! alone names the chip; the rest is here and runs in the tests too.

pub mod cable;
pub mod channel;
pub mod echo;
pub mod place;
pub mod port;
pub mod services;
#[cfg(test)]
mod tests;
