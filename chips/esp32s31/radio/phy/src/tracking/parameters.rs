//! The values of a `phy_param_track_tot` pass: its policy, its children's
//! places over the state, and its outcome. Its program is
//! `target_port::pass`.
//!
//! Reference: the pinned esp-phy-lib `libphy.a` of
//! `chips/esp32s31/vendor/artifacts.toml`. RFPLL precedes Wi-Fi I2C and
//! power, one combined RX/TX calibration child, then the temperature. An
//! incomplete hardware execution ends the pass with its error, and the
//! PHY's core, dropped with it, takes the PHY down.

use core::fmt;

/// Driver-owned projections consumed by the outer tracking function.
///
/// `tracking_inhibited` is the OR of the two vendor guard bytes. Collapsing
/// them is exact because the body never distinguishes which guard stopped the
/// operation. Production code can obtain this policy only from a registered
/// PHY epoch; the type is crate-private so integration cannot manufacture a
/// second parameter-image model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PhyParamTrackingPolicy {
    pub(crate) tracking_inhibited: bool,
    pub(crate) rfpll_cap_tracking_enabled: bool,
    pub(crate) rfpll_cap_tracking_threshold: Option<u8>,
    pub(crate) calibration_tracking_threshold: Option<u8>,
    pub(crate) calibration_tracking_enabled: bool,
}

impl PhyParamTrackingPolicy {
    /// Project the pinned ESP32-S31 policy for one active registered epoch.
    ///
    /// Both lifecycle guards are clear, and calibration and RFPLL-cap
    /// tracking are enabled. The vendor's diagnostic printing has no
    /// counterpart: it changes no hardware work. Compiled comparisons
    /// cover current child effects and the RFPLL-enabled parent. The selected
    /// RFPLL action already uses `tracking::rfpll::thermal`, including the
    /// current measured search and frequency-control envelope. Runtime service
    /// selection separately requires a fresh dated temperature observation.
    /// Runtime setters publish the remaining choices into `PhyState`.
    pub(crate) const fn for_registered_state(state: &crate::state::PhyState) -> Self {
        let debug = state.temperature_tracking_debug();
        Self {
            tracking_inhibited: false,
            rfpll_cap_tracking_enabled: true,
            rfpll_cap_tracking_threshold: debug.rfpll_threshold_override(),
            calibration_tracking_threshold: debug.calibration_threshold_override(),
            calibration_tracking_enabled: true,
        }
    }
}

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
    power as i8
}

/// Committed calibration branches, not merely invocation of their wrapper.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CalibrationProgress {
    pub common: bool,
    /// The transmit references were committed.
    pub transmit: bool,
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
    pub tracking_inhibited: bool,
    /// The RFPLL capacitance correction ran and committed its reference.
    pub rfpll_corrected: bool,
    /// The Wi-Fi PHY-I2C temperature band changed and was rewritten.
    pub wifi_i2c_changed: bool,
    pub tx_power: TxPowerProgress,
    pub calibration: CalibrationProgress,
}

/// The pass's RFPLL-cap child over the live state: [`Self::commit`] writes
/// its terminal outcome into the state once it has restored hardware
/// frequency control.
pub struct PhyParamTrackingRfpllTransition<'state> {
    child: super::rfpll::thermal::Transition,
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingRfpllTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingRfpllTransition")
            .field("action", &self.child.action())
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingRfpllTransition<'state> {
    pub(crate) fn new(
        policy: PhyParamTrackingPolicy,
        state: &'state mut crate::state::PhyState,
    ) -> Self {
        Self {
            child: super::rfpll::thermal::Transition::new(
                state.rfpll_tracking_request(policy.rfpll_cap_tracking_threshold),
            ),
            state,
        }
    }

    #[inline(always)]
    pub const fn action(&self) -> super::rfpll::thermal::Action {
        self.child.action()
    }

    pub(crate) fn transition_mut(&mut self) -> &mut super::rfpll::thermal::Transition {
        &mut self.child
    }

    /// Write the terminal outcome into the state: whether a capacitance
    /// correction ran and wrote a new reference temperature. An incomplete
    /// child is returned unchanged.
    pub fn commit(self) -> Result<bool, Self> {
        let super::rfpll::thermal::Action::Complete(outcome) = self.child.action() else {
            return Err(self);
        };
        self.state.commit_rfpll_tracking(outcome);
        Ok(outcome.correction.is_some())
    }
}

#[cfg(test)]
mod tests;
