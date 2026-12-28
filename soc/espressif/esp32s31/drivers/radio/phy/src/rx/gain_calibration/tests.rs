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
            correction: Correction::Saturated,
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
                    policy.accept(
                        request,
                        0,
                        3,
                        super::DcLevel::Low,
                        crate::rx::dc_offset::PhyRxDcLeast {
                            i: 0,
                            q: 0,
                            power: LeastPower::Of(WholeDb::new(1))
                        },
                        0
                    ) == super::Round::LowKept
                );
            }
            let result = policy.accept(
                request,
                0,
                3,
                super::DcLevel::High,
                crate::rx::dc_offset::PhyRxDcLeast {
                    i: 64,
                    q: -64,
                    power: LeastPower::Of(WholeDb::new(1)),
                },
                0,
            );
            if index + 1 < iterations {
                assert_eq!(result, super::Round::Again);
            } else {
                let super::Round::Complete(result) = result else {
                    panic!("finite calibration: {result:?}");
                };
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
        shared_mixer_dgain_transaction(oer_portable_values_bounded::Index::constant::<8>()),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xb8)
    );
    assert_eq!(
        shared_mixer_dgain_transaction(oer_portable_values_bounded::Index::constant::<9>()),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xbc)
    );
    assert_eq!(
        shared_mixer_dgain_transaction(oer_portable_values_bounded::Index::constant::<10>()),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0xbf)
    );
}

/// A saturated baseband search moves each code at most five a round; a
/// whole one, the whole correction.
#[test]
fn a_saturated_baseband_correction_moves_each_code_at_most_five() {
    let step = |correction: Correction| {
        let request = PhyRxDcCalibrationRequest {
            bank: PhyRxGainDcBank::Wifi,
            stage: PhyRxDcCalibrationStage::Baseband,
            control: 0x800,
            initial: [0x100; 2],
            correction,
            rx_saturation: crate::rx::saturation::RxSaturation::Clear,
        };
        let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
        let low = crate::rx::dc_offset::PhyRxDcLeast {
            i: 0,
            q: 0,
            power: LeastPower::Of(WholeDb::new(1)),
        };
        assert!(policy.accept(request, 0, 3, super::DcLevel::Low, low, 0) == super::Round::LowKept);
        let high = crate::rx::dc_offset::PhyRxDcLeast {
            i: 4_000,
            q: -4_000,
            power: LeastPower::Of(WholeDb::new(1)),
        };
        assert!(policy.accept(request, 0, 3, super::DcLevel::High, high, 0) == super::Round::Again);
        [
            0x100_i32 - i32::from(policy.current[0]),
            0x100_i32 - i32::from(policy.current[1]),
        ]
    };
    assert_eq!(step(Correction::Saturated), [5, -5]);
    let whole = step(Correction::Whole);
    assert!(whole[0] > 5 && whole[1] < -5, "{whole:?}");
}
