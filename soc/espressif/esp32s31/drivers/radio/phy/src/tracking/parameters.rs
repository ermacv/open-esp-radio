//! The values of a `phy_param_track_tot` pass: its policy, its children's
//! places over the state, and its outcome. Its program is
//! `target_port::pass`.
//!
//! Reference: the pinned esp-phy-lib `libphy.a` of
//! `soc/espressif/esp32s31/vendor/artifacts.toml`. RFPLL precedes Wi-Fi I2C and
//! power, one combined RX/TX calibration child, then the temperature. An
//! incomplete hardware execution ends the pass with its error, and the
//! PHY's core, dropped with it, takes the PHY down.

/// Non-I/O arithmetic of `phy_temp_to_power_new` in the current PHY archive.
///
/// The function first truncates the temperature subtraction to a signed 16-bit
/// delta. Wi-Fi's positive deltas use divisor eight, its zero and negative
/// deltas divisor three. The quotient becomes the gain-base byte and is
/// finally truncated and sign-extended from eight bits.
pub const fn temperature_to_tracking_power(
    current_temperature: i16,
    reference_temperature: i16,
) -> i8 {
    let delta = current_temperature.wrapping_sub(reference_temperature);
    let power = if delta > 0 { delta / 8 } else { delta / 3 };
    crate::calibration::math::low_i8(power as i32)
}

/// Whether a calibration branch ran and committed its references.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Commit {
    Committed,
    #[default]
    NotRun,
}

/// Whether a step of a pass changed what it owns and published it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Updated {
    Updated,
    Unchanged,
}

/// Committed calibration branches, not merely invocation of their wrapper.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CalibrationProgress {
    pub common: Commit,
    /// The transmit references were committed.
    pub transmit: Commit,
}

/// TX-power tracking branches that changed and republished their gain base.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxPowerProgress {
    pub wifi: bool,
}

/// Observable outer-wrapper result. Child hardware postconditions are not
/// implied by this value; each action must be backed by its own transition.
/// Like the vendor progress word `phy_param_track_tot` returns, it reports
/// which children committed an update.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyParamTrackingOutcome {
    /// The RFPLL capacitance correction ran and committed its reference.
    pub rfpll_corrected: Updated,
    /// The Wi-Fi PHY-I2C temperature band changed and was rewritten.
    pub wifi_i2c_changed: Updated,
    pub tx_power: TxPowerProgress,
    pub calibration: CalibrationProgress,
}

#[cfg(test)]
mod tests;
