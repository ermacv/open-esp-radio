//! Today's machines' own tests, kept while the comparisons read them.

use super::*;
use crate::analog::i2c::analog_i2c;

#[test]
fn rc_calibration_plan_has_only_explicit_async_edges() {
    let mut transition = RcCalibrationTransition::new();
    for _ in 0..4 {
        assert!(matches!(
            transition.action(),
            RcCalibrationAction::WriteMasked { .. }
        ));
        transition.advance(RcCalibrationCompletion::Write).unwrap();
    }
    assert_eq!(transition.action(), RcCalibrationAction::DelayMicros(100));
    assert_eq!(
        transition.advance(RcCalibrationCompletion::Write),
        Err(RcCalibrationTransitionError::WrongCompletion)
    );
    transition.advance(RcCalibrationCompletion::Delay).unwrap();
    assert!(matches!(
        transition.action(),
        RcCalibrationAction::ReadMasked {
            field: analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT,
        }
    ));
    transition
        .advance(RcCalibrationCompletion::Read(0x2d))
        .unwrap();
    transition.advance(RcCalibrationCompletion::Write).unwrap();
    transition.advance(RcCalibrationCompletion::Write).unwrap();
    assert_eq!(transition.action(), RcCalibrationAction::ApplyResult(0x2d));
    transition
        .advance(RcCalibrationCompletion::Applied)
        .unwrap();
    assert_eq!(transition.action(), RcCalibrationAction::Complete);
    assert_eq!(
        transition.advance(RcCalibrationCompletion::Applied),
        Err(RcCalibrationTransitionError::AlreadyComplete)
    );
}

#[test]
fn filter_dcap_exposes_one_semantic_operation() {
    let parameter = FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87);
    let mut transition = FilterDcapTransition::new(parameter);
    assert_eq!(transition.action(), FilterDcapAction::Configure(parameter));
    transition
        .advance(FilterDcapCompletion::Configured)
        .unwrap();
    assert_eq!(transition.action(), FilterDcapAction::Complete);
    assert_eq!(
        transition.advance(FilterDcapCompletion::Configured),
        Err(FilterDcapTransitionError::AlreadyComplete)
    );
}

#[test]
fn i2c_init1_exposes_one_semantic_operation() {
    let filter = FilterDcapParameters::new(1, 2, 3, 0xfe, 5);
    let parameter = PhyRfInitParameterSnapshot::new(filter, 0x55);
    let mut transition = I2cInit1Transition::new(parameter);
    assert_eq!(transition.action(), I2cInit1Action::Configure(parameter));
    transition.advance(I2cInit1Completion::Configured).unwrap();
    assert_eq!(transition.action(), I2cInit1Action::Complete);
    assert_eq!(
        transition.advance(I2cInit1Completion::Configured),
        Err(I2cInit1TransitionError::AlreadyComplete)
    );
    assert_eq!(parameter.parameter_18e(), 0x55);
    assert_eq!(parameter.filter_dcap(), filter);
}

fn complete_rfpll_initial_writes(transition: &mut RfpllChargePumpTransition) {
    for (field, value) in [
        (
            analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_ENABLE,
            0,
        ),
        (
            analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_PULSE,
            0,
        ),
        (
            analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_PULSE,
            1,
        ),
    ] {
        assert_eq!(
            transition.action(),
            RfpllChargePumpAction::WriteMasked {
                value: field.place(value).unwrap()
            }
        );
        transition
            .advance(RfpllChargePumpCompletion::Write)
            .unwrap();
    }
}

#[test]
fn rfpll_charge_pump_lock_path_uses_async_delay_and_owned_result() {
    let mut transition = RfpllChargePumpTransition::new();
    complete_rfpll_initial_writes(&mut transition);
    assert_eq!(transition.action(), RfpllChargePumpAction::DelayMicros(20));
    transition
        .advance(RfpllChargePumpCompletion::Delay)
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::ReadMasked {
            field: analog_i2c::rfpll::charge_pump_lock_status::CHARGE_PUMP_LOCK_STATUS,
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::ReadMasked(1))
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::ReadMasked {
            field: analog_i2c::rfpll::charge_pump_lock_status::CHARGE_PUMP_RESULT,
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::ReadMasked(12))
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::WriteMasked {
            value:
                analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_ENABLE
                    .place(1)
                    .unwrap(),
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::Write)
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::WriteMasked {
            value: placed!(
                analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE,
                23
            ),
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::Write)
        .unwrap();
    let final_address =
        analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE.address();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::ReadByte {
            address: final_address,
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::ReadByte {
            address: final_address,
            value: 0xaa,
        })
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::Complete(RfpllChargePumpOutcome {
            parameter_18e: 0xaa,
            lock_observed: true,
        })
    );
}

