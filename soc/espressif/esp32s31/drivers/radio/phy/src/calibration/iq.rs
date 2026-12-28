//! The IQ corrections: what the transmit and the receive calibrations find and what the hardware
//! takes.

/// A correction of the I and Q paths' difference: a gain of -31 to 31 and a phase of -63 to 63,
/// bounded once, where it is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IqCorrection {
    gain: i8,
    phase: i8,
}

impl IqCorrection {
    /// No correction, what stands before a calibration: its word is zero.
    pub const NONE: Self = Self { gain: 0, phase: 0 };

    /// The correction of `gain` and `phase`, each held to its bounds.
    ///
    /// SOURCE(esp32s31): libphy `phy_rfcal_txiq` and `phy_rfcal_rxiq` by `phy_get_data_sat`.
    pub(crate) const fn new(gain: i8, phase: i8) -> Self {
        Self {
            gain: crate::calibration::math::saturate_i8(gain as i32, 31, -31),
            phase: crate::calibration::math::saturate_i8(phase as i32, 63, -63),
        }
    }

    pub(crate) const fn gain(self) -> i8 {
        self.gain
    }

    pub(crate) const fn phase(self) -> i8 {
        self.phase
    }

    /// The word that the gain memory takes: the gain's six bits over the phase's seven, each the
    /// low bits of its signed byte. It is the one packing here. The vendor has the receive
    /// correction in another first, the gain's byte over the phase's, and converts it to this one
    /// at the end of `phy_rxiq_cal_init`.
    ///
    /// SOURCE(esp32s31): libphy `phy_rfcal_txiq`.
    pub const fn word(self) -> u16 {
        ((self.gain.cast_unsigned() as u16 & 0x3f) << 7)
            | (self.phase.cast_unsigned() as u16 & 0x7f)
    }
}

/// What a measurement of the mismatch moves a correction by, before any bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IqStep {
    pub gain: i8,
    pub phase: i8,
}

#[cfg(test)]
mod tests;
