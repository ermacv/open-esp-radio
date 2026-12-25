#![expect(clippy::cast_possible_truncation, reason = "the radio's probes")]
#![cfg_attr(
    target_arch = "riscv32",
    expect(clippy::let_underscore_must_use, reason = "the radio's probes")
)]
#![cfg_attr(target_arch = "riscv32", no_main)]
#![cfg_attr(target_arch = "riscv32", no_std)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![expect(clippy::arithmetic_side_effects, reason = "the radio's probes")]

//! Case C's sender (cell E's too): frames to the
//! peer it learns, on the receive ring's atoms over the radio domain the
//! probe holds itself. See the README.

#[cfg(target_arch = "riscv32")]
mod apart;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the receiver's half is esp32s31-rx-ring's")
)]
mod case_c;
#[cfg(target_arch = "riscv32")]
mod channel;
#[cfg(target_arch = "riscv32")]
mod diagnostic;
#[cfg(target_arch = "riscv32")]
mod image;
// The transmit queues' runs: the radio counts them on the chip; the host
// tests the counts.
#[cfg(any(test, target_arch = "riscv32"))]
mod lanes;
#[cfg(target_arch = "riscv32")]
mod own_run;
#[cfg(target_arch = "riscv32")]
mod pair;
#[cfg(target_arch = "riscv32")]
#[expect(
    dead_code,
    reason = "the two probes share the radio module, each reading its own part: the receive phase is the receive ring's"
)]
mod radio;
#[cfg(target_arch = "riscv32")]
mod restart;
/// The clock of the radio level's timer.
#[cfg(target_arch = "riscv32")]
pub(crate) type LevelClock = oer_portable_time_embassy::EmbassyClock;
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
/// (`radio.rs`): the product's per-rate targets.
pub(crate) fn transmit_targets()
-> oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile {
    oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile::PRODUCTION
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
