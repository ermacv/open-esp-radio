use super::{
    PhyColdExternalBinding, PhyColdI2cAction, PhyColdI2cError, PhyColdI2cObservation,
    PhyColdI2cOutcome, PhyColdI2cRequest, PhyColdI2cTransaction, PhyColdLoweringError,
    PhyColdMmioBinding, PhyColdTimerBinding,
};
use crate::analog::crystal_duty::XtalDutyCalibrationParameters;
use crate::analog::i2c::{
    FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
    PhyRfInitPrefixCompletion, PhyRfInitPrefixRead, analog_i2c,
};
use crate::serial::PhyI2cError;

#[test]
fn an_unrouted_address_is_reported_without_turning_into_a_pending_edge() {
    let address = analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS;
    let mut read = PhyColdI2cTransaction::new(PhyColdI2cRequest::read_byte(address));
    read.read_started().unwrap();
    assert_eq!(
        read.observe_read_result(Err(PhyI2cError::UnroutedAddress)),
        Err(PhyColdI2cError::UnroutedAddress)
    );
    let mut write = PhyColdI2cTransaction::new(PhyColdI2cRequest::write_byte(address, 0));
    write.write_started().unwrap();
    assert_eq!(
        write.observe_write_result(Err(PhyI2cError::UnroutedAddress)),
        Err(PhyColdI2cError::UnroutedAddress)
    );
}
#[test]
fn busy_observation_preserves_await_state_without_self_progress() {
    let address = analog_i2c::rfpll::capacitor_low::ADDRESS;
    let mut transaction = PhyColdI2cTransaction::new(PhyColdI2cRequest::read_byte(address));
    assert_eq!(
        transaction.action(),
        PhyColdI2cAction::StartRead { address }
    );
    transaction.read_started().unwrap();
    let awaiting = PhyColdI2cAction::AwaitReadCompletionEdge { address };
    assert_eq!(transaction.action(), awaiting);

    assert_eq!(
        transaction.observe_read_result(Err(PhyI2cError::Busy)),
        Ok(PhyColdI2cObservation::StillPending)
    );
    assert_eq!(transaction.action(), awaiting);

    assert_eq!(
        transaction.observe_read_result(Ok(0xa5)),
        Ok(PhyColdI2cObservation::EdgeConsumed)
    );
    assert_eq!(
        transaction.action(),
        PhyColdI2cAction::Complete(PhyColdI2cOutcome::Read {
            address,
            value: 0xa5,
        })
    );
}

#[test]
fn masked_write_needs_two_distinct_external_edges() {
    let field = crate::analog::i2c::analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE;
    let address = field.address();
    let request = PhyColdI2cRequest::write_field(field.place(1).unwrap());
    let mut transaction = PhyColdI2cTransaction::new(request);

    transaction.read_started().unwrap();
    transaction.observe_read_result(Ok(0xc3)).unwrap();
    assert_eq!(
        transaction.action(),
        PhyColdI2cAction::StartWrite {
            address,
            value: 0xc3,
        }
    );

    transaction.write_started().unwrap();
    assert_eq!(
        transaction.observe_write_result(Err(PhyI2cError::Busy)),
        Ok(PhyColdI2cObservation::StillPending)
    );
    assert_eq!(
        transaction.action(),
        PhyColdI2cAction::AwaitWriteCompletionEdge { address }
    );
    transaction.observe_write_result(Ok(())).unwrap();
    assert_eq!(
        transaction.action(),
        PhyColdI2cAction::Complete(PhyColdI2cOutcome::Written { address })
    );
}

