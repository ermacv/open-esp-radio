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
            shared_radio: false,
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
                            false,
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
                true,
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
                assert!(!result.converged);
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
