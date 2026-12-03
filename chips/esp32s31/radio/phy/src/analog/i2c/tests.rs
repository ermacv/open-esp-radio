use oer_chips_esp32s31_hal::types::FrequencyRegisterMode;
use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;

use super::{
    FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
    PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome, PhyRfInitPrefixStep,
    PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError, RfpllChargePumpOutcome,
};
use crate::analog::frequency::{
    PhyChannelFrequencyInitControl, PhyChannelFrequencyInitOutcome, PhyFrequencyI2cOutcome,
};
use crate::calibration::cold::PhyColdExternalBinding;
use crate::calibration::estimator::{
    PhyDcIqAccumulatorSnapshot, PhyDcIqAction, PhyDcIqCompletion, PhyDcIqReadinessSnapshot,
};

use crate::analog::crystal_duty::{
    XtalDutyCalibrationAction, XtalDutyCalibrationCompletion, XtalDutyCalibrationOutcome,
    XtalDutyCalibrationParameters, XtalDutyPassAction, XtalDutyPassCompletion, XtalDutyPassOutcome,
    XtalDutyPrepareAction, XtalDutyPrepareCompletion, XtalDutyRestoreAction,
    XtalDutyRestoreCompletion, XtalDutySearchAction, XtalDutySearchCompletion,
};
use crate::analog::pbus::PhyPbusClearOutcome;
use crate::analog::rfpll::RfpllFrequencyOutcome;
use crate::fault::PhyFault;
use crate::rx::dc_offset::{PhyRxDcoAction, PhyRxDcoCompletion};
use crate::rx::signal_power::{
    PhySignalPowerAccumulatorSnapshot, PhySignalPowerAction, PhySignalPowerCompletion,
};
use oer_chips_esp32s31_hal::radio::phy::i2c::PhyAdcRate;

fn complete_dc_iq(action: PhyDcIqAction) -> PhyDcIqCompletion {
    match action {
        PhyDcIqAction::Configure(request) => PhyDcIqCompletion::Configured(request),
        PhyDcIqAction::SetEnable { request, enable } => {
            PhyDcIqCompletion::EnableSet { request, enable }
        }
        PhyDcIqAction::DelayMicros {
            request,
            phase,
            micros,
        } => PhyDcIqCompletion::DelayElapsed {
            request,
            phase,
            micros,
        },
        PhyDcIqAction::AwaitReadinessEdge { request, .. } => PhyDcIqCompletion::ReadinessObserved {
            request,
            snapshot: PhyDcIqReadinessSnapshot {
                ready: true,
                activity: false,
            },
        },
        PhyDcIqAction::ReadAccumulators(request) => PhyDcIqCompletion::AccumulatorsRead {
            request,
            snapshot: PhyDcIqAccumulatorSnapshot {
                i: 0,
                q: 0,
                power: 0,
            },
        },
        action => panic!("unexpected terminal DC/IQ action: {action:?}"),
    }
}

fn complete_signal_power(action: PhySignalPowerAction, component: i32) -> PhySignalPowerCompletion {
    match action {
        PhySignalPowerAction::ConfigureClock {
            request,
            clock,
            state,
        } => PhySignalPowerCompletion::ClockConfigured {
            request,
            clock,
            state,
        },
        PhySignalPowerAction::SetEstimatorEnable { request, enable } => {
            PhySignalPowerCompletion::EstimatorEnableSet { request, enable }
        }
        PhySignalPowerAction::DelayMicros {
            request,
            phase,
            micros,
        } => PhySignalPowerCompletion::DelayElapsed {
            request,
            phase,
            micros,
        },
        PhySignalPowerAction::ConfigureEstimator { request, control } => {
            PhySignalPowerCompletion::EstimatorConfigured { request, control }
        }
        PhySignalPowerAction::AwaitReadinessEdge { request, .. } => {
            PhySignalPowerCompletion::ReadinessObserved {
                request,
                snapshot: PhyDcIqReadinessSnapshot {
                    ready: true,
                    activity: false,
                },
            }
        }
        PhySignalPowerAction::ReadAccumulators(request) => {
            let shift = u32::from(request.shift.wrapping_sub(2)) & 0x1f;
            PhySignalPowerCompletion::AccumulatorsRead {
                request,
                snapshot: PhySignalPowerAccumulatorSnapshot {
                    sum_i: component.wrapping_shl(shift),
                    difference_i: 0,
                    difference_q: 0,
                    sum_q: 0,
                },
            }
        }
        action => panic!("unexpected terminal signal-power action: {action:?}"),
    }
}

