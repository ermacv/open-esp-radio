use super::*;

#[test]
fn registered_policy_projects_cold_facts_and_live_tracking_state() {
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());

    let cold = PhyParamTrackingPolicy::for_registered_state(&state);
    assert!(!cold.tracking_inhibited);
    assert!(cold.rfpll_cap_tracking_enabled);
    assert_eq!(cold.rfpll_cap_tracking_threshold, None);
    assert_eq!(cold.calibration_tracking_threshold, None);
    assert!(cold.calibration_tracking_enabled);

    state.set_temperature_tracking_debug(3, 17);
    let configured = PhyParamTrackingPolicy::for_registered_state(&state);
    assert_eq!(configured.rfpll_cap_tracking_threshold, Some(17));
    assert_eq!(configured.calibration_tracking_threshold, Some(17));
}

#[test]
fn a_diagnostic_calibration_threshold_reaches_the_policy_and_leaves_rfpll_alone() {
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    state.set_calibration_threshold(crate::CalibrationThreshold::Diagnostic(0));
    let forced = PhyParamTrackingPolicy::for_registered_state(&state);
    assert_eq!(forced.calibration_tracking_threshold, Some(0));
    assert_eq!(forced.rfpll_cap_tracking_threshold, None);

    state.set_calibration_threshold(crate::CalibrationThreshold::Vendor);
    let vendor = PhyParamTrackingPolicy::for_registered_state(&state);
    assert_eq!(vendor.calibration_tracking_threshold, None);
    assert_eq!(vendor.rfpll_cap_tracking_threshold, None);
}

#[test]
fn temperature_to_power_matches_all_signed_16_bit_deltas() {
    for raw_delta in 0..=u16::MAX {
        let delta = raw_delta as i16;
        assert_eq!(
            temperature_to_tracking_power(0, 0_i16.wrapping_sub(delta)),
            if delta > 0 {
                (delta / 8) as i8
            } else {
                ((i32::from(delta) / 3) as u8) as i8
            },
        );
    }
}
