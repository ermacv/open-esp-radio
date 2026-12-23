#![no_std]
#![forbid(unsafe_code)]

//! Electrical configuration for ESP32-S31-Function-CoreBoard-1.
//!
//! This board profile is shared by every image for this board; it does not
//! describe every ESP32-S31 board.

/// Conducted power limits: the gain of the module's antenna
/// (`[module.antenna]` of its facts, `../../facts/modules/`), chip maximum (the PHY
/// calibration ceiling), and an optional installation cap. The stand cap
/// is an installation setting, not a board fact.
pub const fn wifi_power_limits(
    chip_maximum_mbm: i32,
    owner_cap_mbm: Option<i32>,
) -> oer_protocols_radio_regulatory::PowerLimits {
    oer_protocols_radio_regulatory::PowerLimits {
        antenna_gain_mbm: include!(concat!(env!("OUT_DIR"), "/antenna-gain.rs")),
        chip_maximum_mbm,
        owner_cap_mbm,
    }
}
