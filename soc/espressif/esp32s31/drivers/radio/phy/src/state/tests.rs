use super::*;
use crate::PhyTemperatureOutcome;
use crate::analog::crystal_duty::CrystalDuty;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature;

#[test]
fn rfpll_tracking_reference_is_initialized_and_committed_only_on_update() {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(20),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
    });
    assert_eq!(
        state.rfpll_tracking_request(crate::channel::REGISTRATION_CHANNEL),
        crate::tracking::rfpll::Request {
            current_temperature: Temperature::from_celsius(20),
            reference_temperature: Temperature::from_celsius(20),
            current: crate::analog::rfpll::table_frequency!(11),
        }
    );

    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(25),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
    });
    assert_eq!(
        state
            .rfpll_tracking_request(crate::channel::REGISTRATION_CHANNEL)
            .reference_temperature,
        Temperature::from_celsius(20)
    );
    state.commit_rfpll_tracking(Temperature::from_celsius(25));
    assert_eq!(
        state
            .rfpll_tracking_request(crate::channel::REGISTRATION_CHANNEL)
            .reference_temperature,
        Temperature::from_celsius(25)
    );
}

#[test]
fn calibration_tracking_references_are_semantic_and_commit_per_branch() {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(20),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    });
    // A cold registration commits the common reference with its RX-gain
    // tables, not at its temperature step.
    assert_eq!(
        state.calibration_references(),
        [20, 0, 20].map(Temperature::from_celsius)
    );
    state.commit_rx_gain_tables();
    assert_eq!(
        state.calibration_references(),
        [20, 20, 20].map(Temperature::from_celsius)
    );

    // Each branch commits its own reference at the temperature that
    // decided it, whatever the state's temperature is after it; the
    // other's stays.
    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(55),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    });
    state.commit_common_reference(Temperature::from_celsius(50));
    assert_eq!(
        state.calibration_references(),
        [55, 50, 20].map(Temperature::from_celsius)
    );
    state.commit_transmit_reference(Temperature::from_celsius(60));
    assert_eq!(
        state.calibration_references(),
        [55, 50, 60].map(Temperature::from_celsius)
    );
}

#[test]
fn the_inputs_are_each_branch_s_shift_from_the_measurement_and_the_time_since() {
    use crate::tracking::decision::Measured;
    use oer_portable_time_values::{Duration, Instant};
    use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(20),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    });
    state.commit_rx_gain_tables();
    state.commit_rfpll_tracking(Temperature::from_celsius(10));
    let measured = Measured::new(Temperature::from_celsius(95));
    let never = state.tracking_inputs(&measured, Instant::from_micros(7));
    assert_eq!(never.temperature, Temperature::from_celsius(95));
    assert_eq!(never.rfpll, TemperatureShift::from_degrees(85));
    assert_eq!(never.common, TemperatureShift::from_degrees(75));
    assert_eq!(never.transmit, TemperatureShift::from_degrees(75));
    // The TX power's from the bounded 80, from its last tracking's 20 (the
    // registration's).
    assert_eq!(never.tx_power, TemperatureShift::from_degrees(60));
    assert_eq!(never.since, None, "no pass yet");
    state.mark_tracked(Instant::from_micros(1_000));
    let after = state.tracking_inputs(&measured, Instant::from_micros(4_000));
    assert_eq!(after.since, Some(Duration::from_micros(3_000)));
}

#[test]
fn the_tracking_s_gain_base_is_written_with_its_temperature() {
    let mut state = PhyState::new(PhyConfig::production());
    let immutable_config = state.config;
    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(25),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
    });
    assert_eq!(
        state.tx_power_tracking_parameters(),
        PhyTxPowerTrackingParameters {
            current_temperature: Temperature::from_celsius(25),
            reference_temperature: Temperature::from_celsius(0),
            previous_tracking_temperature: Temperature::from_celsius(0),
            previous_tracking_gain_base: GainBase::new(0),
            wifi_gain_base: GainBase::new(0),
        }
    );

    state.set_tx_power_tracking(GainBase::new(5));
    assert_eq!(state.wifi_tx_gain_base(), GainBase::new(5));
    assert_eq!(state.config, immutable_config);
    assert_eq!(
        state.tx_power_tracking_parameters(),
        PhyTxPowerTrackingParameters {
            current_temperature: Temperature::from_celsius(25),
            reference_temperature: Temperature::from_celsius(0),
            previous_tracking_temperature: Temperature::from_celsius(25),
            previous_tracking_gain_base: GainBase::new(5),
            wifi_gain_base: GainBase::new(5),
        }
    );
}

