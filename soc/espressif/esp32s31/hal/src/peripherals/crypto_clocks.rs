//! The crypto blocks' clocks, as the root gives them (`Hardware`): the devices
//! of the clock keeper's block that this layer's owners take.

pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    AesClock, ClockGate, CryptoClocks, CryptoClocksOn, CryptoSource, CryptoViews, EccClock,
    Reference240, Reset,
};
