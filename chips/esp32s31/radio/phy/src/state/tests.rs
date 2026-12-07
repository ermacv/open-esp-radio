use super::*;

#[test]
fn rfpll_tracking_reference_is_initialized_and_committed_only_on_update() {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(
        PhyRegisterTemperatureControl::FULL,
        PhyTemperatureOutcome {
            temperature: 20,
            sensor_index: 3,
            next_dac: 4,
            found_dac: 4,
        },
    );
    assert_eq!(
        state.rfpll_tracking_request(None),
        crate::tracking::rfpll::thermal::Request {
            current_temperature: 20,
            reference_temperature: 20,
            threshold_override: None,
            current_channel: 0,
        }
    );

    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: 25,
        sensor_index: 3,
        next_dac: 4,
        found_dac: 4,
    });
    state.commit_rfpll_tracking(crate::tracking::rfpll::thermal::Outcome {
        reference_temperature: 99,
        correction: None,
    });
    assert_eq!(
        state.rfpll_tracking_request(Some(7)).reference_temperature,
        20
    );

    state.commit_rfpll_tracking(crate::tracking::rfpll::thermal::Outcome {
        reference_temperature: 25,
        correction: Some(crate::tracking::rfpll::Outcome {
            search: crate::tracking::rfpll::search::Outcome {
                initial_cap: 100,
                selected_cap: 100,
                accepted_samples: 0,
            },
            memory: None,
        }),
    });
    assert_eq!(state.rfpll_tracking_request(None).reference_temperature, 25);
}

#[test]
fn calibration_tracking_references_are_semantic_and_commit_per_branch() {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(
        PhyRegisterTemperatureControl::FULL,
        PhyTemperatureOutcome {
            temperature: 20,
            sensor_index: 2,
            next_dac: 15,
            found_dac: 15,
        },
    );
    // A cold registration commits the common reference with its RX-gain
    // tables, not at its temperature step.
    assert_eq!(
        state
            .calibration_tracking_parameters(None)
            .common_reference_temperature,
        0
    );
    state.apply_rx_gain_init_outcome(crate::rx::gain::PhyRxGainInitOutcome {
        dc: None,
        generated_tables: true,
        wifi_last_index: 69,
        shared_last_index: 75,
    });
    let initial = state.calibration_tracking_parameters(None);
    assert_eq!(initial.common_reference_temperature, 20);
    assert_eq!(initial.transmit_reference_temperature, 20);
    assert_eq!(initial.transmit_reference_temperature, 20);

    state.apply_calibration_tracking_outcome(PhyCalibrationTrackingOutcome {
        threshold: 30,
        common_reference_temperature: 50,
        transmit_reference_temperature: 50,

        common_updated: true,
        transmit_updated: true,
        dcode: Some(PhyDcodeOutcome { codes: [7; 8] }),
        rx_gain: Some(crate::rx::gain::PhyRxGainInitOutcome {
            dc: Some(Default::default()),
            generated_tables: true,
            wifi_last_index: 69,
            shared_last_index: 75,
        }),
        channel: Some(crate::channel::PhyChipChannelOutcome {
            channel: 11,
            frequency_mhz: 2_462,
            cbw: 1,
            init_complete: true,
            temperature: PhyTemperatureOutcome {
                temperature: 50,
                sensor_index: 3,
                next_dac: 15,
                found_dac: 15,
            },
        }),
        wifi_tx_dc_pwdet: Some(crate::tx::dc_power_detector::PhyTxDcPwdetOutcome {
            dco: [[5; 4]; 3],
            total_measurements: 144,
        }),
    });
    let committed = state.calibration_tracking_parameters(Some(31));
    assert_eq!(committed.threshold_override, Some(31));
    assert_eq!(committed.common_reference_temperature, 50);
    assert_eq!(committed.transmit_reference_temperature, 50);

    assert_eq!(state.common.dcode, [7; 8]);
    assert_eq!(state.wifi.wifi_rx_table_last_index, 69);
    assert_eq!(state.wifi.shared_rx_table_last_index, 75);
    // The tables are the procedure's caller's to publish, never the
    // outcome's.
    assert_eq!(
        state.rx_gain_tables(),
        crate::rx::gain_calibration::PhyRxGainTables::CLEARED
    );
    assert!(
        state
            .wifi
            .calibration
            .contains(WifiCalibrationStatus::RX_GAIN_DC)
    );
    assert!(
        state
            .wifi
            .calibration
            .contains(WifiCalibrationStatus::RX_GAIN_TABLES)
    );
    assert_eq!(state.current_wifi_channel(), 11);
    assert_eq!(state.common.temperature, 50);
    assert_eq!(state.tx_dc_pwdet_parameters().dco, [[5; 4]; 3]);

    state.apply_calibration_tracking_outcome(PhyCalibrationTrackingOutcome {
        threshold: 30,
        common_reference_temperature: 60,
        transmit_reference_temperature: 60,

        common_updated: true,
        transmit_updated: true,
        dcode: None,
        rx_gain: None,
        channel: None,
        wifi_tx_dc_pwdet: Some(crate::tx::dc_power_detector::PhyTxDcPwdetOutcome {
            dco: [[6; 4]; 3],
            total_measurements: 144,
        }),
    });
    // A common update without its dcode, RX-gain and channel results is
    // inconsistent: nothing of it is published, the transmit half included.
    let rejected = state.calibration_tracking_parameters(None);
    assert_eq!(state.tx_dc_pwdet_parameters().dco, [[5; 4]; 3]);
    assert_eq!(rejected.common_reference_temperature, 50);
    assert_eq!(rejected.transmit_reference_temperature, 50);
    assert_eq!(state.common.dcode, [7; 8]);

    state.apply_calibration_tracking_outcome(PhyCalibrationTrackingOutcome {
        threshold: 30,
        common_reference_temperature: 70,
        transmit_reference_temperature: 70,

        common_updated: true,
        transmit_updated: false,
        dcode: Some(PhyDcodeOutcome { codes: [9; 8] }),
        rx_gain: Some(crate::rx::gain::PhyRxGainInitOutcome {
            dc: None,
            generated_tables: true,
            wifi_last_index: 69,
            shared_last_index: 75,
        }),
        channel: Some(crate::channel::PhyChipChannelOutcome {
            channel: 11,
            frequency_mhz: 2_462,
            cbw: 1,
            init_complete: true,
            temperature: PhyTemperatureOutcome {
                temperature: 70,
                sensor_index: 3,
                next_dac: 15,
                found_dac: 15,
            },
        }),
        wifi_tx_dc_pwdet: None,
    });
    let rejected_partial_rx = state.calibration_tracking_parameters(None);
    assert_eq!(rejected_partial_rx.common_reference_temperature, 50);
    assert_eq!(state.common.dcode, [7; 8]);
}