#[test]
fn finite_mmio_binding_preserves_dynamic_frequency_identity() {
    // The channel frequency's initialization is one whole action: it lowers
    // to its procedure, never to a register binding.
    let request = crate::analog::frequency::PhyChannelFrequencyInitRequest {
        middle_xtal_duty: 0x1b,
        outer_xtal_duty: 0x24,
    };
    let outer_action = PhyRfInitPrefixAction::ChannelFrequency(request);
    assert!(matches!(
        PhyColdExternalBinding::lower(outer_action),
        Ok(PhyColdExternalBinding::ChannelFrequencyInit(lowered)) if lowered == request
    ));
    assert_eq!(
        PhyColdMmioBinding::new(outer_action).map(|_| ()),
        Err(PhyColdLoweringError::UnsupportedAction)
    );

    assert_eq!(
        PhyColdMmioBinding::new(PhyRfInitPrefixAction::DelayMicros(10)),
        Err(PhyColdLoweringError::UnsupportedAction)
    );
}

#[test]
fn timer_binding_consumes_one_exact_delay_edge() {
    let outer_action = PhyRfInitPrefixAction::DelayMicros(10);
    let binding = PhyColdTimerBinding::new(outer_action).unwrap();
    assert_eq!(binding.outer_action(), outer_action);
    assert_eq!(binding.micros(), 10);
    assert_eq!(
        binding.into_elapsed_completion(),
        Ok(PhyRfInitPrefixCompletion::DelayElapsed)
    );

    assert_eq!(
        PhyColdTimerBinding::new(PhyRfInitPrefixAction::ConfigureFeBbClock),
        Err(PhyColdLoweringError::UnsupportedAction)
    );
}

#[test]
fn the_clear_is_lowered_whole_and_no_force_test_binding_takes_it() {
    assert_eq!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::PbusClear),
        Ok(PhyColdExternalBinding::PbusClear)
    );
}

#[test]
fn external_lowering_has_no_vendor_or_synchronous_fallback_variant() {
    assert!(matches!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::DelayMicros(10)),
        Ok(PhyColdExternalBinding::Timer(_))
    ));
    assert!(matches!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::ConfigureFrontEndRegisters),
        Ok(PhyColdExternalBinding::Mmio(_))
    ));
    use oer_chips_esp32s31_hal::radio::phy::i2c::{
        PhyAdcRate, PhyI2cConfigurationOperation as Operation,
    };
    // Each procedure of the prefix is lowered whole, to the one binding that
    // names it.
    let filter_parameters = FilterDcapParameters::new(1, 2, 3, 4, 5);
    let snapshot = PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(filter_parameters),
        6,
    );
    for (action, binding) in [
        (
            PhyRfInitPrefixAction::I2cConfiguration(Operation::BiasRegisters),
            PhyColdExternalBinding::I2cConfiguration(Operation::BiasRegisters),
        ),
        (
            PhyRfInitPrefixAction::I2cConfiguration(Operation::Sar2Initialization),
            PhyColdExternalBinding::I2cConfiguration(Operation::Sar2Initialization),
        ),
        (
            PhyRfInitPrefixAction::OpenI2cXpd,
            PhyColdExternalBinding::OpenI2cXpd,
        ),
        (
            PhyRfInitPrefixAction::AdcRate(PhyAdcRate::High),
            PhyColdExternalBinding::AdcRate(PhyAdcRate::High),
        ),
        (
            PhyRfInitPrefixAction::RcCalibration,
            PhyColdExternalBinding::RcCalibration,
        ),
        (
            PhyRfInitPrefixAction::FilterDcap(filter_parameters),
            PhyColdExternalBinding::FilterDcap(filter_parameters),
        ),
        (
            PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Parameter18e),
            PhyColdExternalBinding::Read(PhyRfInitPrefixRead::Parameter18e),
        ),
        (
            PhyRfInitPrefixAction::I2cInit1(snapshot),
            PhyColdExternalBinding::I2cInit1(snapshot),
        ),
        (
            PhyRfInitPrefixAction::RfpllChargePump,
            PhyColdExternalBinding::RfpllChargePump,
        ),
    ] {
        assert_eq!(PhyColdExternalBinding::lower(action), Ok(binding));
    }
    assert_eq!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::Complete(
            crate::analog::i2c::PhyRfInitPrefixOutcome::PbusForceTestTimedOut
        )),
        Err(PhyColdLoweringError::UnsupportedAction)
    );
    let parameters = XtalDutyCalibrationParameters { restore_duty: 0x2c };
    assert_eq!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::XtalDuty(parameters)),
        Ok(PhyColdExternalBinding::CrystalDuty(parameters))
    );
}

