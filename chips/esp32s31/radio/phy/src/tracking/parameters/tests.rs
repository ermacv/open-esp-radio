use super::*;

const POLICY: PhyParamTrackingPolicy = PhyParamTrackingPolicy {
    tracking_inhibited: false,
    rfpll_cap_tracking_enabled: true,
    rfpll_cap_tracking_threshold: None,
    calibration_tracking_threshold: None,
    diagnostics: PhyTrackingDiagnostics::Enabled,
    calibration_tracking_enabled: true,
};

#[test]
fn rfpll_child_routes_threshold_and_commits_only_when_complete() {
    let policy = PhyParamTrackingPolicy {
        rfpll_cap_tracking_threshold: Some(6),
        calibration_tracking_enabled: false,
        ..POLICY
    };
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    state.apply_register_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 20,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 25,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });

    let child = PhyParamTrackingRfpllTransition::new(policy, &mut state);
    let crate::tracking::rfpll::thermal::Action::Complete(outcome) = child.action() else {
        panic!("six-unit override must skip a five-unit delta")
    };
    assert!(outcome.correction.is_none());
    assert_eq!(child.commit().ok(), Some(false));
    assert_eq!(state.rfpll_tracking_request(None).reference_temperature, 20);

    state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 35,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    let child = PhyParamTrackingRfpllTransition::new(
        PhyParamTrackingPolicy {
            rfpll_cap_tracking_threshold: None,
            ..policy
        },
        &mut state,
    );
    assert_eq!(
        child.action(),
        crate::tracking::rfpll::thermal::Action::SetGrantProtect { enabled: true }
    );
    let child = child.commit().unwrap_err();
    assert_eq!(
        child.action(),
        crate::tracking::rfpll::thermal::Action::SetGrantProtect { enabled: true }
    );
}
#[test]
fn measured_rfpll_reference_waits_for_restoration_and_commit() {
    use crate::tracking::rfpll::{self, search, thermal};
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    state.apply_register_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 20,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 35,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    let mut child = PhyParamTrackingRfpllTransition::new(POLICY, &mut state);
    for _ in 0..256 {
        assert_eq!(
            child
                .state()
                .rfpll_tracking_request(None)
                .reference_temperature,
            20
        );
        if child.action() == thermal::Action::RestoreHardwareControl {
            break;
        }
        child = child
            .commit()
            .expect_err("no commit before physical restoration");
        let completion = match child.action() {
            thermal::Action::SetGrantProtect { enabled } => {
                thermal::Completion::GrantProtectSet { enabled }
            }
            thermal::Action::SelectSoftwareControl => thermal::Completion::SoftwareControlSelected,
            thermal::Action::Settle => thermal::Completion::Settled,
            thermal::Action::ObserveBoundary => thermal::Completion::BoundaryObserved,
            thermal::Action::Correct(rfpll::Action::Search(action)) => {
                let completion = match action {
                    search::Action::ReadInitialCap => search::Completion::InitialCap(100),
                    search::Action::EnableSearch => search::Completion::SearchEnabled,
                    search::Action::WriteCap(value) => search::Completion::CapWritten(value),
                    search::Action::DelayMicros(value) => search::Completion::DelayElapsed(value),
                    search::Action::ReadStatus => search::Completion::Status(search::Status::Other),
                    search::Action::Complete(_) => panic!("unexpected search terminal"),
                };
                child
                    .transition_mut()
                    .correction_mut()
                    .expect("admitted correction")
                    .advance(rfpll::Completion::Search(completion))
                    .unwrap();
                if matches!(
                    child.action(),
                    thermal::Action::Correct(rfpll::Action::Complete(_))
                ) {
                    child
                        .transition_mut()
                        .finish_correction()
                        .expect("correction complete");
                }
                continue;
            }
            action => panic!("unexpected action {action:?}"),
        };
        child.transition_mut().advance(completion).unwrap();
    }
    assert_eq!(child.action(), thermal::Action::RestoreHardwareControl);
    child = child.commit().unwrap_err();
    assert_eq!(
        child.transition_mut().advance(thermal::Completion::Settled),
        Err(rfpll::Error::WrongCompletion)
    );
    child
        .transition_mut()
        .advance(thermal::Completion::HardwareControlRestored)
        .unwrap();
    // The correction withdraws its grant protection before its commit.
    assert_eq!(
        child.action(),
        thermal::Action::SetGrantProtect { enabled: false }
    );
    child = child.commit().unwrap_err();
    child
        .transition_mut()
        .advance(thermal::Completion::GrantProtectSet { enabled: false })
        .unwrap();
    assert_eq!(
        child
            .state()
            .rfpll_tracking_request(None)
            .reference_temperature,
        20
    );
    assert_eq!(child.commit().ok(), Some(true));
    assert_eq!(state.rfpll_tracking_request(None).reference_temperature, 35);
}

#[test]
fn registered_policy_projects_cold_facts_and_live_tracking_state() {
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());

    let cold = PhyParamTrackingPolicy::for_registered_state(&state);
    assert!(!cold.tracking_inhibited);
    assert!(cold.rfpll_cap_tracking_enabled);
    assert_eq!(cold.rfpll_cap_tracking_threshold, None);
    assert_eq!(cold.calibration_tracking_threshold, None);
    assert_eq!(cold.diagnostics, PhyTrackingDiagnostics::Disabled);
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
