//! The crypto blocks' clocks, as the root gives them (`Hardware`): the devices
//! of the clock keeper's block that this layer's owners take.

use oer_portable_machine_mmio::At;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    AesClock, ClockGate, CryptoClockWords, CryptoClocks, CryptoClocksOn, CryptoSource, CryptoViews,
    EccClock, EccLine, Reference240, Reset, ShaClock,
};
use oer_soc_espressif_esp32s31_pac::instances;

/// Where their word lies.
pub type CryptoClocksPlacement = At<instances::HpSysClkrst>;