use super::{PhyColdLocalStep, PhyRfColdInit, PhyState};

/// A prefix that ended initialized: its parameters, the crystal duty's
/// initial duty and its two passes' bests.
fn initialized() -> (
    crate::analog::i2c::PhyRfInitPrefixOutcome,
    PhyRfInitParameterSnapshot,
) {
    use crate::analog::crystal_duty::{XtalDutyCalibrationOutcome, XtalDutyPassOutcome};
    let parameter =
        PhyRfInitParameterSnapshot::new(crate::analog::i2c::RcCalibration::of(45), 0x5a);
    let pass = |frequency_code, best_candidate| XtalDutyPassOutcome {
        frequency_code,
        best_candidate,
        best_filtered_power: 0,
    };
    let point = crate::analog::rfpll::RfpllFrequencyOutcome {
        lock_observed: true,
        initial_cap: 0x100,
        final_cap: 0x100,
        accepted_cap_samples: 1,
    };
    let outcome = crate::analog::i2c::PhyRfInitPrefixOutcome::ChannelFrequencyInitialized {
        parameter,
        rfpll_lock_observed: true,
        sar2_reinitialized: false,
        xtal_duty: XtalDutyCalibrationOutcome {
            initial_duty: 0x2a,
            low_frequency: pass(0x988, 0x35),
            high_frequency: pass(0x9b0, 0x36),
        },
        channel_frequency: crate::analog::frequency::PhyChannelFrequencyInitOutcome {
            calibration: crate::analog::frequency::PhyChannelFrequencyCalibrationOutcome {
                nominal: point,
                low: point,
                high: point,
                table: crate::analog::frequency::PhyFrequencyTableOutcome {
                    entries_written: 85,
                    low_frequency_cap: 0x100,
                    high_frequency_cap: 0x100,
                },
            },
            i2c: crate::analog::frequency::PhyFrequencyI2cOutcome {
                rfpll_register_0b: 0,
                sdm_register_0: 0,
                front_end_register_3: 0,
                number_addresses:
                    oer_chips_esp32s31_hal::radio::phy::frequency::PhyFrequencyI2cNumberAddresses::new(
                        [0; 11],
                    )
                    .expect("five-bit addresses"),
            },
        },
    };
    (outcome, parameter)
}

/// The cold transition's end writes its results whole into the state's
/// place: the parameters, then the initial duty, the low pass's and the
/// high pass's bests, in that order. A prefix that failed writes none.
#[test]
fn the_cold_end_writes_its_results_whole() {
    let (outcome, parameter) = initialized();
    let mut state = PhyState::default();
    let mut cold = PhyRfColdInit {
        transition: crate::analog::i2c::PhyRfInitPrefixTransition::ended(outcome),
    };
    assert_eq!(
        cold.step_local(&mut state),
        PhyColdLocalStep::Complete(outcome)
    );
    assert_eq!(state.rf_init_parameter_snapshot(), parameter);
    assert_eq!(
        state.calibration_snapshot().common.xtal_duty,
        [0x2a, 0x35, 0x36]
    );

    let failed = crate::analog::i2c::PhyRfInitPrefixOutcome::PbusForceTestTimedOut;
    let mut state = PhyState::default();
    let before = state.calibration_snapshot();
    let mut cold = PhyRfColdInit {
        transition: crate::analog::i2c::PhyRfInitPrefixTransition::ended(failed),
    };
    assert_eq!(
        cold.step_local(&mut state),
        PhyColdLocalStep::Complete(failed)
    );
    assert_eq!(state.calibration_snapshot(), before);
}
