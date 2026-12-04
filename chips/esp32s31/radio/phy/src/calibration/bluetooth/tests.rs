use super::*;
use crate::analog::pbus::ForceTxRx;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};

#[test]
fn gain_index_conversion_preserves_only_the_two_rom_encodings() {
    assert_eq!(bluetooth_gain_index_to_baseband(0), 0);
    assert_eq!(bluetooth_gain_index_to_baseband(1), 0x80);
    assert_eq!(bluetooth_gain_index_to_baseband(2), 0x100);
    assert_eq!(bluetooth_gain_index_to_baseband(3), 0);
    assert_eq!(bluetooth_gain_index_to_baseband(u32::MAX), 0);
}

#[test]
fn baseband_conversion_rejects_noncanonical_values() {
    assert_eq!(bluetooth_baseband_to_gain_index(0), 0);
    assert_eq!(bluetooth_baseband_to_gain_index(0x80), 1);
    assert_eq!(bluetooth_baseband_to_gain_index(0x100), 2);
    assert_eq!(bluetooth_baseband_to_gain_index(0x180), 0);
    assert_eq!(bluetooth_baseband_to_gain_index(u32::MAX), 0);
}

#[test]
fn bluetooth_gain_image_matches_the_linked_vendor_cold_state() {
    let state = crate::state::PhyState::default();
    let image = state.bluetooth_tx_gain_image();
    assert_eq!(
        image.output_72,
        [1, 1, 1, 2, 3, 5, 11, 13, 14, 22, 22, 31, 63, 63, 63, 63]
    );
    assert_eq!(
        image.output_64.map(PhyBluetoothBasebandGain::word),
        [
            0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x100, 0x100, 0x100, 0x100, 0x100,
            0x100, 0x100, 0x100,
        ]
    );
    assert_eq!(
        image.output_32,
        [5, 5, 5, 2, 4, 2, 3, 1, 0, 0, 12, 10, 1, 13, 24, 24]
    );
}

#[test]
fn bluetooth_txdc_outcome_updates_only_three_bt_rows() {
    let mut state = crate::state::PhyState::default();
    let wifi_before = state.tx_dc_pwdet_parameters();
    let outcome = crate::tx::dc_offset::PhyTxDcOutcome {
        dco: [
            [0x101, 0x102, 0x103, 0x104],
            [0x201, 0x202, 0x203, 0x204],
            [0x301, 0x302, 0x303, 0x304],
            [0x401, 0x402, 0x403, 0x404],
            [0x501, 0x502, 0x503, 0x504],
        ],
    };

    state.apply_bluetooth_tx_dc_outcome(outcome);

    assert!(state.bluetooth_tx_dc_calibrated());
    assert_eq!(state.tx_dc_pwdet_parameters(), wifi_before);
    assert_eq!(
        state.bluetooth_tx_dco(),
        [outcome.dco[0], outcome.dco[1], outcome.dco[2]]
    );
}

fn power_parameters() -> PhyBluetoothTxPowerParameters {
    PhyBluetoothTxPowerParameters {
        calibration: crate::tx::power::PhyTxPowerParameters {
            already_calibrated: false,
            crystal_selector: 0,
            environment: crate::tx::calibration::PhyTxCalibrationParameters {
                pbus_tx_path_value: 0,
                pbus_rx_path_value: 0,
                dco: [0; 4],
            },
            capacitance: [1, 2, 3, 4, 5, 6],
            target_adjustment: 0,
            power_offset: 0,
            initial_attenuation: 8,
            clear_tone_after_ready: false,
            reference_codes: [80, 120],
        },
        pbus_power_path_value: 7,
        pbus_tx_path_value: 9,
        dco: [0x101, 0x102, 0x103, 0x104],
        tone_selector: 0x55,
    }
}

fn complete_i2c_control(action: PhyBluetoothTxPowerAction) -> PhyBluetoothTxPowerCompletion {
    let PhyBluetoothTxPowerAction::I2cControl(operation) = action else {
        panic!("expected I2C action, got {action:?}");
    };
    use oer_chips_esp32s31_hal::radio::phy::i2c::{
        BluetoothTxPowerControlCompletion as Completion,
        BluetoothTxPowerControlOperation as Operation,
    };
    PhyBluetoothTxPowerCompletion::I2cControl(match operation {
        Operation::PrepareRestore => Completion::RestorePrepared,
        Operation::ConfigureCalibration => Completion::CalibrationConfigured,
        Operation::Restore => Completion::Restored,
    })
}