fn complete_rx_dco(action: PhyRxDcoAction) -> PhyRxDcoCompletion {
    match action {
        PhyRxDcoAction::PrepareRxDcoControlRestore => {
            PhyRxDcoCompletion::RxDcoControlRestorePrepared
        }
        PhyRxDcoAction::ReadPbus(point) => PhyRxDcoCompletion::PbusRead { point, value: 0 },
        PhyRxDcoAction::ForcePbus(transaction) => {
            PhyRxDcoCompletion::PbusForceCompleted(transaction)
        }
        PhyRxDcoAction::DelayMicros { iteration, micros } => {
            PhyRxDcoCompletion::DelayElapsed { iteration, micros }
        }
        PhyRxDcoAction::DcIq(action) => PhyRxDcoCompletion::DcIq(complete_dc_iq(action)),
        PhyRxDcoAction::RestoreRxDcoControl => PhyRxDcoCompletion::RxDcoControlRestored,
        action => panic!("unexpected terminal RX-DCO action: {action:?}"),
    }
}

/// The direct frequency, whole, as its driver completes it.
const RFPLL_DONE: Result<RfpllFrequencyOutcome, PhyFault> = Ok(RfpllFrequencyOutcome {
    lock_observed: true,
    initial_cap: 100,
    final_cap: 100,
    accepted_cap_samples: 20,
});

fn complete_xtal_prepare(action: XtalDutyPrepareAction) -> XtalDutyPrepareCompletion {
    match action {
        XtalDutyPrepareAction::Rfpll(_) => XtalDutyPrepareCompletion::Rfpll(RFPLL_DONE),
        XtalDutyPrepareAction::ConfigureCalibrationTone {
            enabled,
            selector,
            step,
        } => XtalDutyPrepareCompletion::CalibrationToneConfigured {
            enabled,
            selector,
            step,
        },
        XtalDutyPrepareAction::ConfigureRxClock { state } => {
            XtalDutyPrepareCompletion::RxClockConfigured { state }
        }
        XtalDutyPrepareAction::ConfigureTxClock { state } => {
            XtalDutyPrepareCompletion::TxClockConfigured { state }
        }
        XtalDutyPrepareAction::ConfigurePbusDebugMode => {
            XtalDutyPrepareCompletion::PbusDebugModeConfigured
        }
        XtalDutyPrepareAction::ForcePbus(transaction) => {
            XtalDutyPrepareCompletion::PbusForceCompleted(transaction)
        }
        XtalDutyPrepareAction::PrepareRxDcoControlRestore => {
            XtalDutyPrepareCompletion::RxDcoControlRestorePrepared
        }
        XtalDutyPrepareAction::RxDco(action) => {
            XtalDutyPrepareCompletion::RxDco(complete_rx_dco(action))
        }
        XtalDutyPrepareAction::RestoreRxDcoControl => {
            XtalDutyPrepareCompletion::RxDcoControlRestored
        }
        action => panic!("unexpected terminal preparation action: {action:?}"),
    }
}

fn complete_xtal_restore(action: XtalDutyRestoreAction) -> XtalDutyRestoreCompletion {
    match action {
        XtalDutyRestoreAction::ConfigureCalibrationTone {
            enabled,
            selector,
            step,
        } => XtalDutyRestoreCompletion::CalibrationToneConfigured {
            enabled,
            selector,
            step,
        },
        XtalDutyRestoreAction::ConfigureRxClock { state } => {
            XtalDutyRestoreCompletion::RxClockConfigured { state }
        }
        XtalDutyRestoreAction::ConfigureTxClock { state } => {
            XtalDutyRestoreCompletion::TxClockConfigured { state }
        }
        XtalDutyRestoreAction::ForcePbus(transaction) => {
            XtalDutyRestoreCompletion::PbusForceCompleted(transaction)
        }
        XtalDutyRestoreAction::ConfigurePbusWorkMode => {
            XtalDutyRestoreCompletion::PbusWorkModeConfigured {
                settle_required: false,
            }
        }
        action => panic!("unexpected restoration action: {action:?}"),
    }
}

