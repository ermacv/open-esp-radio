#![expect(
    clippy::cast_possible_truncation,
    reason = "the probe's first change: deleted, or moved onto HIL"
)]
#![cfg_attr(
    target_arch = "riscv32",
    expect(
        clippy::let_underscore_must_use,
        reason = "the probe's first change: deleted, or moved onto HIL"
    )
)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects
    )
)]
#![cfg_attr(target_arch = "riscv32", no_main)]
#![cfg_attr(target_arch = "riscv32", no_std)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
// A report, never a gate: every move above 256 bytes is a warning
// (`large_assignments`), and every future above `future-size-threshold`
// (`clippy::large_futures`).
#![cfg_attr(target_arch = "riscv32", feature(large_assignments))]
#![cfg_attr(target_arch = "riscv32", move_size_limit = "256")]
#![warn(large_assignments, clippy::large_futures)]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the probe's first change: deleted, or moved onto HIL"
)]

//! The receive ring's atoms on the stand (`tasks/277`, `281`): over the
//! radio domain the probe holds, case C's frames from the sender served by
//! the product's ring. See the README.

#[path = "../../esp32s31-case-c-sender/src/case_c.rs"]
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "the sender's half is esp32s31-case-c-sender's")
)]
mod case_c;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/diagnostic.rs"]
mod diagnostic;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/pair.rs"]
mod pair;
#[cfg(target_arch = "riscv32")]
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/radio.rs"]
mod radio;
#[cfg(target_arch = "riscv32")]
mod receive;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::*;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