/// The tracking's gain image: the gains at its base, the state's rows as their seed, TX IQ's word
/// beside them.
#[test]
fn the_tracking_gain_image_is_of_the_state_s_places() {
    let mut state = PhyState::new(PhyConfig::production());
    let rows = [[0x123; 4]; 3].map(crate::TransmitDcPoints::of);
    state.set_power_detector_rows(rows);
    for (channel, base) in [
        (crate::analog::rfpll::table_frequency!(11), GainBase::new(5)),
        (
            crate::analog::rfpll::table_frequency!(13),
            GainBase::new(127),
        ),
    ] {
        let image = state.wifi_tracking_gain_image(channel, base);
        let request = crate::channel::wifi_tx_gain_request(state.tx_results(), channel, base);
        assert_eq!(image.gains, crate::channel::calculate_wifi_tx_gain(request));
        assert_eq!(image.seed, rows);
        assert_eq!(image.config, state.tx_results().iq().correction);
    }
}

#[test]
fn generated_rx_gain_tables_commit_the_latest_temperature_as_common_reference() {
    let mut state = PhyState::default();
    state.common.temperature = Temperature::from_celsius(27);
    state.common.references.common = Temperature::from_celsius(20);
    state.commit_rx_gain_tables();
    assert_eq!(
        state.common.references.common,
        Temperature::from_celsius(27)
    );
}

#[test]
fn registration_restarts_power_tracking_from_the_power_reference() {
    let temperature = |celsius| PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(celsius),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    };
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_register_temperature_outcome(temperature(23));
    let power = state.tx_power_tracking_parameters();
    assert_eq!(power.reference_temperature, Temperature::from_celsius(23));
    assert_eq!(
        power.previous_tracking_temperature,
        Temperature::from_celsius(23)
    );
}

/// The RX-IQ root's gain search writes the loopback TX-IQ word (the
/// vendor's `LB_TXIQ`, `phy_param+230`): the second of TX-IQ's two
/// coefficients, not the first (`phy_param+208`).
#[test]
fn the_rx_iq_root_carries_tx_iq_s_loopback_coefficient() {
    let mut state = PhyState::default();
    state.wifi.tx.iq = crate::tx::iq::PhyTxIqInitOutcome {
        correction: IqCorrection::new(2, 35),
        loopback: IqCorrection::new(20, 53),
        external_dcode: None,
        temperature: crate::PhyTemperatureOutcome {
            temperature: Temperature::from_celsius(25),
            sensor_range:
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
            next_range:
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        },
    };
    state.apply_tx_chain_temperature();
    assert_eq!(state.rx_iq_parameters().loopback_tx_iq.word(), 0x0a35);
    // The chain's end makes the TX IQ's temperature the state's.
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .common
            .temperature,
        Temperature::from_celsius(25)
    );
    // The calibration's temperature is the outcome's.
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .wifi
            .calibration_temperature,
        Temperature::from_celsius(25)
    );
}

/// The register init's indices are the generated tables' last indices,
/// capped at the RX table's entry count: constants of the build.
#[test]
fn the_register_init_takes_the_generated_tables_last_indices() {
    assert_eq!(
        crate::calibration::baseband::REGISTER_INIT,
        crate::calibration::baseband::PhyRegisterInitParameters {
            wifi: crate::calibration::baseband::TableLimit::constant::<71>(),
            shared: crate::calibration::baseband::TableLimit::constant::<75>(),
        }
    );
}

