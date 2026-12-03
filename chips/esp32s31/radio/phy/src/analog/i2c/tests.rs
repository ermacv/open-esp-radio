use oer_chips_esp32s31_hal::types::FrequencyRegisterMode;
use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;

use super::{
    FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
    PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome, PhyRfInitPrefixStep,
    PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError, RfpllChargePumpOutcome,
};
use crate::analog::crystal_duty::{
    XtalDutyCalibrationOutcome, XtalDutyCalibrationParameters, XtalDutyPassOutcome,
};
use crate::analog::frequency::{
    PhyChannelFrequencyInitControl, PhyChannelFrequencyInitOutcome, PhyFrequencyI2cOutcome,
};
use crate::analog::pbus::PhyPbusClearOutcome;
use crate::fault::PhyFault;
use oer_chips_esp32s31_hal::radio::phy::i2c::PhyAdcRate;

fn drive_warm_channel_frequency(transition: &mut PhyRfInitPrefixTransition) {
    // A built table: the initialization publishes alone, as one action.
    let PhyRfInitPrefixAction::ChannelFrequency(request) = transition.action() else {
        panic!("expected the channel frequency's initialization");
    };
    assert!(request.frequency_table_initialized);
    transition
        .advance(PhyRfInitPrefixCompletion::ChannelFrequency(Ok(
            PhyChannelFrequencyInitOutcome {
                table_was_initialized: true,
                table_is_initialized: true,
                calibration: None,
                i2c: PhyFrequencyI2cOutcome {
                    rfpll_register_0b: 0x5a,
                    sdm_register_0: 0x8f,
                    front_end_register_3: 0x10,
                    number_addresses:
                        oer_chips_esp32s31_hal::radio::phy::frequency::PhyFrequencyI2cNumberAddresses::new(
                            [0; 11],
                        )
                        .expect("five-bit addresses"),
                },
            },
        )))
        .unwrap();
    assert!(matches!(
        transition.action(),
        PhyRfInitPrefixAction::Complete(_)
    ));
}

