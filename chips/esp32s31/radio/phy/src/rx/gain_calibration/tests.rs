use super::*;

/// A radio search that ends at its last round without converging keeps
/// the codes it forced in that round; a baseband search that does keeps
/// its initial codes.
#[test]
fn radio_final_iteration_publishes_the_codes_actually_forced_and_baseband_exhaustion_restores_initial()
 {
    for stage in [
        PhyRxDcCalibrationStage::Radio,
        PhyRxDcCalibrationStage::Baseband,
    ] {
        let request = PhyRxDcCalibrationRequest {
            bank: PhyRxGainDcBank::Wifi,
            stage,
            control: 0x800,
            initial: [0x100; 2],
            gain_index: 3,
            rx_saturation: crate::rx::saturation::RxSaturation::Clear,
        };
        let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
        let iterations = if stage == PhyRxDcCalibrationStage::Radio {
            8
        } else {
            12
        };
        for index in 0..iterations {
            let forced = policy.current;
            if stage == PhyRxDcCalibrationStage::Baseband {
                assert!(
                    policy
                        .accept(
                            request,
                            0,
                            3,
                            super::DcLevel::Low,
                            crate::calibration::estimator::PhyDcIqEstimate {
                                i: 0,
                                q: 0,
                                power: 1
                            },
                            0
                        )
                        .is_none()
                );
            }
            let result = policy.accept(
                request,
                0,
                3,
                super::DcLevel::High,
                crate::calibration::estimator::PhyDcIqEstimate {
                    i: 64,
                    q: -64,
                    power: 1,
                },
                0,
            );
            if index + 1 < iterations {
                assert!(result.is_none());
            } else {
                let result = result.expect("finite calibration");
                assert_eq!(result.converged, super::Convergence::Limited);
                assert_eq!(
                    result.configuration,
                    if stage == PhyRxDcCalibrationStage::Radio {
                        forced
                    } else {
                        request.initial
                    }
                );
            }
        }
    }
}

#[test]
fn correction_thresholds_and_shared_mixer_commands_keep_the_reference_policy() {
    assert_eq!(rx_dc_calibration_correction(1, 2, 0), 0);
    assert_eq!(rx_dc_calibration_correction(-1, 2, 0), 0);
    assert_eq!(rx_dc_calibration_correction(24, 2, 3), 3);
    assert_eq!(rx_dc_calibration_correction(-24, 2, 3), -3);
    assert_eq!(
        shared_mixer_dgain_transaction(8),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xb8)
    );
    assert_eq!(
        shared_mixer_dgain_transaction(9),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xbc)
    );
    assert_eq!(
        shared_mixer_dgain_transaction(10),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xbf)
    );
}

/// The Wi-Fi bank's baseband search above its second gain moves each code
/// at most five a round; at its first two gains, the whole correction.
#[test]
fn the_wifi_bank_s_baseband_correction_is_saturated_above_its_second_gain() {
    let step = |gain_index: u8| {
        let request = PhyRxDcCalibrationRequest {
            bank: PhyRxGainDcBank::Wifi,
            stage: PhyRxDcCalibrationStage::Baseband,
            control: 0x800,
            initial: [0x100; 2],
            gain_index,
            rx_saturation: crate::rx::saturation::RxSaturation::Clear,
        };
        let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
        let low = crate::calibration::estimator::PhyDcIqEstimate {
            i: 0,
            q: 0,
            power: 1,
        };
        assert!(
            policy
                .accept(request, 0, 3, super::DcLevel::Low, low, 0)
                .is_none()
        );
        let high = crate::calibration::estimator::PhyDcIqEstimate {
            i: 4_000,
            q: -4_000,
            power: 1,
        };
        assert!(
            policy
                .accept(request, 0, 3, super::DcLevel::High, high, 0)
                .is_none()
        );
        [
            0x100_i32 - i32::from(policy.current[0]),
            0x100_i32 - i32::from(policy.current[1]),
        ]
    };
    assert_eq!(step(3), [5, -5]);
    let whole = step(1);
    assert!(whole[0] > 5 && whole[1] < -5, "{whole:?}");
}
