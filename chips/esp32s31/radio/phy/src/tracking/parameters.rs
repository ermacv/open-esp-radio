//! Owned outer transition for the current S31 `phy_param_track_tot` order.
//!
//! Reference: the pinned esp-phy-lib `libphy.a` of
//! `chips/esp32s31/vendor/artifacts.toml`.
//! RFPLL precedes Wi-Fi I2C/power, one combined RX/TX
//! calibration child, then temperature acquisition. The finite graph is
//! separate from physical admission and child hardware equivalence. The
//! registered owner is retained across every child; an incomplete hardware
//! execution ends the pass with its error, and the PHY's core, dropped with
//! it, takes the PHY down. Vendor grant hooks protect individual RFPLL, RX and TX
//! regions, and the RFPLL and calibration children emit them at the same
//! positions; OER also retains its wider exclusive maintenance boundary.

use core::fmt;

/// Diagnostic-print policy forwarded to the recovered vendor children.
///
/// Diagnostics do not identify or acknowledge hardware work. They remain on
/// the action so a target observer can reproduce the source-visible policy,
/// but are deliberately absent from completion identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTrackingDiagnostics {
    Disabled,
    /// The vendor's diagnostic printing. The pinned ESP32-S31 policy
    /// ([`PhyParamTrackingPolicy::for_registered_state`]) never selects it;
    /// host tests drive the children with it to show it changes no hardware
    /// work.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the pinned ESP32-S31 policy disables diagnostic printing"
        )
    )]
    Enabled,
}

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
    pub(crate) diagnostics: PhyTrackingDiagnostics,
    pub(crate) calibration_tracking_enabled: bool,
}

impl PhyParamTrackingPolicy {
    /// Project the pinned ESP32-S31 policy for one active registered epoch.
    ///
    /// Both lifecycle guards are clear, diagnostic printing is disabled, and
    /// calibration and RFPLL-cap tracking are enabled. Compiled comparisons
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
            diagnostics: PhyTrackingDiagnostics::Disabled,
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
    let divisor = if delta > 0 { 8 } else { 3 };
    (delta / divisor) as i8
}

/// One externally executed child of `phy_param_track_tot`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingAction {
    EnterCritical,
    RfpllCapTrack {
        diagnostics: PhyTrackingDiagnostics,
    },
    CalibrationTrack {
        diagnostics: PhyTrackingDiagnostics,
    },
    WifiI2cTrack,
    WifiTxPowerTrack {
        enabled: bool,
        diagnostics: PhyTrackingDiagnostics,
    },
    TemperatureRead,
    ExitCritical,
    Complete(PhyParamTrackingOutcome),
}

/// Identity-bound acknowledgement of one tracking action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingCompletion {
    EnteredCritical,
    RfpllCapTracked(PhyParamTrackingRfpllCompletion),
    CalibrationTracked(PhyParamTrackingCalibrationCompletion),
    /// `band_changed`: the Wi-Fi PHY-I2C temperature band changed and both
    /// masked writes completed.
    WifiI2cTracked {
        band_changed: bool,
    },
    WifiTxPowerTracked {
        enabled: bool,
        gain_updated: bool,
    },
    TemperatureRead,
    ExitedCritical,
}

/// Opaque proof that the complete RFPLL-cap child reached its terminal action
/// and committed its semantic reference-temperature outcome.
///
/// ```compile_fail
/// use oer_chips_esp32s31_radio_phy::tracking::parameters::{
///     PhyParamTrackingCompletion, PhyParamTrackingRfpllCompletion,
/// };
///
/// let forged = PhyParamTrackingCompletion::RfpllCapTracked(
///     PhyParamTrackingRfpllCompletion {
///         committed: (),
///     },
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyParamTrackingRfpllCompletion {
    committed: (),
    /// A capacitance correction ran and committed a new reference temperature.
    corrected: bool,
}

