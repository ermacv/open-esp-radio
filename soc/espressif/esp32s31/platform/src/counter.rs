//! The system timer's counter as the platform reads it: every clock is read of it.

use oer_ip_espressif_systimer_block as unit;
use oer_portable_machine_mmio::At;
use oer_soc_espressif_esp32s31_pac::instances;

/// Where the system timer lies.
pub type SystimerPlacement = At<instances::Systimer>;

/// The counter's steps in a microsecond: it runs at 16 MHz.
///
/// SOURCE: ESP-IDF 4d80c1b2 `esp_hw_support/port/esp32s31/systimer.c`
/// (`systimer_ticks_to_us`: `ticks / 16`).
pub const STEPS: u64 = 16;

/// The counter latch of unit zero, which every context reads.
pub type SystimerCounter = unit::Counter<SystimerPlacement, STEPS>;
