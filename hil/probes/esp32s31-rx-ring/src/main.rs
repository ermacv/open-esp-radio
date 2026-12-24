#![expect(clippy::cast_possible_truncation, reason = "the radio's probes")]
#![cfg_attr(
    target_arch = "riscv32",
    expect(clippy::let_underscore_must_use, reason = "the radio's probes")
)]
#![cfg_attr(target_arch = "riscv32", no_main)]
#![cfg_attr(target_arch = "riscv32", no_std)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]
#![expect(clippy::arithmetic_side_effects, reason = "the radio's probes")]

//! The receive ring's atoms on the stand: over the
//! radio domain the probe holds, case C's frames from the sender served by
//! the product's ring. See the README.

#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/apart.rs"]
mod apart;
// The waits' book: the radio reads it on the chip; the host tests it.
#[cfg(any(test, target_arch = "riscv32"))]
mod book;
#[path = "../../esp32s31-case-c-sender/src/case_c.rs"]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the sender's half is esp32s31-case-c-sender's")
)]
mod case_c;
#[cfg(target_arch = "riscv32")]
mod cells;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/channel.rs"]
mod channel;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/diagnostic.rs"]
mod diagnostic;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/own_run.rs"]
mod own_run;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/pair.rs"]
mod pair;
#[cfg(target_arch = "riscv32")]
mod phy;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/radio.rs"]
#[expect(
    dead_code,
    reason = "the two probes share the radio module, each reading its own part: the sender's stop is not this probe's"
)]
mod radio;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/restart.rs"]
mod restart;
/// The clock of the radio level's timer.
#[cfg(target_arch = "riscv32")]
pub(crate) type LevelClock = oer_portable_time_embassy::EmbassyClock;
#[cfg(target_arch = "riscv32")]
mod receive;
#[cfg(target_arch = "riscv32")]
mod restore;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/seat.rs"]
mod seat;
#[cfg(target_arch = "riscv32")]
mod session;
// The stamps between the handlers and the radio task: likewise.
#[cfg(any(test, target_arch = "riscv32"))]
mod stamp;
#[cfg(target_arch = "riscv32")]
#[path = "../../esp32s31-case-c-sender/src/usb.rs"]
mod usb;
#[cfg(target_arch = "riscv32")]
use image::{ConsoleUsb, InterruptTable, WakeToken};
#[cfg(target_arch = "riscv32")]
/// The targets the receiver transmits at (its acknowledgements), before the
/// regulatory ceiling (`radio.rs`): every target 0, the power code 0 at
/// every rate, as when its state carried the configuration without a target
/// profile.
pub(crate) fn transmit_targets()
-> oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile {
    oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile::PRODUCTION
        .with_maximum_quarter_dbm(0)
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