fn drive_rf_init_xtal_duty(
    transition: &mut PhyRfInitPrefixTransition,
    initial_duty: u8,
    mut inject: impl FnMut(PhyRfInitPrefixAction) -> Option<PhyRfInitPrefixCompletion>,
) -> Result<XtalDutyCalibrationOutcome, crate::analog::crystal_duty::XtalDutyFailure> {
    let mut current_candidate = None;
    let mut duty_writes = 0;
    loop {
        let outer_action = transition.action();
        if !matches!(
            outer_action,
            PhyRfInitPrefixAction::Complete(_)
                | PhyRfInitPrefixAction::CaptureChannelFrequencyControl
        ) {
            assert!(
                PhyColdExternalBinding::lower(outer_action).is_ok(),
                "reachable crystal-duty action has no external lowering: {outer_action:?}"
            );
        }
        if let Some(completion) = inject(outer_action) {
            transition.advance(completion).unwrap();
            continue;
        }
        match outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::ReadInitialDuty {
                field,
            }) => {
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::InitialDutyRead {
                            field,
                            value: initial_duty,
                        },
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(
                XtalDutyCalibrationAction::DisableCalibrationPath { value, .. },
            ) => {
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::CalibrationPathDisabled {
                            field: value.field(),
                        },
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::WriteMasked { value, .. },
            )) => {
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::MaskedWrite {
                            field: value.field(),
                        }),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::WriteByte { address, value },
            )) => {
                assert_eq!(value, [initial_duty, 0, initial_duty, 0x35][duty_writes]);
                duty_writes += 1;
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::ByteWrite {
                            address,
                        }),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(action),
            )) => {
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                            complete_xtal_prepare(action),
                        )),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::WriteCandidate {
                    address,
                    candidate,
                }),
            )) => {
                current_candidate = Some(candidate);
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                            XtalDutySearchCompletion::CandidateWritten { address, candidate },
                        )),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::DelayMicros {
                    candidate,
                    micros: 20,
                }),
            )) => {
                assert_eq!(current_candidate, Some(candidate));
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                            XtalDutySearchCompletion::DelayElapsed { candidate },
                        )),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(action)),
            )) => {
                let candidate = current_candidate.unwrap();
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                            XtalDutySearchCompletion::SignalPower(complete_signal_power(
                                action,
                                i32::from(0x80 - candidate),
                            )),
                        )),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(action),
            )) => {
                transition
                    .advance(PhyRfInitPrefixCompletion::XtalDuty(
                        XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                            complete_xtal_restore(action),
                        )),
                    ))
                    .unwrap();
            }
            PhyRfInitPrefixAction::CaptureChannelFrequencyControl => {
                if let PhyRfInitPrefixStep::ChannelFrequencyControl { xtal_duty, .. } =
                    transition.step
                {
                    return Ok(xtal_duty);
                }
                panic!("front-end update action without its owned step");
            }
            PhyRfInitPrefixAction::Complete(
                PhyRfInitPrefixOutcome::ChannelFrequencyInitialized { xtal_duty, .. },
            ) => return Ok(xtal_duty),
            PhyRfInitPrefixAction::Complete(PhyRfInitPrefixOutcome::XtalDutyCalibrationFailed(
                failure,
            )) => return Err(failure),
            action => panic!("unexpected RF-init crystal-duty action: {action:?}"),
        }
    }
}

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
fn xtal_child_timeouts_reach_the_rf_parent_in_both_frequency_passes() {
    use crate::analog::crystal_duty::{XtalDutyFailure, XtalDutyHardwareFailure};
    use crate::calibration::estimator::PhyDcIqFailure;
    use crate::rx::{dc_offset::PhyRxDcoFailure, signal_power::PhySignalPowerFailure};

    for failing_pass in [1, 2] {
        for failing_phase in ["prepare", "search", "restore"] {
            let mut transition = PhyRfInitPrefixTransition::new();
            transition.step = PhyRfInitPrefixStep::XtalDutyParameters {
                parameter: PhyRfInitParameterSnapshot::new(
                    FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87),
                    0xaa,
                ),
                rfpll_lock_observed: true,
                sar2_reinitialized: true,
            };
            transition
                .advance(PhyRfInitPrefixCompletion::XtalDutyParametersCaptured(
                    XtalDutyCalibrationParameters {
                        restore_duty: 0,
                        rf_frequency_offset_base: 0x31,
                        pbus_rx_path_value: 0x42,
                    },
                ))
                .unwrap();

            let mut pass = 0;
            let mut expected = None;
            let mut dco_restored_after_timeout = false;
            let result = drive_rf_init_xtal_duty(&mut transition, 0x2a, |action| {
                let PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(action)) =
                    action
                else {
                    return None;
                };
                if matches!(action, XtalDutyPassAction::WriteMasked { .. }) {
                    pass += 1;
                }
                if expected.is_some() {
                    if matches!(
                        action,
                        XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RestoreRxDcoControl)
                    ) {
                        dco_restored_after_timeout = true;
                    }
                    return None;
                }
                if pass != failing_pass {
                    return None;
                }
                let completion = match (failing_phase, action) {
                    (
                        "prepare",
                        XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                            PhyRxDcoAction::DcIq(PhyDcIqAction::AwaitReadinessEdge {
                                request, ..
                            }),
                        )),
                    ) => {
                        expected = Some(XtalDutyFailure::Prepare(XtalDutyHardwareFailure::RxDco(
                            PhyRxDcoFailure::DcIq(PhyDcIqFailure::ReadinessTimedOut {
                                request,
                                readiness_activity_edges: 0,
                            }),
                        )));
                        XtalDutyPassCompletion::Prepare(XtalDutyPrepareCompletion::RxDco(
                            PhyRxDcoCompletion::DcIq(PhyDcIqCompletion::ReadinessTimedOut(request)),
                        ))
                    }
                    (
                        "search",
                        XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                            PhySignalPowerAction::AwaitReadinessEdge { request, .. },
                        )),
                    ) => {
                        expected = Some(XtalDutyFailure::Search(
                            PhySignalPowerFailure::ReadinessTimedOut {
                                request,
                                readiness_activity_edges: 0,
                            },
                        ));
                        XtalDutyPassCompletion::Search(XtalDutySearchCompletion::SignalPower(
                            PhySignalPowerCompletion::ReadinessTimedOut(request),
                        ))
                    }
                    (
                        "restore",
                        XtalDutyPassAction::Restore(XtalDutyRestoreAction::ForcePbus(transaction)),
                    ) => {
                        expected = Some(XtalDutyFailure::Restore(
                            XtalDutyHardwareFailure::PbusForceTestTimedOut(transaction),
                        ));
                        XtalDutyPassCompletion::Restore(
                            XtalDutyRestoreCompletion::PbusForceTimedOut(transaction),
                        )
                    }
                    _ => return None,
                };
                Some(PhyRfInitPrefixCompletion::XtalDuty(
                    XtalDutyCalibrationCompletion::Pass(completion),
                ))
            });
            let failure = expected.expect("the selected child must reach its deadline boundary");
            assert_eq!(result, Err(failure), "{failing_phase}, pass {failing_pass}");
            assert_eq!(pass, failing_pass, "failure must not start the next pass");
            if failing_phase == "prepare" {
                assert!(dco_restored_after_timeout);
            }
            let terminal = PhyRfInitPrefixAction::Complete(
                PhyRfInitPrefixOutcome::XtalDutyCalibrationFailed(failure),
            );
            assert_eq!(transition.action(), terminal);
            assert_eq!(
                transition.advance(PhyRfInitPrefixCompletion::FrontEndRegisterUpdateConfigured),
                Err(PhyRfInitPrefixTransitionError::AlreadyComplete),
            );
            assert_eq!(transition.action(), terminal);
        }
    }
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
    transition
        .advance(PhyRfInitPrefixCompletion::XtalDutyParametersCaptured(
            XtalDutyCalibrationParameters {
                restore_duty: 0,
                rf_frequency_offset_base: 0x31,
                pbus_rx_path_value: 0x42,
            },
        ))
        .unwrap();
    let xtal_duty = drive_rf_init_xtal_duty(&mut transition, 0x2a, |_| None).unwrap();
    assert_eq!(
        xtal_duty,
        XtalDutyCalibrationOutcome {
            initial_duty: 0x2a,
            low_frequency: XtalDutyPassOutcome {
                frequency_code: 0x988,
                best_candidate: 0x35,
                best_filtered_power: 0x4b * 0x4b,
            },
            high_frequency: XtalDutyPassOutcome {
                frequency_code: 0x9b0,
                best_candidate: 0x35,
                best_filtered_power: 0x4b * 0x4b,
            },
        }
    );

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
