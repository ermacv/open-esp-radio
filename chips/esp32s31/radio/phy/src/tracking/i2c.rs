//! Transactional Wi-Fi PHY-I2C temperature tracking for ESP32-S31.
//!
//! The complete pinned `phy_tx_i2c_track` body partitions the signed current
//! temperature into four ranges. A range change performs two low-nibble
//! masked writes and only then commits the retained range. The linked vendor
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyWifiI2cTrackingParameters {
    pub current_temperature: i16,
    pub previous_band: PhyWifiI2cTrackingBand,
}

impl PhyWifiI2cTrackingParameters {
    pub const fn target_band(self) -> PhyWifiI2cTrackingBand {
        PhyWifiI2cTrackingBand::for_temperature(self.current_temperature)
    }

    /// A changed band requires both writes before committing the new band.
    pub fn update_required(self) -> bool {
        self.previous_band != self.target_band()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyWifiI2cTrackingOutcome {
    pub band: PhyWifiI2cTrackingBand,
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyWifiI2cTrackingAction {
    /// One field write, whole.
    WriteField(FieldValue),
    Complete(PhyWifiI2cTrackingOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyWifiI2cTrackingCompletion {
    FieldWritten,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyWifiI2cTrackingTransitionError {
    AlreadyComplete,
}

/// Unique finite owner of both field writes for one selected range: the
/// writes done so far, the next the action.
#[must_use = "the Wi-Fi tracking transition owns an in-flight PHY-I2C update"]
#[derive(Debug, Eq, PartialEq)]
pub struct PhyWifiI2cTrackingTransition {
    target_band: PhyWifiI2cTrackingBand,
    changed: bool,
    written: u8,
}

impl PhyWifiI2cTrackingTransition {
    pub fn new(parameters: PhyWifiI2cTrackingParameters) -> Self {
        Self {
            target_band: parameters.target_band(),
            changed: parameters.update_required(),
            written: 0,
        }
    }

    pub const fn action(&self) -> PhyWifiI2cTrackingAction {
        let [first, second] = self.target_band.writes();
        match (self.changed, self.written) {
            (true, 0) => PhyWifiI2cTrackingAction::WriteField(first),
            (true, 1) => PhyWifiI2cTrackingAction::WriteField(second),
            _ => PhyWifiI2cTrackingAction::Complete(PhyWifiI2cTrackingOutcome {
                band: self.target_band,
                changed: self.changed,
            }),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyWifiI2cTrackingCompletion,
    ) -> Result<(), PhyWifiI2cTrackingTransitionError> {
        let PhyWifiI2cTrackingCompletion::FieldWritten = completion;
        match self.action() {
            PhyWifiI2cTrackingAction::WriteField(_) => {
                self.written = self.written.saturating_add(1);
                Ok(())
            }
            PhyWifiI2cTrackingAction::Complete(_) => {
                Err(PhyWifiI2cTrackingTransitionError::AlreadyComplete)
            }
        }
    }
}

#[cfg(test)]
mod tests;
