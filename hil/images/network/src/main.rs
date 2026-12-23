#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The HIL image of a network without a radio: its Ethernet frames come from the
//! host over the HIL console. The group's setup places the network and makes its
//! service, which runs in a task of its own; the group's future echoes over UDP
//! and over TCP; the application's future is the console.

#[cfg(target_arch = "riscv32")]
include!("entry.rs");
#[cfg(not(target_arch = "riscv32"))]
fn main() {}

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
