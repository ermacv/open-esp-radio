#![expect(
    clippy::cast_possible_truncation,
    reason = "the probe's first change: deleted, or moved onto HIL"
)]
#![cfg_attr(
    target_arch = "riscv32",
    expect(
        clippy::cast_sign_loss,
        reason = "the probe's first change: deleted, or moved onto HIL"
    )
)]
#![cfg_attr(
    target_arch = "riscv32",
    expect(
        clippy::let_underscore_must_use,
        reason = "the probe's first change: deleted, or moved onto HIL"
    )
)]
#![cfg_attr(target_arch = "riscv32", no_main)]
#![cfg_attr(target_arch = "riscv32", no_std)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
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
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the probe's first change: deleted, or moved onto HIL"
)]

//! Case C's sender (`tasks/154`, `159`, cell E of `161`): frames to the
//! peer it learns, on the receive ring's atoms over the radio domain the
//! probe holds itself. See the README.

// The waits' book: the radio reads it on the chip; the host tests it.
#[cfg(any(test, target_arch = "riscv32"))]
mod book;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the receiver's half is esp32s31-rx-ring's")
)]
mod case_c;
#[cfg(target_arch = "riscv32")]
mod diagnostic;
#[cfg(target_arch = "riscv32")]
mod image;
// The transmit queues' runs: the radio counts them on the chip; the host
// tests the counts.
#[cfg(any(test, target_arch = "riscv32"))]
mod lanes;
#[cfg(target_arch = "riscv32")]
mod pair;
#[cfg(target_arch = "riscv32")]
#[cfg(target_arch = "riscv32")]
#[expect(
    dead_code,
    reason = "the two probes share the radio module, each reading its own part: the receive phase is the receive ring's"
)]
mod radio;
// The receive ring's seat word: the receiver reads it on the chip
// (`#[path]`); the sender compiles it for its host tests alone.
#[cfg(test)]
mod seat;
#[cfg(target_arch = "riscv32")]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(target_arch = "riscv32")]
/// The targets the sender transmits at, before the regulatory ceiling
/// (`radio.rs`): the product's per-rate targets (`tasks/624`).
pub(crate) fn transmit_targets() -> oer_chips_esp32s31_radio_phy::PhyTxTargetPowerProfile {
    oer_chips_esp32s31_radio_phy::PhyTxTargetPowerProfile::PRODUCTION
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