/// Opaque proof that the selected calibration-tracking child reached its
/// unconditional TX-gain-compensation restore and committed its references.
///
/// ```compile_fail
/// use oer_chips_esp32s31_radio_phy::tracking::parameters::{
///     PhyParamTrackingCalibrationCompletion, PhyParamTrackingCompletion,
/// };
///
/// let forged = PhyParamTrackingCompletion::CalibrationTracked(
///     PhyParamTrackingCalibrationCompletion {
///         common_updated: true,
///         transmit_updated: true,
///     },
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyParamTrackingCalibrationCompletion {
    common_updated: bool,
    transmit_updated: bool,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyParamTrackingStep {
    EnterCritical,
    RfpllCapTrack,
    WifiI2cTrack,
    WifiTxPowerTrack,
    CalibrationTrack,
    TemperatureRead,
    ExitCritical,
    Complete,
}

/// Finite exact-order outer transition for one scheduler request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyParamTrackingTransition {
    policy: PhyParamTrackingPolicy,
    step: PhyParamTrackingStep,
    rfpll_corrected: bool,
    wifi_i2c_changed: bool,
    tx_power: TxPowerProgress,
    calibration: CalibrationProgress,
}

impl PhyParamTrackingTransition {
    pub(crate) const fn new(policy: PhyParamTrackingPolicy) -> Self {
        Self {
            policy,
            step: PhyParamTrackingStep::EnterCritical,
            rfpll_corrected: false,
            wifi_i2c_changed: false,
            tx_power: TxPowerProgress { wifi: false },
            calibration: CalibrationProgress {
                common: false,
                transmit: false,
            },
        }
    }

    pub const fn action(self) -> PhyParamTrackingAction {
        match self.step {
            PhyParamTrackingStep::EnterCritical => PhyParamTrackingAction::EnterCritical,
            PhyParamTrackingStep::RfpllCapTrack => PhyParamTrackingAction::RfpllCapTrack {
                diagnostics: self.policy.diagnostics,
            },
            PhyParamTrackingStep::WifiI2cTrack => PhyParamTrackingAction::WifiI2cTrack,
            PhyParamTrackingStep::WifiTxPowerTrack => PhyParamTrackingAction::WifiTxPowerTrack {
                enabled: true,
                diagnostics: self.policy.diagnostics,
            },
            PhyParamTrackingStep::CalibrationTrack => PhyParamTrackingAction::CalibrationTrack {
                diagnostics: self.policy.diagnostics,
            },
            PhyParamTrackingStep::TemperatureRead => PhyParamTrackingAction::TemperatureRead,
            PhyParamTrackingStep::ExitCritical => PhyParamTrackingAction::ExitCritical,
            PhyParamTrackingStep::Complete => {
                PhyParamTrackingAction::Complete(PhyParamTrackingOutcome {
                    tracking_inhibited: self.policy.tracking_inhibited,
                    rfpll_corrected: self.rfpll_corrected,
                    wifi_i2c_changed: self.wifi_i2c_changed,
                    tx_power: self.tx_power,
                    calibration: self.calibration,
                })
            }
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyParamTrackingCompletion,
    ) -> Result<(), PhyParamTrackingTransitionError> {
        let next = match (self.step, completion) {
            (PhyParamTrackingStep::EnterCritical, PhyParamTrackingCompletion::EnteredCritical) => {
                if self.policy.tracking_inhibited {
                    PhyParamTrackingStep::ExitCritical
                } else if self.policy.rfpll_cap_tracking_enabled {
                    PhyParamTrackingStep::RfpllCapTrack
                } else {
                    PhyParamTrackingStep::WifiI2cTrack
                }
            }
            (
                PhyParamTrackingStep::RfpllCapTrack,
                PhyParamTrackingCompletion::RfpllCapTracked(completion),
            ) => {
                self.rfpll_corrected = completion.corrected;
                PhyParamTrackingStep::WifiI2cTrack
            }
            (
                PhyParamTrackingStep::WifiI2cTrack,
                PhyParamTrackingCompletion::WifiI2cTracked { band_changed },
            ) => {
                self.wifi_i2c_changed = band_changed;
                PhyParamTrackingStep::WifiTxPowerTrack
            }
            (
                PhyParamTrackingStep::WifiTxPowerTrack,
                PhyParamTrackingCompletion::WifiTxPowerTracked {
                    enabled: true,
                    gain_updated,
                },
            ) => {
                self.tx_power.wifi = gain_updated;
                self.first_calibration_step()
            }
            (
                PhyParamTrackingStep::CalibrationTrack,
                PhyParamTrackingCompletion::CalibrationTracked(completion),
            ) => {
                self.calibration.common = completion.common_updated;
                self.calibration.transmit = completion.transmit_updated;
                PhyParamTrackingStep::TemperatureRead
            }
            (
                PhyParamTrackingStep::TemperatureRead,
                PhyParamTrackingCompletion::TemperatureRead,
            ) => PhyParamTrackingStep::ExitCritical,
            (PhyParamTrackingStep::ExitCritical, PhyParamTrackingCompletion::ExitedCritical) => {
                PhyParamTrackingStep::Complete
            }
            (PhyParamTrackingStep::Complete, _) => {
                return Err(PhyParamTrackingTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyParamTrackingTransitionError::WrongCompletion),
        };
        self.step = next;
        Ok(())
    }

    /// Lower only the RFPLL-cap action and retain exclusive access to the live
    /// reference temperature until the complete child is committed.
    pub fn begin_rfpll_cap_tracking<'state>(
        &self,
        state: &'state mut crate::state::PhyState,
    ) -> Result<PhyParamTrackingRfpllTransition<'state>, PhyParamTrackingChildError> {
        PhyParamTrackingRfpllTransition::lower(self.action(), self.policy, state)
    }

