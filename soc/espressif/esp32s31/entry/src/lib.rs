#![cfg(target_arch = "riscv32")]
#![no_std]
#![forbid(unsafe_code)]
//! The ESP32-S31's one interrupt table for the images on `oer`, and what stands on
//! its rows: the console's opening ([`console`]) and the clock of the hart's cycles
//! ([`Cycles`]).
//!
//! The rows, fixed for every image, come from `[interrupt-layout]` in the chip facts:
//! each entry's line, its context's level and its hart. A table's symbols have fixed
//! names, so an image has one: this lies apart from the composition, which every
//! probe links beside a table of its own. An entry nobody binds has a closed line.

#[cfg(feature = "second-hart")]
use oer_soc_espressif_esp32s31_composition::secondary;
use oer_soc_espressif_esp32s31_composition::start::{Alarm0, Wake0};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm1;

#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "network")]
mod cycles;
#[cfg(feature = "network")]
pub use cycles::Cycles;

/// The alarm of hart 1's executor at rest: what crosses to that hart, whose tasks wait by it.
#[cfg(feature = "second-hart")]
pub type HartAlarm1 = oer_soc_espressif_family_platform_executor::HartAlarm<
    oer_soc_espressif_esp32s31_composition::Esp32s31,
    1,
    Alarm1Token,
>;

include!(concat!(env!("OUT_DIR"), "/interrupt_table.rs"));
