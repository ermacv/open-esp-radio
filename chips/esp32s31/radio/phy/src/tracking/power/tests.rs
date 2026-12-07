use super::*;

const PARAMETERS: PhyTxPowerTrackingParameters = PhyTxPowerTrackingParameters {
    current_temperature: 25,
    reference_temperature: 0,
    previous_tracking_temperature: 0,
    previous_tracking_gain_base: -3,
    wifi_gain_base: 1,
};

const REQUEST: PhyTxPowerTrackingRequest = PhyTxPowerTrackingRequest {
    enabled: true,
    wifi_channel: 11,
};

#[test]
fn decision_holds_the_relaxed_threshold_and_bounds_the_temperature() {
    let decision = decide_tx_power_tracking(
        REQUEST,
        PhyTxPowerTrackingParameters {
            current_temperature: 85,
            reference_temperature: 78,
            previous_tracking_temperature: 71,
            ..PARAMETERS
        },
    );
    assert_eq!(decision.bounded_temperature, 80);
    assert_eq!(decision.threshold, 10);
    assert!(!decision.recomputed);
    assert_eq!(decision.gain_base, PARAMETERS.previous_tracking_gain_base);

    // Nine degrees from the last tracking: below the threshold, whatever
    // the reference delta (the strict pair would have recomputed).
    let decision = decide_tx_power_tracking(
        REQUEST,
        PhyTxPowerTrackingParameters {
            current_temperature: 9,
            reference_temperature: 0,
            previous_tracking_temperature: 0,
            ..PARAMETERS
        },
    );
    assert_eq!(decision.threshold, 10);
    assert!(!decision.recomputed);

    // Ten degrees: at the threshold, recomputed from the reference.
    let decision = decide_tx_power_tracking(
        REQUEST,
        PhyTxPowerTrackingParameters {
            current_temperature: 16,
            reference_temperature: 0,
            previous_tracking_temperature: 6,
            ..PARAMETERS
        },
    );
    assert!(decision.recomputed);
    assert_eq!(decision.gain_base, 2);
}

#[test]
fn disabled_or_equal_gain_base_commits_nothing() {
    let mut disabled = REQUEST;
    disabled.enabled = false;
    let transition = PhyTxPowerTrackingTransition::new(disabled, PARAMETERS);
    assert!(transition.decision().recomputed);
    assert_eq!(
        transition.action(),
        PhyTxPowerTrackingAction::Complete(PhyTxPowerTrackingOutcome {
            gain_updated: false,
            tracking_temperature: PARAMETERS.previous_tracking_temperature,
            tracking_gain_base: PARAMETERS.previous_tracking_gain_base,
            wifi_gain_base: PARAMETERS.wifi_gain_base,
        })
    );

    // 25 above the reference recomputes the gain base 25 / 8 = 3: the
    // published one already.
    let same = PhyTxPowerTrackingParameters {
        wifi_gain_base: 3,
        ..PARAMETERS
    };
    assert_eq!(
        PhyTxPowerTrackingTransition::new(REQUEST, same).action(),
        PhyTxPowerTrackingAction::Complete(PhyTxPowerTrackingOutcome {
            gain_updated: false,
            tracking_temperature: same.previous_tracking_temperature,
            tracking_gain_base: same.previous_tracking_gain_base,
            wifi_gain_base: same.wifi_gain_base,
        })
    );
}

/// Complete the pending force or release of TX/RX, if one is asked;
/// returns what was asked.
fn complete_force(transition: &mut PhyTxPowerTrackingTransition) -> Option<ForceTxRx> {
    let PhyTxPowerTrackingAction::ForceTxRx(force) = transition.action() else {
        return None;
    };
    transition
        .advance(PhyTxPowerTrackingCompletion::TxRxForced(force))
        .unwrap();
    Some(force)
}

#[test]
fn wifi_update_owns_bbpll_and_gain_order() {
    let mut transition = PhyTxPowerTrackingTransition::new(REQUEST, PARAMETERS);
    assert_eq!(transition.decision().gain_base, 3);
    assert_eq!(
        transition.action(),
        PhyTxPowerTrackingAction::SetBbpllCalibration {
            calibration: PhyBbpllCalibration::Enabled
        }
    );
    transition
        .advance(PhyTxPowerTrackingCompletion::BbpllCalibrationSet {
            calibration: PhyBbpllCalibration::Enabled,
        })
        .unwrap();
    // The gain child runs at nesting level zero and owns the force pair.
    assert_eq!(complete_force(&mut transition), Some(ForceTxRx::Hold));
    assert_eq!(
        transition.action(),
        PhyTxPowerTrackingAction::RegenerateWifiGain {
            channel: 11,
            gain_base: 3
        }
    );
    transition.gain_published().unwrap();
    assert_eq!(complete_force(&mut transition), Some(ForceTxRx::Release));
    transition
        .advance(PhyTxPowerTrackingCompletion::BbpllCalibrationSet {
            calibration: PhyBbpllCalibration::Disabled,
        })
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyTxPowerTrackingAction::Complete(PhyTxPowerTrackingOutcome {
            gain_updated: true,
            tracking_temperature: PARAMETERS.current_temperature,
            tracking_gain_base: 3,
            wifi_gain_base: 3,
        })
    );
}

impl PhyTxPowerTrackingTransition {
    /// The decision the transition was made with, for the tests' read-back.
    pub(crate) const fn decision(self) -> PhyTxPowerTrackingDecision {
        self.decision
    }
}

impl ControlBinding {
    /// The action a control edge lowers, for the executor's test port.
    pub(crate) const fn action(&self) -> PhyTxPowerTrackingAction {
        match self.0 {
            ControlEdge::SetBbpllCalibration { calibration } => {
                PhyTxPowerTrackingAction::SetBbpllCalibration { calibration }
            }
            ControlEdge::ForceTxRx(force) => PhyTxPowerTrackingAction::ForceTxRx(force),
        }
    }
}