    /// Lower only the selected calibration action and retain its two live
    /// semantic temperature references until terminal commit.
    pub fn begin_calibration_tracking<'state>(
        &self,
        state: &'state mut crate::state::PhyState,
    ) -> Result<PhyParamTrackingCalibrationTransition<'state>, PhyParamTrackingChildError> {
        PhyParamTrackingCalibrationTransition::lower(self.action(), self.policy, state)
    }

    /// Lower only the currently selected TX-power child, using the immutable
    /// parameter snapshot captured with this outer transition.
    pub fn begin_tx_power_tracking<'state>(
        &self,
        state: &'state mut crate::state::PhyState,
    ) -> Result<PhyParamTrackingTxPowerTransition<'state>, PhyParamTrackingChildError> {
        PhyParamTrackingTxPowerTransition::lower(self.action(), state)
    }

    /// Lower only the Wi-Fi PHY-I2C child while retaining exclusive access to
    /// the live range state committed after both masked writes complete.
    pub fn begin_wifi_i2c_tracking<'state>(
        &self,
        state: &'state mut crate::state::PhyState,
    ) -> Result<PhyParamTrackingWifiI2cTransition<'state>, PhyParamTrackingChildError> {
        PhyParamTrackingWifiI2cTransition::lower(self.action(), state)
    }

    /// Lower only the final temperature child while retaining exclusive access
    /// to the live state that will receive its terminal outcome.
    pub fn begin_temperature_read<'state>(
        &self,
        state: &'state mut crate::state::PhyState,
    ) -> Result<PhyParamTrackingTemperatureTransition<'state>, PhyParamTrackingChildError> {
        PhyParamTrackingTemperatureTransition::lower(self.action(), state)
    }

    const fn first_calibration_step(self) -> PhyParamTrackingStep {
        if self.policy.calibration_tracking_enabled {
            PhyParamTrackingStep::CalibrationTrack
        } else {
            PhyParamTrackingStep::TemperatureRead
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingChildError {
    UnsupportedAction,
}

/// Complete RFPLL-cap child selected by the outer periodic transition.
///
/// The corresponding outer completion contains an opaque token. It can only
/// be minted by [`Self::commit`] after the child has restored hardware
/// frequency control and published its terminal outcome.
pub struct PhyParamTrackingRfpllTransition<'state> {
    parent_action: PhyParamTrackingAction,
    child: super::rfpll::thermal::Transition,
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingRfpllTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingRfpllTransition")
            .field("parent_action", &self.parent_action)
            .field("action", &self.child.action())
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingRfpllTransition<'state> {
    fn lower(
        parent_action: PhyParamTrackingAction,
        policy: PhyParamTrackingPolicy,
        state: &'state mut crate::state::PhyState,
    ) -> Result<Self, PhyParamTrackingChildError> {
        if !matches!(parent_action, PhyParamTrackingAction::RfpllCapTrack { .. }) {
            return Err(PhyParamTrackingChildError::UnsupportedAction);
        }
        Ok(Self {
            parent_action,
            child: super::rfpll::thermal::Transition::new(
                state.rfpll_tracking_request(policy.rfpll_cap_tracking_threshold),
            ),
            state,
        })
    }

    pub const fn request(&self) -> super::rfpll::thermal::Request {
        self.child.request()
    }

    #[inline(always)]
    pub const fn action(&self) -> super::rfpll::thermal::Action {
        self.child.action()
    }

    pub(crate) fn transition_mut(&mut self) -> &mut super::rfpll::thermal::Transition {
        &mut self.child
    }

    pub const fn state(&self) -> &crate::state::PhyState {
        self.state
    }

    pub fn commit(self) -> Result<PhyParamTrackingCompletion, Self> {
        let super::rfpll::thermal::Action::Complete(outcome) = self.child.action() else {
            return Err(self);
        };
        self.state.commit_rfpll_tracking(outcome);
        Ok(PhyParamTrackingCompletion::RfpllCapTracked(
            PhyParamTrackingRfpllCompletion {
                committed: (),
                corrected: outcome.correction.is_some(),
            },
        ))
    }
}

/// Complete calibration child selected by the outer periodic transition.
///
/// The owner holds exclusive access to both semantic calibration
/// references. It can mint the corresponding outer completion only after the
/// child reaches its terminal action and commits its outcome.
pub struct PhyParamTrackingCalibrationTransition<'state> {
    parent_action: PhyParamTrackingAction,
    child: crate::tracking::calibration::PhyCalibrationTrackingTransition,
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingCalibrationTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingCalibrationTransition")
            .field("parent_action", &self.parent_action)
            .field("action", &self.child.action())
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingCalibrationTransition<'state> {
    pub(crate) fn lower(
        parent_action: PhyParamTrackingAction,
        policy: PhyParamTrackingPolicy,
        state: &'state mut crate::state::PhyState,
    ) -> Result<Self, PhyParamTrackingChildError> {
        let PhyParamTrackingAction::CalibrationTrack { .. } = parent_action else {
            return Err(PhyParamTrackingChildError::UnsupportedAction);
        };
        Ok(Self {
            parent_action,
            child: crate::tracking::calibration::PhyCalibrationTrackingTransition::start(
                state.calibration_tracking_parameters(policy.calibration_tracking_threshold),
            ),
            state,
        })
    }

    pub const fn action(&self) -> crate::tracking::calibration::PhyCalibrationTrackingAction {
        self.child.action()
    }

    /// The calibration branch of the current action.
    pub const fn branch(
        &self,
    ) -> Option<crate::tracking::calibration::PhyCalibrationTrackingBranch> {
        self.child.branch()
    }

    pub fn advance(
        &mut self,
        completion: crate::tracking::calibration::PhyCalibrationTrackingCompletion,
    ) -> Result<(), crate::tracking::calibration::PhyCalibrationTrackingTransitionError> {
        self.child.advance(completion)
    }

    /// The PHY's record, lent to a child's procedure beside the registers.
    pub(crate) const fn record_mut(&mut self) -> &mut crate::record::PhyRecord {
        self.state.record_mut()
    }

    /// The RX gain's recalibration, whole, over the state it publishes its
    /// tables into.
    pub(crate) fn run_rx_gain<
        D: crate::executor::wait::PhyShortDelay,
        K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
        R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        O: FnMut(crate::tracking::observation::Operation, crate::tracking::observation::Event),
    >(
        &mut self,
        child: crate::tracking::calibration::PhyCalibrationRxGainTransition,
        counter: &K,
        registers: &mut R,
        observe: O,
    ) -> crate::tracking::calibration::PhyCalibrationTrackingCompletion {
        child.run::<D, K, R, O>(counter, registers, self.state, observe)
    }

    #[inline(always)]
    pub fn begin_force_txrx(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationForceTxRxTransition,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child.begin_force_txrx()
    }

    #[inline(always)]
    pub fn begin_pbus_clear(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationPbusClearTransition,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child.begin_pbus_clear()
    }

    #[inline(always)]
    pub fn begin_dcode(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationDcodeTransition,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child.begin_dcode()
    }

    #[inline(always)]
    pub fn begin_rx_gain_recalibration(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationRxGainTransition,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child
            .begin_rx_gain_recalibration(self.state.rx_gain_init_parameters())
    }

    /// The channel restore's request, the depth of forced TX/RX it runs
    /// inside, and the state the channel's program tunes over.
    pub(crate) fn channel_restore(
        &mut self,
    ) -> Result<
        (
            crate::channel::ChannelRequest,
            crate::analog::pbus::PhyForceTxRxDepth,
            &mut crate::state::PhyState,
        ),
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        let (request, depth) = self.child.channel_restore_request()?;
        Ok((request, depth, &mut *self.state))
    }

    #[inline(always)]
    pub fn begin_tx_dc_pwdet(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationTxDcPwdetTransition,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child
            .begin_tx_dc_pwdet(self.state.tx_dc_pwdet_parameters())
    }

    pub fn begin_tx_gain_publication(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationTxGainBinding,
        crate::tracking::calibration::PhyCalibrationTrackingChildError,
    > {
        self.child.begin_tx_gain_publication(self.state)
    }

    pub fn lower_external(
        &self,
    ) -> Result<
        crate::tracking::calibration::PhyCalibrationTrackingExternalBinding,
        crate::tracking::calibration::PhyCalibrationTrackingBindingError,
    > {
        crate::tracking::calibration::PhyCalibrationTrackingExternalBinding::lower(self.action())
    }

    pub fn commit(self) -> Result<PhyParamTrackingCompletion, Self> {
        let crate::tracking::calibration::PhyCalibrationTrackingAction::Complete(outcome) =
            self.child.action()
        else {
            return Err(self);
        };
        self.state.apply_calibration_tracking_outcome(outcome);
        Ok(PhyParamTrackingCompletion::CalibrationTracked(
            PhyParamTrackingCalibrationCompletion {
                common_updated: outcome.common_updated,
                transmit_updated: outcome.transmit_updated,
            },
        ))
    }
}

