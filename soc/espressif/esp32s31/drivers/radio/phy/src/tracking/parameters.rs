//! The values of a `phy_param_track_tot` pass: its policy, its children's
//! places over the state, and its outcome. Its program is
//! `target_port::pass`.
//!
//! Reference: the pinned esp-phy-lib `libphy.a` of
//! `soc/espressif/esp32s31/vendor/artifacts.toml`. RFPLL precedes Wi-Fi I2C and
//! power, one combined RX/TX calibration child, then the temperature. An
//! incomplete hardware execution ends the pass with its error, and the
//! PHY's core, dropped with it, takes the PHY down.

use crate::calibration::estimator::WholeDb;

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

/// What the calibration's common branch heard and did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CommonProgress {
    #[default]
    NotRun,
    /// It calibrated and committed its reference. The power it heard before, where it was told to listen.
    Committed { heard: Option<WholeDb> },
    /// The channel was busy: the codes and the reference are the last calibration's.
    Kept { heard: WholeDb },
}

/// Committed calibration branches, not merely invocation of their wrapper.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CalibrationProgress {
    pub common: CommonProgress,
    /// The transmit references were committed.
    pub transmit: Commit,
}

/// TX-power tracking branches that changed and republished their gain base.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPowerProgress {
    pub wifi: Updated,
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
