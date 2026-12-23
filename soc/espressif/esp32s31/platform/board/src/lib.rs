#![no_std]
#![forbid(unsafe_code)]

//! Electrical configuration for ESP32-S31-Function-CoreBoard-1.
//!
//! This board profile is shared by every image for this board; it does not
//! describe every ESP32-S31 board.

/// Antenna gain used by this board profile, in mBm.
///
/// The antenna gain is 2.33 dBi: the gain of the antenna on which the
/// ESP32-S31-WROOM-3U was certified, not a measured gain of this board's PCB
/// antenna.
/// SOURCE: ESP32-S31-WROOM-3 & WROOM-3U datasheet v0.7 (preliminary),
/// section 10.
pub const WIFI_ANTENNA_GAIN_MBM: i32 = 233;

/// Conducted power limits: board antenna gain, chip maximum (the PHY
/// calibration ceiling), and an optional installation cap. The stand cap
/// is an installation setting, not a board fact.
pub const fn wifi_power_limits(
    chip_maximum_mbm: i32,
    owner_cap_mbm: Option<i32>,
) -> oer_protocols_radio_regulatory::PowerLimits {
    oer_protocols_radio_regulatory::PowerLimits {
        antenna_gain_mbm: WIFI_ANTENNA_GAIN_MBM,
        chip_maximum_mbm,
        owner_cap_mbm,
    }
}