/// One exact TX-power child selected by the outer tracking transition.
///
/// This owner deliberately exposes no way to manufacture the corresponding
/// outer completion. The child must first reach its terminal action and commit
/// that outcome into the same live [`crate::state::PhyState`].
pub struct PhyParamTrackingTxPowerTransition<'state> {
    diagnostics: PhyTrackingDiagnostics,
    child: crate::tracking::power::PhyTxPowerTrackingTransition,
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingTxPowerTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingTxPowerTransition")
            .field("diagnostics", &self.diagnostics)
            .field("action", &self.child.action())
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingTxPowerTransition<'state> {
    fn lower(
        parent_action: PhyParamTrackingAction,
        state: &'state mut crate::state::PhyState,
    ) -> Result<Self, PhyParamTrackingChildError> {
        let PhyParamTrackingAction::WifiTxPowerTrack {
            enabled,
            diagnostics,
        } = parent_action
        else {
            return Err(PhyParamTrackingChildError::UnsupportedAction);
        };
        let request = crate::tracking::power::PhyTxPowerTrackingRequest {
            enabled,
            wifi_channel: state.current_wifi_channel(),
        };
        Ok(Self {
            diagnostics,
            child: crate::tracking::power::PhyTxPowerTrackingTransition::new(
                request,
                state.tx_power_tracking_parameters(),
            ),
            state,
        })
    }

    pub(crate) fn parts(
        &mut self,
    ) -> (
        &mut crate::tracking::power::PhyTxPowerTrackingTransition,
        &crate::state::PhyState,
    ) {
        (&mut self.child, self.state)
    }

    pub const fn action(&self) -> crate::tracking::power::PhyTxPowerTrackingAction {
        self.child.action()
    }

    /// Commit the terminal child result and mint its identity-bound parent
    /// completion. An incomplete child is returned unchanged.
    pub fn commit(self) -> Result<PhyParamTrackingCompletion, Self> {
        let crate::tracking::power::PhyTxPowerTrackingAction::Complete(outcome) =
            self.child.action()
        else {
            return Err(self);
        };
        self.state.apply_tx_power_tracking_outcome(outcome);
        let gain_updated = outcome.gain_updated;
        let enabled = self.child.request().enabled;
        Ok(PhyParamTrackingCompletion::WifiTxPowerTracked {
            enabled,
            gain_updated,
        })
    }
}

