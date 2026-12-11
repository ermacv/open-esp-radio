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
use oer_chips_esp32s31_hal::types::FrequencyRegisterMode;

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
        frequency_register_mode: FrequencyRegisterMode::ParameterOverride,
        frequency_table_initialized: false,
        crystal_selector: 1,
        middle_xtal_duty: 0x1b,
        outer_xtal_duty: 0x24,
        front_end_parameter_bit: true,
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
    let snapshot = PhyRfInitParameterSnapshot::new(filter_parameters, 6);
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
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::ApplyRcCalibration(0x2d)),
        Err(PhyColdLoweringError::UnsupportedAction)
    );
    let parameters = XtalDutyCalibrationParameters {
        restore_duty: 0x2c,
        rf_frequency_offset_base: 0x31,
        pbus_rx_path_value: 0x42,
    };
    assert_eq!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::XtalDuty(parameters)),
        Ok(PhyColdExternalBinding::CrystalDuty(parameters))
    );
    assert_eq!(
        PhyColdExternalBinding::lower(PhyRfInitPrefixAction::CaptureFilterDcapParameters),
        Err(PhyColdLoweringError::UnsupportedAction)
    );
}
