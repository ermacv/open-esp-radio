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
fn disabled_or_equal_gain_base_requires_no_update() {
    let mut disabled = REQUEST;
    disabled.enabled = false;
    let decision = decide_tx_power_tracking(disabled, PARAMETERS);
    assert!(decision.recomputed);
    assert!(!decision.update_required);

    // 25 above the reference recomputes the gain base 25 / 8 = 3: the
    // published one already.
    let same = PhyTxPowerTrackingParameters {
        wifi_gain_base: 3,
        ..PARAMETERS
    };
    let decision = decide_tx_power_tracking(REQUEST, same);
    assert_eq!(decision.gain_base, 3);
    assert!(!decision.update_required);

    // From the published 1, the same recomputation is an update.
    let decision = decide_tx_power_tracking(REQUEST, PARAMETERS);
    assert_eq!(decision.gain_base, 3);
    assert!(decision.update_required);
}
