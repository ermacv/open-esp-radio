#![cfg_attr(
    target_arch = "riscv32",
    expect(clippy::cast_possible_truncation, reason = "the rows no step rewrites")
)]
#![cfg_attr(target_arch = "riscv32", no_main, no_std)]
#![deny(clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! S31 cold boot: one reset root, bounded boot sequences, then stage two.

#[cfg_attr(
    not(target_arch = "riscv32"),
    expect(
        dead_code,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
mod profile;

#[cfg(target_arch = "riscv32")]
include!("entry.rs");

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