#[test]
fn periodic_gain_tracking_commits_only_terminal_runtime_outcomes() {
    let mut state = PhyState::new(PhyConfig::production());
    let immutable_config = state.config;
    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: 25,
        sensor_index: 3,
        next_dac: 4,
        found_dac: 4,
    });
    assert_eq!(
        state.tx_power_tracking_parameters(),
        PhyTxPowerTrackingParameters {
            current_temperature: 25,
            reference_temperature: 0,
            previous_tracking_temperature: 0,
            previous_tracking_gain_base: 0,
            wifi_gain_base: 0,
        }
    );

    state.apply_tx_power_tracking_outcome(PhyTxPowerTrackingOutcome {
        gain_updated: true,
        tracking_temperature: 25,
        tracking_gain_base: 5,
        wifi_gain_base: 5,
    });
    assert_eq!(state.channel_parameters().tx_gain_base, 5);
    assert_eq!(state.config, immutable_config);
    assert_eq!(
        state.tx_power_tracking_parameters(),
        PhyTxPowerTrackingParameters {
            current_temperature: 25,
            reference_temperature: 0,
            previous_tracking_temperature: 25,
            previous_tracking_gain_base: 5,
            wifi_gain_base: 5,
        }
    );

    state.apply_tx_power_tracking_outcome(PhyTxPowerTrackingOutcome {
        gain_updated: false,
        tracking_temperature: -60,
        tracking_gain_base: -12,
        wifi_gain_base: -12,
    });
    assert_eq!(state.channel_parameters().tx_gain_base, 5);
    assert_eq!(
        state
            .tx_power_tracking_parameters()
            .previous_tracking_temperature,
        25
    );
}

#[test]
fn tracking_gain_regeneration_uses_live_typed_state() {
    let state = PhyState::new(PhyConfig::production());
    let parameters = state.channel_parameters();
    let mut wifi = calculate_wifi_tx_gain(PhyWifiTxGainRequest {
        channel: 11,
        calibration_curve: parameters.tx_gain_curve,
        correction: parameters.tx_gain_correction,
        base_and_delta: 5,
    });
    wifi.seed = parameters.tx_gain_seed;
    wifi.config = parameters.tx_gain_config;
    assert_eq!(state.wifi_tracking_gain_image(11, 5), wifi);
}