/// The saturation check's verdict: any saturated sample is a saturation;
/// the state keeps the last check's verdict.
#[test]
fn the_saturation_verdict_is_the_last_check_s() {
    use crate::rx::saturation::RxSaturation;
    let mut state = PhyState::default();
    assert_eq!(
        state.rx_gain_dc_parameters().rx_saturation,
        RxSaturation::Clear
    );
    for (samples, verdict) in [
        (0, RxSaturation::Clear),
        (1, RxSaturation::Detected),
        (8, RxSaturation::Detected),
        (0, RxSaturation::Clear),
    ] {
        state.apply_rx_saturation(PhyRxSaturation {
            saturated_samples: samples,
        });
        assert_eq!(
            state.rx_gain_dc_parameters().rx_saturation,
            verdict,
            "{samples}"
        );
    }
}

#[test]
fn calibration_outputs_have_named_cache_fields() {
    let mut state = PhyState::default();
    state.apply_temperature_outcome(PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(-37),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
    });
    state.set_dcodes(ChannelDcodes::of([1, 2, 3, 4, 5, 6, 7, 8]));

    let snapshot = state.calibration_snapshot(crate::channel::REGISTRATION_CHANNEL);
    assert_eq!(snapshot.common.temperature, Temperature::from_celsius(-37));
    assert_eq!(
        snapshot.common.sensor_range,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50
    );
    assert_eq!(snapshot.common.dcode.codes(), [1, 2, 3, 4, 5, 6, 7, 8]);
}

/// The tracking's revision of the TX DC writes the place's first three
/// rows and keeps the last two.
#[test]
fn the_tracking_s_revision_writes_the_tx_dc_s_first_three_rows() {
    let mut state = PhyState::default();
    state.wifi.tx.dc = crate::tx::dc_offset::TxDc::from_rows(
        [
            [1, 2, 3, 4],
            [5, 6, 7, 8],
            [9, 10, 11, 12],
            [13, 14, 15, 16],
            [17, 18, 19, 20],
        ]
        .map(crate::TransmitDcPoints::of),
    );
    let revised = [[21, 22, 23, 24], [25, 26, 27, 28], [29, 30, 31, 32]];
    state.set_power_detector_rows(revised.map(crate::TransmitDcPoints::of));
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .wifi
            .tx_dco
            .map(|points| points
                .codes()
                .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        [
            [21, 22, 23, 24],
            [25, 26, 27, 28],
            [29, 30, 31, 32],
            [13, 14, 15, 16],
            [17, 18, 19, 20],
        ]
    );
    assert_eq!(
        state
            .tx_results()
            .dc()
            .power_detector_rows()
            .map(|points| points
                .codes()
                .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        revised
    );
}

/// A pair of D-codes read with a zero in it is a reading: the IQ calibrations write neither code,
/// as the vendor's, and the snapshot holds both as read. Before a reading there is no pair.
#[test]
fn a_pair_read_with_a_zero_code_is_kept_and_not_written() {
    let mut state = PhyState::default();
    let kept = |state: &PhyState| {
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .common
            .dcode
            .codes()
    };
    let written = |state: &PhyState| {
        state
            .rx_iq_parameters()
            .channel_6_dcode
            .map(|pair| pair.external().is_some())
    };
    assert_eq!((kept(&state), written(&state)), ([0; 8], None));
    for (pair, external) in [
        ([5, 0], false),
        ([0, 5], false),
        ([0, 0], false),
        ([5, 6], true),
    ] {
        let codes = [1, 2, pair[0], pair[1], 3, 4, 7, 8];
        state.set_dcodes(ChannelDcodes::of(codes));
        assert_eq!((kept(&state), written(&state)), (codes, Some(external)));
    }
}

/// The cold calibration's results reach the wake's parameters and the
/// diagnostic snapshot whole: the RC result and its codes, the parameter
/// 0x18e and the three crystal duties.
#[test]
fn the_cold_results_reach_the_wake_and_the_snapshot() {
    let mut state = PhyState::default();
    let before = state
        .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
        .common;
    assert_eq!(
        (
            before.rc_result.get(),
            before.filter_dcap.codes(),
            before.charge_pump.get(),
            before.xtal_duty.bytes()
        ),
        (0, [0; 5], 0, [0; 2])
    );
    let rc = crate::analog::i2c::RcCalibration::of(45);
    let parameter = crate::analog::i2c::PhyRfInitParameterSnapshot::new(
        rc,
        crate::analog::i2c::ChargePumpByte::read(0x5a),
    );
    state.write_cold_results_for_tests(crate::calibration::cold::ColdResults::new(
        parameter,
        crate::analog::crystal_duty::CrystalDuties {
            middle: CrystalDuty::of(0x35),
            outer: CrystalDuty::of(0x36),
        },
    ));
    assert_eq!(state.rf_init_parameter_snapshot(), parameter);
    let common = state
        .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
        .common;
    assert_eq!(common.rc_result.get(), 45);
    assert_eq!(common.filter_dcap.codes(), [33, 12, 14, 11, 16]);
    assert_eq!(common.charge_pump.get(), 0x5a);
    assert_eq!(common.xtal_duty.bytes(), [0x35, 0x36]);
}

#[test]
fn the_calibration_snapshot_reads_committed_state() {
    let mut state = PhyState::default();
    let codes = [1, 2, 3, 4, 5, 6, 7, 8];
    state.set_dcodes(ChannelDcodes::of(codes));
    let snapshot = state.calibration_snapshot(crate::channel::REGISTRATION_CHANNEL);
    assert_eq!(snapshot.common.dcode.codes(), codes);
    state.write_cold_results_for_tests(crate::calibration::cold::ColdResults::new(
        crate::analog::i2c::PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::of(41),
            crate::analog::i2c::ChargePumpByte::ZERO,
        ),
        crate::analog::crystal_duty::CrystalDuties::ZERO,
    ));
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .common
            .rc_result
            .get(),
        41
    );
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
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .wifi
            .calibrated_attenuation
            .quarters(),
        0x50
    );
}

