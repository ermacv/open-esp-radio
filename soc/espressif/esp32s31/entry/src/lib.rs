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

use oer_soc_espressif_esp32s31_composition::{Esp32s31, start::Hart0Tasks};
use oer_soc_espressif_esp32s31_hal::peripherals::{
    software_interrupt::FromCpu0Irq, system_timer::SystimerAlarm1,
};

#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "network")]
mod cycles;
#[cfg(feature = "second-hart")]
pub mod second_hart;
#[cfg(feature = "network")]
pub use cycles::Cycles;

include!(concat!(env!("OUT_DIR"), "/interrupt_table.rs"));
