use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;

use super::{
    FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
    PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome, PhyRfInitPrefixStep,
    PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError, RfpllChargePumpOutcome,
};
use crate::analog::crystal_duty::{
    XtalDutyCalibrationOutcome, XtalDutyCalibrationParameters, XtalDutyPassOutcome,
};
use crate::analog::frequency::{PhyChannelFrequencyInitOutcome, PhyFrequencyI2cOutcome};
use crate::analog::pbus::PhyPbusClearOutcome;
use crate::fault::PhyFault;
use oer_chips_esp32s31_hal::radio::phy::i2c::PhyAdcRate;

/// The channel frequency's calibration as a completion gives it: the
/// three runs locked at one capacitor, the table published from it.
const CALIBRATION: crate::analog::frequency::PhyChannelFrequencyCalibrationOutcome = {
    const POINT: crate::analog::rfpll::RfpllFrequencyOutcome =
        crate::analog::rfpll::RfpllFrequencyOutcome {
            lock_observed: true,
            initial_cap: 0x100,
            final_cap: 0x100,
            accepted_cap_samples: 1,
        };
    crate::analog::frequency::PhyChannelFrequencyCalibrationOutcome {
        nominal: POINT,
        low: POINT,
        high: POINT,
        table: crate::analog::frequency::PhyFrequencyTableOutcome {
            entries_written: 85,
            low_frequency_cap: 0x100,
            high_frequency_cap: 0x100,
        },
    }
};

fn drive_channel_frequency(transition: &mut PhyRfInitPrefixTransition) {
    let PhyRfInitPrefixAction::ChannelFrequency(_) = transition.action() else {
        panic!("expected the channel frequency's initialization");
    };
    transition
        .advance(PhyRfInitPrefixCompletion::ChannelFrequency(Ok(
            PhyChannelFrequencyInitOutcome {
                calibration: CALIBRATION,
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
    let rc = crate::analog::i2c::RcCalibration::of(0x2d);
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
    // The RC calibration follows its settings at once: no build carries a
    // calibration into a registration.
    for (action, completion) in [
        (
            PhyRfInitPrefixAction::RcCalibration,
            PhyRfInitPrefixCompletion::RcCalibration(Ok(rc)),
        ),
        (
            PhyRfInitPrefixAction::FilterDcap(rc.filter_dcap()),
            PhyRfInitPrefixCompletion::FilterDcap(Ok(())),
        ),
        (
            PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Parameter18e),
            PhyRfInitPrefixCompletion::Read(Ok(0x55)),
        ),
        (
            PhyRfInitPrefixAction::I2cInit1(PhyRfInitParameterSnapshot::new(rc, 0x55)),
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
    let final_parameter = PhyRfInitParameterSnapshot::new(rc, 0xaa);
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
    // The crystal duty is one action, its first pass restoring the initial
    // middle duty 0, and its outcome goes on with the prefix.
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationParameters { restore_duty: 0 })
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
    // The channel frequency's request carries the passes' two bests.
    assert_eq!(
        transition.action(),
        PhyRfInitPrefixAction::ChannelFrequency(
            crate::analog::frequency::PhyChannelFrequencyInitRequest {
                middle_xtal_duty: 0x35,
                outer_xtal_duty: 0x36,
            }
        )
    );
    drive_channel_frequency(&mut transition);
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
    assert_eq!(channel_frequency.calibration, CALIBRATION);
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
    let parameters = XtalDutyCalibrationParameters { restore_duty: 0 };
    transition.step = PhyRfInitPrefixStep::XtalDuty {
        parameter: PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::with_filter_dcap(FilterDcapParameters::new(
                0x12, 0x34, 0x3a, 0x56, 0x87,
            )),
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
        transition.advance(PhyRfInitPrefixCompletion::DelayElapsed),
        Err(PhyRfInitPrefixTransitionError::AlreadyComplete)
    );
}

/// `phy_rc_cal`'s five codes of a result, written out from its formula:
/// at 0 (base 56), at 45 (base 101) and above 45, bounded to 50 (base 106).
#[test]
fn the_rc_calibration_derives_its_five_codes_from_the_vendor_s_formula() {
    for (result, codes) in [
        (0, [14, 3, 4, 3, 5]),
        (45, [33, 12, 14, 11, 16]),
        (46, [35, 13, 15, 12, 18]),
        (u8::MAX, [35, 13, 15, 12, 18]),
    ] {
        let rc = crate::analog::i2c::RcCalibration::of(result);
        assert_eq!(rc.result(), result);
        assert_eq!(rc.filter_dcap().codes(), codes, "{result}");
    }
}
