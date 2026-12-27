#![cfg(target_arch = "riscv32")]
#![no_std]
#![forbid(unsafe_code)]
//! The ESP32-S31's one interrupt table for the images on `oer`, and what stands on
//! its rows: the console's opening ([`console`]) and the clock of the hart's cycles
//! ([`Cycles`]).
//!
//! The rows are fixed for every image: each entry's line, its context's level and its hart
//! are this table's choice, which the build compares with the chip's facts. A table's symbols have fixed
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

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    /// Hart 0's executor's wake (thread mode).
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    #[cfg(feature = "console")]
    /// The USB Serial/JTAG console: it raises the console endpoint's signal.
    console_usb: ConsoleToken = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt => console::on_usb, line 41, context app, hart 0, Hardware;
    /// Hart 0's executor's alarm (system timer comparator 1).
    alarm: AppAlarmToken = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    #[cfg(feature = "second-hart")]
    /// Hart 1's own line.
    wake1: Wake1Token = secondary::Wake1 => secondary::Wake1::enter, line 40, context app, hart 1, Rest;
    #[cfg(feature = "second-hart")]
    /// Hart 1's executor's alarm (system timer comparator 0).
    alarm1: Alarm1Token = secondary::Alarm1<oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0> => secondary::Alarm1::enter, line 42, context app, hart 1, Hardware;
}
