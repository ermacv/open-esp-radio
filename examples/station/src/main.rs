#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! A program that is a Wi-Fi station. It joins the network that its build names, leases an address, answers a ping and says
//! in its log where it stands. **It waits for its router for as long as that takes** (`link`, `settings`): one that
//! starts anew is away for a minute and more. See the README of the examples.

#[cfg(any(test, target_arch = "riscv32"))]
mod link;
#[cfg(target_arch = "riscv32")]
mod network;
#[cfg(target_arch = "riscv32")]
mod settings;
#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