#[test]
fn bluetooth_power_root_preserves_vendor_prefix_and_bt_child_mode() {
    let mut transition = PhyBluetoothTxPowerTransition::new(power_parameters());
    for _ in 0..2 {
        let completion = complete_i2c_control(transition.action());
        transition.advance(completion).unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Prepare(power_parameters().calibration.environment)
    );
    transition
        .advance(PhyBluetoothTxPowerCompletion::Prepare(Ok(())))
        .unwrap();

    for expected in [
        ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1c7),
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    ] {
        assert_eq!(
            transition.action(),
            PhyBluetoothTxPowerAction::ForcePbus(expected)
        );
        transition
            .advance(PhyBluetoothTxPowerCompletion::PbusCompleted(expected))
            .unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::ReadPbus(PbusPoint::new(Selector::Bb, PbusPath::First))
    );
    transition
        .advance(PhyBluetoothTxPowerCompletion::PbusRead {
            point: PbusPoint::new(Selector::Bb, PbusPath::First),
            value: 0x41,
        })
        .unwrap();
    for expected in [
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x43),
        ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0x48),
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x101),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x102),
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x103),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x104),
    ] {
        assert_eq!(
            transition.action(),
            PhyBluetoothTxPowerAction::ForcePbus(expected)
        );
        transition
            .advance(PhyBluetoothTxPowerCompletion::PbusCompleted(expected))
            .unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Calibration {
            parameters: power_parameters().calibration,
            tone_selector: power_parameters().tone_selector,
        }
    );
}

#[test]
fn bluetooth_prepare_failure_restores_pac_owned_i2c_control_before_terminal_failure() {
    let mut transition = PhyBluetoothTxPowerTransition::new(power_parameters());
    for _ in 0..2 {
        let completion = complete_i2c_control(transition.action());
        transition.advance(completion).unwrap();
    }
    transition
        .advance(PhyBluetoothTxPowerCompletion::Prepare(Err(
            crate::fault::PhyFault::Pbus,
        )))
        .unwrap();

    assert!(matches!(
        transition.action(),
        PhyBluetoothTxPowerAction::I2cControl(
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation::Restore
        )
    ));
    let completion = complete_i2c_control(transition.action());
    transition.advance(completion).unwrap();
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Cleanup(power_parameters().calibration.environment)
    );
    // The environment's fault is kept over a take-down that ends well.
    transition
        .advance(PhyBluetoothTxPowerCompletion::Cleanup(None))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Failed(PhyBluetoothTxPowerFailure::Calibration(
            crate::fault::PhyFault::Pbus
        ))
    );
}

#[test]
fn bluetooth_power_body_fault_is_kept_over_the_take_down_fault() {
    let mut transition = PhyBluetoothTxPowerTransition {
        parameters: power_parameters(),
        step: PhyBluetoothTxPowerStep::Calibration,
    };
    transition
        .advance(PhyBluetoothTxPowerCompletion::Calibration(Err(
            crate::fault::PhyFault::SarReady,
        )))
        .unwrap();
    let completion = complete_i2c_control(transition.action());
    transition.advance(completion).unwrap();
    transition
        .advance(PhyBluetoothTxPowerCompletion::Cleanup(Some(
            crate::fault::PhyFault::Pbus,
        )))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Failed(PhyBluetoothTxPowerFailure::Calibration(
            crate::fault::PhyFault::SarReady
        ))
    );
}

#[test]
fn bluetooth_power_take_down_fault_fails_a_good_body() {
    let mut transition = PhyBluetoothTxPowerTransition {
        parameters: power_parameters(),
        step: PhyBluetoothTxPowerStep::Calibration,
    };
    let outcome = crate::tx::power::PhyTxPowerOutcome {
        reference_codes: [80, 120],
        power_curve: [1, 2, 3],
        point_corrections: [0; 3],
        power_adjustment: 0,
        final_attenuation: 4,
        current_channel: 0,
        calibration_performed: true,
    };
    transition
        .advance(PhyBluetoothTxPowerCompletion::Calibration(Ok(outcome)))
        .unwrap();
    let completion = complete_i2c_control(transition.action());
    transition.advance(completion).unwrap();
    transition
        .advance(PhyBluetoothTxPowerCompletion::Cleanup(Some(
            crate::fault::PhyFault::Pbus,
        )))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyBluetoothTxPowerAction::Failed(PhyBluetoothTxPowerFailure::Calibration(
            crate::fault::PhyFault::Pbus
        ))
    );
}

#[test]
fn bluetooth_power_outcome_publishes_bt_fields_only() {
    let mut state = crate::state::PhyState::default();
    let wifi_before = state.tx_power_parameters();
    state.apply_bluetooth_tx_power_outcome(PhyBluetoothTxPowerOutcome {
        calibration: crate::tx::power::PhyTxPowerOutcome {
            reference_codes: [80, 120],
            power_curve: [-3, 4, 5],
            point_corrections: [6, -7, 8],
            power_adjustment: -9,
            final_attenuation: 13,
            current_channel: 11,
            calibration_performed: true,
        },
    });
    assert!(state.bluetooth_tx_power_calibrated());
    let wifi_after = state.tx_power_parameters();
    assert_eq!(wifi_after.reference_codes, wifi_before.reference_codes);
    assert_eq!(wifi_after.capacitance, wifi_before.capacitance);
    assert_eq!(wifi_after.initial_attenuation, 13);
    assert_eq!(
        state.bluetooth_tx_power_result(),
        ([-3, 4, 5], [6, -7, 8], -9)
    );
}