#[test]
fn rf_init_prefix_emits_each_procedure_once_in_vendor_order() {
    use crate::analog::i2c::{PhyRfInitPrefixRead, SdmStability};
    use oer_chips_esp32s31_hal::radio::phy::i2c::PhyI2cConfigurationOperation as Operation;

    let mut transition = PhyRfInitPrefixTransition::new();
    let filter = FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87);
    let steps: [(PhyRfInitPrefixAction, PhyRfInitPrefixCompletion); 13] = [
        (
            PhyRfInitPrefixAction::ConfigureFeBbClock,
            PhyRfInitPrefixCompletion::FeBbClockConfigured,
        ),
        (
            PhyRfInitPrefixAction::ConfigureBbpllCalibration {
                calibration: PhyBbpllCalibration::Enabled,
            },
            PhyRfInitPrefixCompletion::BbpllCalibrationConfigured,
        ),
        (
            PhyRfInitPrefixAction::I2cConfiguration(Operation::BiasRegisters),
            PhyRfInitPrefixCompletion::I2cConfigured(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::OpenI2cXpd,
            PhyRfInitPrefixCompletion::OpenI2cXpd(Ok(SdmStability::NotSeen)),
        ),
        (
            PhyRfInitPrefixAction::DelayMicros(10),
            PhyRfInitPrefixCompletion::DelayElapsed,
        ),
        (
            PhyRfInitPrefixAction::PbusClear,
            PhyRfInitPrefixCompletion::PbusClear(PhyPbusClearOutcome::Cleared),
        ),
        (
            PhyRfInitPrefixAction::ConfigureI2cClockSelection,
            PhyRfInitPrefixCompletion::I2cClockSelectionConfigured,
        ),
        (
            PhyRfInitPrefixAction::I2cConfiguration(Operation::EnableBbpllCalibration),
            PhyRfInitPrefixCompletion::I2cConfigured(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::AdcRate(PhyAdcRate::High),
            PhyRfInitPrefixCompletion::AdcRate(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::ConfigureI2cMasterRegisters,
            PhyRfInitPrefixCompletion::I2cMasterRegistersConfigured,
        ),
        (
            PhyRfInitPrefixAction::ConfigurePowerDetectorRegisters,
            PhyRfInitPrefixCompletion::PowerDetectorRegistersConfigured,
        ),
        (
            PhyRfInitPrefixAction::ConfigureFrontEndRegisters,
            PhyRfInitPrefixCompletion::FrontEndRegistersConfigured,
        ),
        (
            PhyRfInitPrefixAction::ConfigureTemperatureSensorRead,
            PhyRfInitPrefixCompletion::TemperatureSensorReadConfigured,
        ),
    ];
    for (action, completion) in steps {
        assert_eq!(transition.action(), action);
        transition.advance(completion).unwrap();
    }
    assert_eq!(
        transition.advance(PhyRfInitPrefixCompletion::BbpllCalibrationConfigured),
        Err(PhyRfInitPrefixTransitionError::WrongCompletion)
    );
    for (action, completion) in [
        (
            PhyRfInitPrefixAction::ConfigureTxPowerControlBackground,
            PhyRfInitPrefixCompletion::TxPowerControlBackgroundConfigured,
        ),
        (
            PhyRfInitPrefixAction::I2cConfiguration(Operation::RcCalibrationSettings),
            PhyRfInitPrefixCompletion::I2cConfigured(Ok(())),
        ),
    ] {
        assert_eq!(transition.action(), action);
        transition.advance(completion).unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::InspectRcCalibrationState
    );

    let mut already_calibrated = transition;
    already_calibrated
        .advance(PhyRfInitPrefixCompletion::RcCalibrationStateInspected {
            already_complete: true,
        })
        .unwrap();
    assert_eq!(
        already_calibrated.action(),
        PhyRfInitPrefixAction::CaptureFilterDcapParameters
    );

    transition
        .advance(PhyRfInitPrefixCompletion::RcCalibrationStateInspected {
            already_complete: false,
        })
        .unwrap();
    for (action, completion) in [
        (
            PhyRfInitPrefixAction::RcCalibration,
            PhyRfInitPrefixCompletion::RcCalibration(Ok(0x2d)),
        ),
        (
            PhyRfInitPrefixAction::ApplyRcCalibration(0x2d),
            PhyRfInitPrefixCompletion::RcCalibrationApplied,
        ),
        (
            PhyRfInitPrefixAction::CaptureFilterDcapParameters,
            PhyRfInitPrefixCompletion::FilterDcapParametersCaptured(filter),
        ),
        (
            PhyRfInitPrefixAction::FilterDcap(filter),
            PhyRfInitPrefixCompletion::FilterDcap(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Parameter18e),
            PhyRfInitPrefixCompletion::Read(Ok(0x55)),
        ),
        (
            PhyRfInitPrefixAction::I2cInit1(PhyRfInitParameterSnapshot::new(filter, 0x55)),
            PhyRfInitPrefixCompletion::I2cInit1(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::RfpllChargePump,
            PhyRfInitPrefixCompletion::RfpllChargePump(Ok(RfpllChargePumpOutcome {
                parameter_18e: 0xaa,
                lock_observed: true,
            })),
        ),
    ] {
        assert_eq!(transition.action(), action);
        transition.advance(completion).unwrap();
    }
    let final_parameter = PhyRfInitParameterSnapshot::new(filter, 0xaa);
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::ConfigureI2cMasterCommandMemory {
            parameter: final_parameter,
        }
    );
    transition
        .advance(PhyRfInitPrefixCompletion::I2cMasterCommandMemoryConfigured)
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Sar2InitialCode)
    );
    let mut already_initialized = transition;
    already_initialized
        .advance(PhyRfInitPrefixCompletion::Read(Ok(1)))
        .unwrap();
    assert_eq!(
        already_initialized.action(),
        PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate
    );
    transition
        .advance(PhyRfInitPrefixCompletion::Read(Ok(0)))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::I2cConfiguration(Operation::Sar2Initialization)
    );
    transition
        .advance(PhyRfInitPrefixCompletion::I2cConfigured(Ok(())))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate
    );
    transition
        .advance(PhyRfInitPrefixCompletion::FrontEndRegisterUpdateConfigured)
        .unwrap();
    // The crystal duty is one action with the captured parameters, and
    // its outcome goes on with the prefix.
    let parameters = XtalDutyCalibrationParameters {
        restore_duty: 0,
        rf_frequency_offset_base: 0x31,
        pbus_rx_path_value: 0x42,
    };
    transition
        .advance(PhyRfInitPrefixCompletion::XtalDutyParametersCaptured(
            parameters,
        ))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::XtalDuty(parameters)
    );
    let xtal_duty = XtalDutyCalibrationOutcome {
        initial_duty: 0x2a,
        low_frequency: XtalDutyPassOutcome {
            frequency_code: 0x988,
            best_candidate: 0x35,
            best_filtered_power: 0x4b * 0x4b,
        },
        high_frequency: XtalDutyPassOutcome {
            frequency_code: 0x9b0,
            best_candidate: 0x36,
            best_filtered_power: 0x4c * 0x4c,
        },
    };
    transition
        .advance(PhyRfInitPrefixCompletion::XtalDuty(Ok(xtal_duty)))
        .unwrap();

    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::CaptureChannelFrequencyControl
    );
    transition
        .advance(PhyRfInitPrefixCompletion::ChannelFrequencyControlCaptured(
            PhyChannelFrequencyInitControl {
                frequency_register_mode: FrequencyRegisterMode::Default,
                frequency_table_initialized: true,
                front_end_parameter_bit: false,
            },
        ))
        .unwrap();
    drive_warm_channel_frequency(&mut transition);
    let PhyRfInitPrefixAction::Complete(PhyRfInitPrefixOutcome::ChannelFrequencyInitialized {
        parameter,
        rfpll_lock_observed,
        sar2_reinitialized,
        xtal_duty: completed_xtal_duty,
        channel_frequency,
    }) = transition.action()
    else {
        panic!("RF init did not complete channel-frequency initialization");
    };
    assert_eq!(parameter, final_parameter);
    assert!(rfpll_lock_observed);
    assert!(sar2_reinitialized);
    assert_eq!(completed_xtal_duty, xtal_duty);
    assert!(channel_frequency.table_was_initialized);
    assert!(channel_frequency.table_is_initialized);
    assert_eq!(channel_frequency.calibration, None);
}