/// RX IQ's coefficient is the RX gain memory's Wi-Fi auxiliary word and
/// the snapshot's.
#[test]
fn rx_iq_s_coefficient_reaches_the_rx_gain_and_the_snapshot() {
    let mut state = PhyState::default();
    state.apply_rx_iq_outcome(IqCorrection::new(6, -4));
    assert_eq!(
        state.rx_gain_init_parameters().memory.wifi_auxiliary.word(),
        0x037c
    );
    assert_eq!(
        state
            .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
            .wifi
            .rx_iq_coefficient
            .word(),
        0x037c
    );
}

/// Before a calibration every code, reading and correction of the snapshot is zero, as in the
/// vendor's initial data: what the probe's record says of an unregistered PHY.
#[test]
fn a_new_state_s_codes_and_corrections_are_zero() {
    let wifi = PhyState::new(PhyConfig::production())
        .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
        .wifi;
    assert_eq!(
        wifi.tx_dco.map(|points| points
            .codes()
            .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        [[0; 4]; 5]
    );
    assert_eq!(wifi.tx_reference_codes.signed(), [0; 2]);
    assert_eq!(wifi.tx_iq_config.word(), 0);
    assert_eq!(wifi.tx_iq_coefficient.word(), 0);
    assert_eq!(wifi.rx_iq_coefficient.word(), 0);
    assert_eq!(
        wifi.wifi_index_dc.map(|pair| pair
            .codes()
            .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        [[0; 2]; 8]
    );
    assert_eq!(
        wifi.wifi_fine_dc.map(|pair| pair
            .codes()
            .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        [[0; 2]; FINE_CODES]
    );
    assert_eq!(
        wifi.shared_index_dc.map(|pair| pair
            .codes()
            .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)),
        [[0; 2]; 11]
    );
}

/// A registration seeds its results anew and leaves the application's choice as the state was made with it.
#[test]
fn a_calibration_that_begins_keeps_the_configuration() {
    for mic in [Channel14Mic::Off, Channel14Mic::On] {
        let mut state = PhyState::new(PhyConfig::production().with_channel_14_mic(mic));
        state.begin_full_calibration();
        assert_eq!(state.channel_14_mic(), mic);
    }
}