#[test]
fn calibration_gain_regeneration_uses_pending_txdc_seed_before_state_commit() {
    let state = PhyState::new(PhyConfig::production());
    let pending = PhyTxDcPwdetOutcome {
        dco: [[0x1234; 4]; 3],
        total_measurements: 144,
    };
    let expected_seed = [0x1234_1234; 6];

    assert_ne!(state.channel_parameters().tx_gain_seed, expected_seed);
    assert_eq!(
        state.wifi_calibration_gain_image(11, pending).seed,
        expected_seed
    );
}

#[test]
fn runtime_views_are_independent_named_state() {
    let mut state = PhyState::default();
    state.set_dot11p_configuration(1, 0x5a);
    state.set_current_level(0x34);
    state.set_temperature_tracking_debug(0x78, 0x9a);

    assert_eq!(
        state.dot11p_configuration(),
        PhyDot11pConfiguration {
            enabled: 1,
            configuration: 0x5a,
        }
    );
    assert_eq!(state.current_level(), 0x34);
    assert_eq!(
        state.temperature_tracking_debug(),
        PhyTemperatureTrackingDebug {
            first: 0x78,
            second: 0x9a,
        }
    );
}

#[test]
fn generated_rx_gain_tables_commit_the_latest_temperature_as_common_reference() {
    let mut state = PhyState::default();
    state.common.temperature = 27;
    state.common.references.common = 20;
    let outcome = crate::rx::gain::PhyRxGainInitOutcome {
        dc: None,
        generated_tables: false,
        wifi_last_index: 69,
        shared_last_index: 75,
    };
    state.apply_rx_gain_init_outcome(outcome);
    assert_eq!(state.common.references.common, 20);
    state.apply_rx_gain_init_outcome(crate::rx::gain::PhyRxGainInitOutcome {
        generated_tables: true,
        ..outcome
    });
    assert_eq!(state.common.references.common, 27);
}

#[test]
fn registration_restarts_power_tracking_from_the_power_reference() {
    let temperature = |temperature| PhyTemperatureOutcome {
        temperature,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    };
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(PhyRegisterTemperatureControl::FULL, temperature(23));
    let power = state.tx_power_tracking_parameters();
    assert_eq!(power.reference_temperature, 23);
    assert_eq!(power.previous_tracking_temperature, 23);

    // A registration after the TX-power calibration keeps the reference and
    // restarts tracking from it, whatever the sample.
    state.common.references.power_tracking = 40;
    state
        .wifi
        .calibration
        .set(WifiCalibrationStatus::TX_POWER, true);
    let control = state.register_temperature_control();
    state.apply_register_temperature_outcome(control, temperature(30));
    let power = state.tx_power_tracking_parameters();
    assert_eq!(power.reference_temperature, 23);
    assert_eq!(power.previous_tracking_temperature, 23);
}

/// The RX-IQ root's gain search writes the loopback TX-IQ word (the
/// vendor's `LB_TXIQ`, `phy_param+230`): the second of TX-IQ's two
/// coefficients, not the first (`phy_param+208`).
#[test]
fn the_rx_iq_root_carries_tx_iq_s_loopback_coefficient() {
    let mut state = PhyState::default();
    state.apply_tx_iq_outcome(crate::tx::iq::PhyTxIqInitOutcome {
        coefficient: [0x0123, 0x0a35],
        external_dcode: [0, 0],
        temperature: crate::analog::temperature::PhyTemperatureOutcome {
            temperature: 25,
            sensor_index: 2,
            next_dac: 15,
            found_dac: 15,
        },
    });
    assert_eq!(state.rx_iq_parameters().loopback_tx_iq, 0x0a35);
    // The calibration's temperature is the outcome's.
    assert_eq!(
        state.calibration_snapshot().wifi.calibration_temperature,
        25
    );
}

#[test]
fn rx_table_preparation_updates_both_semantic_indices() {
    let mut state = PhyState::default();
    assert_eq!(
        state.prepare_rx_table_init(),
        PhyRxTableInitParameters {
            parameter_121: PHY_RX_TABLE_ENTRY_COUNT,
        }
    );
    assert_eq!(
        state.register_init_parameters(),
        PhyRegisterInitParameters {
            parameter_121: PHY_RX_TABLE_ENTRY_COUNT,
            parameter_120: PHY_RX_TABLE_ENTRY_COUNT,
        }
    );
}

#[test]
fn rx_saturation_is_one_way() {
    let mut state = PhyState::default();
    state.apply_rx_saturation(PhyRxSaturation {
        saturated_samples: 0,
    });
    assert!(!state.rx_gain_dc_parameters().rx_saturation_detected);
    state.apply_rx_saturation(PhyRxSaturation {
        saturated_samples: 1,
    });
    state.apply_rx_saturation(PhyRxSaturation {
        saturated_samples: 0,
    });
    assert!(state.rx_gain_dc_parameters().rx_saturation_detected);
}