/// A procedure's fault ends the prefix at once, whichever procedure it
/// is; nothing after it is emitted.
#[test]
fn rf_init_prefix_ends_at_a_procedures_fault() {
    let fault = PhyFault::AnalogBus;
    let mut transition = PhyRfInitPrefixTransition::new();
    transition
        .advance(PhyRfInitPrefixCompletion::FeBbClockConfigured)
        .unwrap();
    transition
        .advance(PhyRfInitPrefixCompletion::BbpllCalibrationConfigured)
        .unwrap();
    let mut opened = transition;
    transition
        .advance(PhyRfInitPrefixCompletion::I2cConfigured(Err(fault)))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault))
    );
    assert_eq!(
        transition.advance(PhyRfInitPrefixCompletion::OpenI2cXpd(Err(fault))),
        Err(PhyRfInitPrefixTransitionError::AlreadyComplete)
    );
    opened
        .advance(PhyRfInitPrefixCompletion::I2cConfigured(Ok(())))
        .unwrap();
    opened
        .advance(PhyRfInitPrefixCompletion::OpenI2cXpd(Err(fault)))
        .unwrap();
    assert_eq!(
        opened.action(),
        PhyRfInitPrefixAction::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault))
    );
}

/// The crystal duty's fault ends the prefix as any procedure's does: the
/// channel frequency is not emitted.
#[test]
fn rf_init_prefix_ends_at_the_crystal_duty_s_fault() {
    let fault = PhyFault::EstimatorReady;
    let mut transition = PhyRfInitPrefixTransition::new();
    let parameters = XtalDutyCalibrationParameters {
        restore_duty: 0,
        rf_frequency_offset_base: 0x31,
        pbus_rx_path_value: 0x42,
    };
    transition.step = PhyRfInitPrefixStep::XtalDuty {
        xtal_parameters: parameters,
        parameter: PhyRfInitParameterSnapshot::new(
            FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87),
            0xaa,
        ),
        rfpll_lock_observed: true,
        sar2_reinitialized: true,
    };
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::XtalDuty(parameters)
    );
    transition
        .advance(PhyRfInitPrefixCompletion::XtalDuty(Err(fault)))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault))
    );
    assert_eq!(
        transition.advance(PhyRfInitPrefixCompletion::ChannelFrequencyControlCaptured(
            PhyChannelFrequencyInitControl {
                frequency_register_mode: FrequencyRegisterMode::Default,
                frequency_table_initialized: true,
                front_end_parameter_bit: false,
            },
        )),
        Err(PhyRfInitPrefixTransitionError::AlreadyComplete)
    );
}