/// Wi-Fi PHY-I2C child selected by the outer periodic transition.
///
/// The child names both field writes. It cannot mint the
/// parent's `WifiI2cTracked` acknowledgement until both writes finish and the
/// new semantic temperature band is committed to the same live PHY state.
pub struct PhyParamTrackingWifiI2cTransition<'state> {
    child: crate::tracking::i2c::PhyWifiI2cTrackingTransition,
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingWifiI2cTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingWifiI2cTransition")
            .field("action", &self.child.action())
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingWifiI2cTransition<'state> {
    fn lower(
        parent_action: PhyParamTrackingAction,
        state: &'state mut crate::state::PhyState,
    ) -> Result<Self, PhyParamTrackingChildError> {
        if parent_action != PhyParamTrackingAction::WifiI2cTrack {
            return Err(PhyParamTrackingChildError::UnsupportedAction);
        }
        Ok(Self {
            child: crate::tracking::i2c::PhyWifiI2cTrackingTransition::new(
                state.wifi_i2c_tracking_parameters(),
            ),
            state,
        })
    }

    pub const fn action(&self) -> crate::tracking::i2c::PhyWifiI2cTrackingAction {
        self.child.action()
    }

    pub fn advance(
        &mut self,
        completion: crate::tracking::i2c::PhyWifiI2cTrackingCompletion,
    ) -> Result<(), crate::tracking::i2c::PhyWifiI2cTrackingTransitionError> {
        self.child.advance(completion)
    }

    pub(crate) const fn record_mut(&mut self) -> &mut crate::record::PhyRecord {
        self.state.record_mut()
    }

    pub fn commit(self) -> Result<PhyParamTrackingCompletion, Self> {
        let crate::tracking::i2c::PhyWifiI2cTrackingAction::Complete(outcome) = self.child.action()
        else {
            return Err(self);
        };
        self.state.apply_wifi_i2c_tracking_outcome(outcome);
        Ok(PhyParamTrackingCompletion::WifiI2cTracked {
            band_changed: outcome.changed,
        })
    }
}