#[test]
fn calibration_outputs_have_named_cache_fields() {
    let mut state = PhyState::default();
    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: -37,
        sensor_index: 3,
        next_dac: 11,
        found_dac: 11,
    });
    state.apply_dcode_outcome(PhyDcodeOutcome {
        codes: [1, 2, 3, 4, 5, 6, 7, 8],
    });

    let snapshot = state.calibration_snapshot();
    assert_eq!(snapshot.common.temperature, -37);
    assert_eq!(snapshot.common.sensor_index, 3);
    assert_eq!(snapshot.common.dcode, [1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn wifi_tx_calibration_updates_only_wifi_calibration_data() {
    let mut state = PhyState::default();
    let bluetooth_before = state.bluetooth_tx_dco();
    let outcome = PhyTxDcOutcome {
        dco: [
            [1, 2, 3, 4],
            [5, 6, 7, 8],
            [9, 10, 11, 12],
            [13, 14, 15, 16],
            [17, 18, 19, 20],
        ],
    };
    state.apply_tx_dc_outcome(outcome);
    state.apply_pwdet_outcome(PhyPwdetOutcome {
        reference_codes: [-101, 202],
    });

    assert_eq!(
        state.tx_dc_pwdet_parameters().dco,
        [outcome.dco[0], outcome.dco[1], outcome.dco[2]]
    );
    assert_eq!(state.pwdet_parameters().reference_codes, [-101, 202]);
    assert!(state.calibration_snapshot().wifi.pwdet_calibrated);
    assert_eq!(state.bluetooth_tx_dco(), bluetooth_before);
}

/// The cold calibration's results reach the wake's parameters and the
/// diagnostic snapshot whole: the RC result and its codes, the parameter
/// 0x18e and the three crystal duties.
#[test]
fn the_cold_results_reach_the_wake_and_the_snapshot() {
    let mut state = PhyState::default();
    let before = state.calibration_snapshot().common;
    assert_eq!(
        (
            before.rc_result,
            before.filter_dcap,
            before.i2c_frequency_parameter,
            before.xtal_duty
        ),
        (0, [0; 5], 0, [0; 3])
    );
    let rc = crate::analog::i2c::RcCalibration::of(45);
    let parameter = crate::analog::i2c::PhyRfInitParameterSnapshot::new(rc, 0x5a);
    state.write_cold_results(crate::calibration::cold::ColdResults::of_parts(
        parameter,
        [0x2a, 0x35, 0x36],
    ));
    assert_eq!(state.rf_init_parameter_snapshot(), parameter);
    let common = state.calibration_snapshot().common;
    assert_eq!(common.rc_result, 45);
    assert_eq!(common.filter_dcap, [33, 12, 14, 11, 16]);
    assert_eq!(common.i2c_frequency_parameter, 0x5a);
    assert_eq!(common.xtal_duty, [0x2a, 0x35, 0x36]);
}

#[test]
fn the_tracking_gain_image_takes_its_base_unadjusted() {
    let state = PhyState::new(PhyConfig::production());
    let mut expected = calculate_wifi_tx_gain(PhyWifiTxGainRequest {
        channel: 13,
        calibration_curve: state.channel_parameters().tx_gain_curve,
        correction: state.channel_parameters().tx_gain_correction,
        base_and_delta: 127,
    });
    expected.seed = state.channel_parameters().tx_gain_seed;
    expected.config = state.channel_parameters().tx_gain_config;
    assert_eq!(state.wifi_tracking_gain_image(13, 127), expected);
}

#[test]
fn the_calibration_snapshot_reads_committed_state() {
    let mut state = PhyState::default();
    let codes = [1, 2, 3, 4, 5, 6, 7, 8];
    state.apply_dcode_outcome(crate::analog::dcode::PhyDcodeOutcome { codes });
    let snapshot = state.calibration_snapshot();
    assert_eq!(snapshot.common.dcode, codes);
    state.write_cold_results(crate::calibration::cold::ColdResults::of_parts(
        crate::analog::i2c::PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::of(41),
            0,
        ),
        [0; 3],
    ));
    assert_eq!(state.calibration_snapshot().common.rc_result, 41);
    assert_eq!(
        state.rfpll_reference_temperature(),
        snapshot.common.rfpll_reference_temperature
    );
}

#[test]
fn a_new_state_s_tx_cap_starts_at_the_initial_attenuation_0x50() {
    // `phy_param`'s initial calibration attenuation, before any TX power
    // calibration has measured one.
    let state = PhyState::new(PhyConfig::production());
    assert_eq!(state.tx_cap_parameters().initial_attenuation, 0x50);
}
