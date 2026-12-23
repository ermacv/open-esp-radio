//! The Wi-Fi PHY-I2C temperature tracking for ESP32-S31.
//!
//! The complete pinned `phy_tx_i2c_track` body partitions the signed current
//! temperature into four ranges. A range change performs two low-nibble
//! masked writes and only then writes the retained range. The linked vendor
//! body is 330 bytes at `0x1000_0140`; no vendor table or ABI image is needed
//! by this source-owned replacement.

use crate::analog::i2c::{FieldValue, analog_i2c};

const FIRST: crate::analog::i2c::Field =
    analog_i2c::txrf::wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0;
const SECOND: crate::analog::i2c::Field =
    analog_i2c::txrf::wifi_tx_temperature_tracking_1::WIFI_TX_TEMPERATURE_TRACKING_1;

/// Semantic replacement for the vendor range byte at `phy_param + 0x4d`.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyWifiI2cTrackingBand {
    Nominal,
    Cold,
    Elevated,
    Hot,
}

impl PhyWifiI2cTrackingBand {
    /// Exact signed-temperature partition recovered from the complete body.
    pub const fn for_temperature(temperature: i16) -> Self {
        if temperature < -19 {
            Self::Cold
        } else if temperature <= 54 {
            Self::Nominal
        } else if temperature <= 94 {
            Self::Elevated
        } else {
            Self::Hot
        }
    }

    /// The band's two writes, each a const item.
    const fn writes(self) -> [FieldValue; 2] {
        match self {
            Self::Nominal => [routed!(FIRST, 10), routed!(SECOND, 13)],
            Self::Cold => [routed!(FIRST, 10), routed!(SECOND, 15)],
            Self::Elevated => [routed!(FIRST, 8), routed!(SECOND, 15)],
            Self::Hot => [routed!(FIRST, 6), routed!(SECOND, 15)],
        }
    }
}

/// The longest the band waits: its two field writes, four observation
/// settles each.
#[cfg(test)]
pub(crate) const WIFI_I2C_BAND_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        2 * crate::analog::i2c::FIELD_WRITE_WAITS * crate::wait::poll::OBSERVATION_MICROS,
    );

/// `phy_tx_i2c_track` as one plain function: the band of the state's
/// temperature; on a change, the band's two fields written, then the band
/// written in the state. Whether the band changed.
///
/// No level is set up and no wait leaves through the timer: each field
/// write is one transaction of the bus, its waits its settles.
///
/// # Errors
///
/// The bus's fault on a write that ran out, its site in the record; the
/// band in the state stays the one before, as the vendor's, which writes
/// its range byte after both writes.
pub fn track<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    state: &mut crate::state::PhyState,
) -> Result<bool, crate::fault::PhyFault> {
    let band = PhyWifiI2cTrackingBand::for_temperature(state.temperature());
    if band == state.wifi_i2c_band() {
        return Ok(false);
    }
    for value in band.writes() {
        crate::analog::i2c::write_field(
            counter,
            registers,
            value,
            state.record_mut(),
            crate::record::WaitSite::TrackingField,
        )?;
    }
    state.set_wifi_i2c_band(band);
    Ok(true)
}

#[cfg(test)]
mod tests;
