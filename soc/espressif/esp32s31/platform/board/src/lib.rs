#![no_std]
#![forbid(unsafe_code)]

//! Electrical configuration for ESP32-S31-Function-CoreBoard-1.
//!
//! This board profile is shared by every image for this board; it does not
//! describe every ESP32-S31 board.

use oer_protocols_radio_regulatory::{Mbm, MilliBel, PowerLimits};

/// Conducted power limits: the gain of the module's antenna
/// (`[module.antenna]` of its facts, `../../facts/modules/`), chip maximum (the PHY
/// calibration ceiling), and an optional installation cap. The stand cap
/// is an installation setting, not a board fact.
pub const fn wifi_power_limits(chip_maximum: Mbm, owner_cap: Option<Mbm>) -> PowerLimits {
    PowerLimits {
        antenna_gain: MilliBel::new(include!(concat!(env!("OUT_DIR"), "/antenna-gain.rs"))),
        chip_maximum,
        owner_cap,
    }
}
