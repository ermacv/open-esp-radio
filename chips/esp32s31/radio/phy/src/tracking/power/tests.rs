use super::*;

const PARAMETERS: PhyTxPowerTrackingParameters = PhyTxPowerTrackingParameters {
    current_temperature: 25,
    reference_temperature: 0,
    previous_tracking_temperature: 0,
    previous_tracking_gain_base: -3,
    wifi_gain_base: 1,
};

const REQUEST: PhyTxPowerTrackingRequest = PhyTxPowerTrackingRequest { enabled: true };

#[test]
fn a_kept_gain_base_stays_and_a_recomputation_starts_from_the_bounded_temperature() {
    use crate::tracking::decision::Branch;
    let hot = PhyTxPowerTrackingParameters {
        current_temperature: 85,
        reference_temperature: 72,
        previous_tracking_temperature: 71,
        ..PARAMETERS
    };
    let kept = decide_tx_power_tracking(REQUEST, hot, Branch::Keep);
    assert_eq!(kept.bounded_temperature, 80);
    assert!(!kept.recomputed);
    assert_eq!(kept.gain_base, PARAMETERS.previous_tracking_gain_base);

    // Recomputed from 80, not 85: (80 - 72) / 8 = 1.
    let recomputed = decide_tx_power_tracking(REQUEST, hot, Branch::Run);
    assert!(recomputed.recomputed);
    assert_eq!(recomputed.gain_base, 1);
}

#[test]
fn disabled_or_equal_gain_base_requires_no_update() {
    let mut disabled = REQUEST;
    disabled.enabled = false;
    let decision =
        decide_tx_power_tracking(disabled, PARAMETERS, crate::tracking::decision::Branch::Run);
    assert!(decision.recomputed);
    assert!(!decision.update_required);

    // 25 above the reference recomputes the gain base 25 / 8 = 3: the
    // published one already.
    let same = PhyTxPowerTrackingParameters {
        wifi_gain_base: 3,
        ..PARAMETERS
    };
    let decision = decide_tx_power_tracking(REQUEST, same, crate::tracking::decision::Branch::Run);
    assert_eq!(decision.gain_base, 3);
    assert!(!decision.update_required);

    // From the published 1, the same recomputation is an update.
    let decision =
        decide_tx_power_tracking(REQUEST, PARAMETERS, crate::tracking::decision::Branch::Run);
    assert_eq!(decision.gain_base, 3);
    assert!(decision.update_required);
}
