#![cfg(target_arch = "riscv32")]
#![no_std]
#![cfg_attr(feature = "station", feature(type_alias_impl_trait))]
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

#[cfg(oer_profile)]
pub mod sampler;
#[cfg(feature = "station")]
pub mod station;

/// The alarm of hart 1's executor at rest: what crosses to that hart, whose tasks wait by it.
#[cfg(feature = "second-hart")]
pub type HartAlarm1 = oer_soc_espressif_family_platform_executor::HartAlarm<
    oer_soc_espressif_esp32s31_composition::Esp32s31,
    1,
    Alarm1Token,
>;

/// What hart 0 runs its roots by, over this table.
pub type Runner<'w> = oer_soc_espressif_esp32s31_composition::start::Runner<
    'w,
    InterruptTable,
    AppAlarmToken,
    WakeToken,
>;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_executor: 2; radio: 4; profile: 5; }
    /// Hart 0's executor's wake (thread mode).
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    #[cfg(feature = "console")]
    /// The USB Serial/JTAG console: it tells the console's stream.
    console_usb: ConsoleToken = oer_soc_espressif_esp32s31_composition::console::Part => oer_soc_espressif_esp32s31_composition::console::interrupt, line 41, context app, hart 0, Hardware;
    /// Hart 0's executor's alarm (system timer comparator 1).
    alarm: AppAlarmToken = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    #[cfg(feature = "station")]
    /// The curve's engine: it tells its owner of an end.
    ecc: EccToken = station::EccPart => oer_soc_espressif_esp32s31_composition::crypto::ecc_interrupt, line 43, context app, hart 0, Hardware;
    #[cfg(feature = "station")]
    /// The radio's level: its one task.
    radio: RadioTask = oer_soc_espressif_family_interrupt_table::TaskPart => station::RadioLevel, line 17, context radio_executor, hart 0, Task;
    #[cfg(feature = "station")]
    /// The timer of that task.
    radio_alarm: RadioAlarmToken = station::RadioAlarmPart => station::radio_alarm, with here, line 18, context radio, hart 0, Hardware;
    #[cfg(feature = "station")]
    /// The MAC: its handler latches and pends the radio's task.
    wifi: WifiToken = station::WifiPart => station::wifi_interrupt, with here, line 19, context radio, hart 0, Hardware, words 4;
    #[cfg(oer_profile)]
    /// The sampler of the program counter (TIMG1 T0).
    sample: SampleToken = sampler::SamplePart => sampler::SamplePart::enter, line 44, context profile, hart 0, Hardware;
    #[cfg(feature = "second-hart")]
    /// Hart 1's own line.
    wake1: Wake1Token = secondary::Wake1 => secondary::Wake1::enter, line 40, context app, hart 1, Rest;
    #[cfg(feature = "second-hart")]
    /// Hart 1's executor's alarm (system timer comparator 0).
    alarm1: Alarm1Token = secondary::Alarm1<oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0> => secondary::Alarm1::enter, line 42, context app, hart 1, Hardware;
}