/// Final temperature child selected by the outer periodic transition.
///
/// Its driver runs [`crate::analog::temperature::temperature`] whole; only
/// the outcome it returns mints `TemperatureRead`. A fault leaves this
/// owner uncommitted and the pass ends with its error.
pub struct PhyParamTrackingTemperatureTransition<'state> {
    state: &'state mut crate::state::PhyState,
}

impl fmt::Debug for PhyParamTrackingTemperatureTransition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhyParamTrackingTemperatureTransition")
            .finish_non_exhaustive()
    }
}

impl<'state> PhyParamTrackingTemperatureTransition<'state> {
    /// The PHY's record, lent to the read beside the registers.
    pub(crate) const fn record_mut(&mut self) -> &mut crate::record::PhyRecord {
        self.state.record_mut()
    }

    fn lower(
        parent_action: PhyParamTrackingAction,
        state: &'state mut crate::state::PhyState,
    ) -> Result<Self, PhyParamTrackingChildError> {
        if parent_action != PhyParamTrackingAction::TemperatureRead {
            return Err(PhyParamTrackingChildError::UnsupportedAction);
        }
        Ok(Self { state })
    }

    pub(crate) fn commit_observed(
        self,
        outcome: crate::analog::temperature::PhyTemperatureOutcome,
        started: Option<u64>,
        completed: Option<u64>,
    ) -> PhyParamTrackingCompletion {
        self.state
            .apply_observed_temperature_outcome(outcome, started, completed);
        PhyParamTrackingCompletion::TemperatureRead
    }
}

#[cfg(test)]
mod tests;