#[test]
fn bluetooth_gain_parent_starts_with_the_recovered_full_frequency_rfpll() {
    let mut transition = crate::state::PhyState::default().bluetooth_tx_gain_init_transition(
        crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST.nested(),
    );

    assert!(matches!(
        transition.step_local().unwrap(),
        PhyBluetoothTxGainInitLocalStep::External(PhyBluetoothTxGainInitAction::Rfpll(
            crate::analog::rfpll::RfpllFrequencyRequest {
                frequency_code: 0x985,
                offset: 0,
                ..
            }
        ))
    ));
    assert_eq!(
        transition.advance_external(PhyBluetoothTxGainInitCompletion::Published(
            PhyBluetoothTxGainPublication::new(
                crate::state::PhyState::default().bluetooth_tx_gain_image(),
            ),
        )),
        Err(PhyBluetoothTxGainInitTransitionError::WrongCompletion)
    );
}

#[test]
fn retained_bluetooth_calibration_skips_only_expensive_children() {
    let mut transition = crate::state::PhyState::default().bluetooth_tx_gain_init_transition(
        crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST.nested(),
    );
    transition.parameters.tx_dc_calibrated = true;
    transition
        .parameters
        .tx_power
        .calibration
        .already_calibrated = true;
    transition.step = PhyBluetoothTxGainInitStep::TxCap;

    assert_eq!(
        transition.step_local().unwrap(),
        PhyBluetoothTxGainInitLocalStep::External(PhyBluetoothTxGainInitAction::TxCap(
            transition.parameters.capacitance
        ))
    );
    transition
        .advance_external(PhyBluetoothTxGainInitCompletion::TxCap(Ok(())))
        .unwrap();

    assert_eq!(
        transition.step_local().unwrap(),
        PhyBluetoothTxGainInitLocalStep::StateAdvanced
    );
    assert!(matches!(
        transition.step_local().unwrap(),
        PhyBluetoothTxGainInitLocalStep::External(PhyBluetoothTxGainInitAction::TxDcPwdet { .. })
    ));
}

/// Drive a transition parked before publication to completion; returns the
/// forces of TX/RX before and after the gain-memory publication.
fn force_writes_around_publication(
    depth: crate::analog::pbus::PhyForceTxRxDepth,
) -> [std::vec::Vec<ForceTxRx>; 2] {
    let state = crate::state::PhyState::default();
    let mut transition = state.bluetooth_tx_gain_init_transition(depth);
    let publication = PhyBluetoothTxGainPublication::new(state.bluetooth_tx_gain_image());
    transition.power = Some(PhyBluetoothTxPowerOutcome {
        calibration: crate::tx::power::PhyTxPowerOutcome {
            reference_codes: [80, 120],
            power_curve: [-3, 4, 5],
            point_corrections: [6, -7, 8],
            power_adjustment: -9,
            final_attenuation: 13,
            current_channel: 11,
            calibration_performed: true,
        },
    });
    transition.step =
        PhyBluetoothTxGainInitStep::Gain(PhyBluetoothTxGainChild::new(publication, depth));
    let mut writes = [std::vec::Vec::new(), std::vec::Vec::new()];
    let mut published = false;
    loop {
        let completion = match transition.step_local().unwrap() {
            PhyBluetoothTxGainInitLocalStep::StateAdvanced => continue,
            PhyBluetoothTxGainInitLocalStep::Complete(_) => return writes,
            PhyBluetoothTxGainInitLocalStep::Failed(failure) => panic!("{failure:?}"),
            PhyBluetoothTxGainInitLocalStep::External(action) => match action {
                PhyBluetoothTxGainInitAction::Publish(publication) => {
                    published = true;
                    PhyBluetoothTxGainInitCompletion::Published(publication)
                }
                PhyBluetoothTxGainInitAction::ForceTxRx(force) => {
                    writes[usize::from(published)].push(force);
                    PhyBluetoothTxGainInitCompletion::TxRxForced(force)
                }
                action => panic!("unexpected action {action:?}"),
            },
        };
        transition.advance_external(completion).unwrap();
    }
}

#[test]
fn gain_child_force_pair_follows_the_vendor_nesting_count() {
    let outermost = crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST;
    assert_eq!(
        force_writes_around_publication(outermost),
        [std::vec![ForceTxRx::Hold], std::vec![ForceTxRx::Release]]
    );
    // Inside the registration pair the child's release forces again.
    assert_eq!(
        force_writes_around_publication(outermost.nested()),
        [std::vec![], std::vec![ForceTxRx::Hold]]
    );
    assert_eq!(
        force_writes_around_publication(outermost.nested().nested()),
        [std::vec![], std::vec![]]
    );
}