#[test]
fn rfpll_charge_pump_final_miss_is_data_not_a_blocking_print() {
    let mut transition = RfpllChargePumpTransition::new();
    complete_rfpll_initial_writes(&mut transition);
    for attempt in 0..100 {
        assert_eq!(transition.action(), RfpllChargePumpAction::DelayMicros(20));
        transition
            .advance(RfpllChargePumpCompletion::Delay)
            .unwrap();
        transition
            .advance(RfpllChargePumpCompletion::ReadMasked(0))
            .unwrap();
        if attempt != 99 {
            assert_eq!(transition.action(), RfpllChargePumpAction::DelayMicros(20));
        }
    }
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::ReadMasked {
            field: analog_i2c::rfpll::charge_pump_lock_status::CHARGE_PUMP_RESULT,
        }
    );
    transition
        .advance(RfpllChargePumpCompletion::ReadMasked(31))
        .unwrap();
    transition
        .advance(RfpllChargePumpCompletion::Write)
        .unwrap();
    transition
        .advance(RfpllChargePumpCompletion::Write)
        .unwrap();
    let final_address =
        analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE.address();
    transition
        .advance(RfpllChargePumpCompletion::ReadByte {
            address: final_address,
            value: 0xbb,
        })
        .unwrap();
    assert_eq!(
        transition.action(),
        RfpllChargePumpAction::Complete(RfpllChargePumpOutcome {
            parameter_18e: 0xbb,
            lock_observed: false,
        })
    );
}

#[test]
fn open_i2c_xpd_delayed_path_requires_explicit_async_completions() {
    let mut transition = OpenI2cXpdTransition::new(true);
    assert_eq!(transition.action(), OpenI2cXpdAction::ConfigurePreDelay);
    assert_eq!(
        transition.advance(OpenI2cXpdCompletion::DelayElapsed),
        Err(OpenI2cXpdTransitionError::WrongCompletion)
    );
    transition
        .advance(OpenI2cXpdCompletion::PreDelayConfigured)
        .unwrap();
    assert_eq!(transition.action(), OpenI2cXpdAction::DelayMicros(100));
    transition
        .advance(OpenI2cXpdCompletion::DelayElapsed)
        .unwrap();
    assert_eq!(
        transition.action(),
        OpenI2cXpdAction::ConfigurePowerAndPulse
    );
    transition
        .advance(OpenI2cXpdCompletion::PowerAndPulseConfigured {
            started_at_cycle: 0x1234_5678,
        })
        .unwrap();
    assert_eq!(
        transition.action(),
        OpenI2cXpdAction::CheckSdmDeadline {
            started_at_cycle: 0x1234_5678,
            maximum_cycles: 9_999
        }
    );
}

#[test]
fn open_i2c_xpd_samples_only_after_deadline_and_i2c_edges() {
    let mut transition = OpenI2cXpdTransition::new(false);
    transition
        .advance(OpenI2cXpdCompletion::PowerAndPulseConfigured {
            started_at_cycle: 0xffff_ff00,
        })
        .unwrap();
    transition
        .advance(OpenI2cXpdCompletion::DeadlineObserved { expired: false })
        .unwrap();
    assert_eq!(
        transition.action(),
        OpenI2cXpdAction::ReadSdmSample {
            address: analog_i2c::sdm::update_enable::UPDATE_ENABLE.address()
        }
    );

    transition
        .advance(OpenI2cXpdCompletion::SdmSample(0x42))
        .unwrap();
    assert_eq!(transition.samples(), 1);
    assert!(matches!(
        transition.action(),
        OpenI2cXpdAction::CheckSdmDeadline {
            started_at_cycle: 0xffff_ff00,
            ..
        }
    ));

    transition
        .advance(OpenI2cXpdCompletion::DeadlineObserved { expired: false })
        .unwrap();
    transition
        .advance(OpenI2cXpdCompletion::SdmSample(0x5b))
        .unwrap();
    assert_eq!(
        transition.action(),
        OpenI2cXpdAction::Complete(OpenI2cXpdOutcome::Stable)
    );
    assert_eq!(transition.samples(), 2);
    assert_eq!(
        transition.advance(OpenI2cXpdCompletion::SdmSample(0x5b)),
        Err(OpenI2cXpdTransitionError::AlreadyComplete)
    );
}

#[test]
fn open_i2c_xpd_deadline_is_a_terminal_outcome() {
    let mut transition = OpenI2cXpdTransition::new(false);
    transition
        .advance(OpenI2cXpdCompletion::PowerAndPulseConfigured {
            started_at_cycle: 7,
        })
        .unwrap();
    transition
        .advance(OpenI2cXpdCompletion::DeadlineObserved { expired: true })
        .unwrap();
    assert_eq!(
        transition.action(),
        OpenI2cXpdAction::Complete(OpenI2cXpdOutcome::TimedOut)
    );
    assert_eq!(transition.samples(), 0);
}
