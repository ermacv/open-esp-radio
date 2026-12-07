use super::{
    PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT, PhyRegisterAction, PhyRegisterBindingError,
    PhyRegisterCompletion, PhyRegisterDelayPhase, PhyRegisterFailure, PhyRegisterFinalI2cBinding,
    PhyRegisterLocalStep, PhyRegisterMmioAction, PhyRegisterMmioCompletion, PhyRegisterOutcome,
    PhyRegisterResetSampleBinding, PhyRegisterTimerBinding, PhyRegisterTransition,
};
use crate::analog::pbus::ForceTxRx;
use oer_chips_esp32s31_hal::radio::phy::i2c::Host;
use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;
use oer_chips_esp32s31_hal::types::PhyFrequencyControl;

fn complete_mmio(
    transition: &mut PhyRegisterTransition,
    phy: &mut crate::state::PhyState,
    action: PhyRegisterMmioAction,
) {
    transition
        .advance_external(
            phy,
            PhyRegisterCompletion::Mmio(PhyRegisterMmioCompletion { action }),
        )
        .unwrap();
}

fn complete_force(
    transition: &mut PhyRegisterTransition,
    phy: &mut crate::state::PhyState,
    force: ForceTxRx,
) {
    transition
        .advance_external(phy, PhyRegisterCompletion::TxRxForced(force))
        .unwrap();
}

fn complete_delay(
    transition: &mut PhyRegisterTransition,
    phy: &mut crate::state::PhyState,
    phase: PhyRegisterDelayPhase,
    micros: u32,
) {
    transition
        .advance_external(phy, PhyRegisterCompletion::DelayElapsed { phase, micros })
        .unwrap();
}

fn complete_failure_cleanup(
    transition: &mut PhyRegisterTransition,
    phy: &mut crate::state::PhyState,
) {
    assert!(!transition.failure_cleanup_completed());
    complete_mmio(
        transition,
        phy,
        PhyRegisterMmioAction::SetCalibrationClock { enabled: false },
    );
    complete_mmio(
        transition,
        phy,
        PhyRegisterMmioAction::SetBbpllCalibration {
            calibration: PhyBbpllCalibration::Disabled,
        },
    );
    complete_mmio(
        transition,
        phy,
        PhyRegisterMmioAction::SetHardwareFrequencyControl {
            control: PhyFrequencyControl::Hardware,
        },
    );
    // The release is the cleanup's last action.
    assert!(!transition.failure_cleanup_completed());
    complete_force(transition, phy, ForceTxRx::Release);
}

#[test]
fn the_production_profile_is_the_qualified_tx_power_policy() {
    assert_eq!(
        crate::tx::power::PhyTxTargetPowerProfile::PRODUCTION,
        crate::tx::power::PhyTxTargetPowerProfile::new(
            0x54,
            [
                0x50, 0x50, 0x50, 0x50, 0x4c, 0x48, 0x50, 0x50, 0x4c, 0x48, 0x40, 0x3c, 0x3c, 0x3c,
                0x4c, 0x4c, 0x48, 0x44,
            ],
        )
    );
}

#[test]
fn the_chip_maximum_is_the_largest_production_target_power() {
    // 0x50 quarter dBm: 20 dBm.
    assert_eq!(
        crate::tx::power::PhyTxTargetPowerProfile::PRODUCTION.highest_quarter_dbm(),
        0x50
    );
}

#[test]
fn apply_profile_invariant_error_restores_the_exact_parent_phase() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::ApplyProfile);
    let config = transition.config.take().unwrap();

    assert_eq!(
        transition.step_local(&mut phy),
        Err(super::PhyRegisterTransitionError::MissingStateOwner)
    );
    assert!(matches!(transition.phase, Some(super::Phase::ApplyProfile)));

    transition.config = Some(config);
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::StateAdvanced
    );
}

#[test]
fn wrong_rf_completion_preserves_the_exact_child_owner() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Rf(
        crate::calibration::cold::PhyRfColdInit::new(),
    ));

    assert_eq!(
        transition.advance_external(
            &mut phy,
            PhyRegisterCompletion::Rf(
                crate::analog::i2c::PhyRfInitPrefixCompletion::BbpllCalibrationConfigured,
            )
        ),
        Err(super::PhyRegisterTransitionError::WrongCompletion)
    );
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::External(PhyRegisterAction::Rf(
            crate::analog::i2c::PhyRfInitPrefixAction::ConfigureFeBbClock,
        ))
    );
}

#[test]
fn wrong_baseband_completion_preserves_the_exact_child_owner() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Baseband(
        crate::calibration::baseband::PhyBbInitTransition::new(),
    ));

    assert_eq!(
        transition.advance_external(
            &mut phy,
            PhyRegisterCompletion::Baseband(
                crate::calibration::baseband::PhyBbInitCompletion::Mmio(
                    crate::calibration::baseband::PhyBbMmioCompletion {
                        action: crate::calibration::baseband::PhyBbMmioAction::SetBasebandMode {
                            mode: oer_chips_esp32s31_hal::types::BasebandMode::Calibration,
                        },
                    }
                ),
            )
        ),
        Err(super::PhyRegisterTransitionError::WrongCompletion)
    );
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::External(PhyRegisterAction::Baseband(
            crate::calibration::baseband::PhyBbInitAction::Mmio(
                crate::calibration::baseband::PhyBbMmioAction::EnableBasebandInitialization,
            ),
        ))
    );
}

/// The registration's temperature is applied and the tail goes on: the
/// reference copies are written at every registration.
#[test]
fn the_registration_s_temperature_is_applied_and_the_tail_goes_on() {
    let outcome = crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 24,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    };
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Temperature);
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::External(PhyRegisterAction::Temperature)
    );
    transition
        .advance_external(&mut phy, PhyRegisterCompletion::Temperature(Ok(outcome)))
        .unwrap();
    assert!(matches!(
        transition.phase,
        Some(super::Phase::Tail(super::TailStep::BbpllOff))
    ));
    let power = phy.tx_power_tracking_parameters();
    assert_eq!(
        (
            power.reference_temperature,
            power.previous_tracking_temperature
        ),
        (24, 24)
    );
}

/// A temperature fault begins the cleanup with the fault as its failure.
#[test]
fn a_temperature_fault_begins_the_cleanup() {
    let fault = crate::fault::PhyFault::TemperatureDac;
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Temperature);
    transition
        .advance_external(&mut phy, PhyRegisterCompletion::Temperature(Err(fault)))
        .unwrap();
    assert!(matches!(
        transition.phase,
        Some(super::Phase::Cleanup {
            step: super::TailStep::CalibrationClockOff,
            failure: super::PhyRegisterFailure::Temperature(crate::fault::PhyFault::TemperatureDac),
        })
    ));
}

#[test]
fn parent_timer_and_final_i2c_bindings_preserve_action_identity() {
    let phase = PhyRegisterDelayPhase::HardwareFrequencyDisabled;
    let timer =
        PhyRegisterTimerBinding::new(PhyRegisterAction::DelayMicros { phase, micros: 2 }).unwrap();
    assert_eq!(timer.micros(), 2);
    assert_eq!(
        timer.into_completion(),
        PhyRegisterCompletion::DelayElapsed { phase, micros: 2 }
    );

    let address = super::PHY_REGISTER_FINAL_I2C_ADDRESS;
    let mut i2c =
        PhyRegisterFinalI2cBinding::new(PhyRegisterAction::ReadFinalI2c { address }).unwrap();
    assert_eq!(
        i2c.action(),
        crate::calibration::cold::PhyColdI2cAction::StartRead { address }
    );
    i2c.read_started().unwrap();
    i2c.observe_read_result(Ok(0x5a)).unwrap();
    assert_eq!(
        i2c.into_completion().unwrap(),
        PhyRegisterCompletion::FinalI2cRead {
            address,
            value: 0x5a,
        }
    );
    assert_eq!(
        PhyRegisterTimerBinding::new(PhyRegisterAction::ReadFinalI2c { address }),
        Err(PhyRegisterBindingError::UnsupportedAction)
    );
}

#[test]
fn prelude_has_async_delay_and_reset_sample_edges() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::External(PhyRegisterAction::Mmio(
            PhyRegisterMmioAction::PrepareColdStart
        ))
    );
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::PrepareColdStart,
    );
    complete_force(&mut transition, &mut phy, ForceTxRx::Hold);
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::ResetFrequencyModule,
    );
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetHardwareFrequencyControl {
            control: PhyFrequencyControl::Software,
        },
    );
    complete_delay(
        &mut transition,
        &mut phy,
        PhyRegisterDelayPhase::HardwareFrequencyDisabled,
        2,
    );
    let action = transition.step_local(&mut phy).unwrap();
    assert_eq!(
        action,
        PhyRegisterLocalStep::External(PhyRegisterAction::SampleI2cMasterReset {
            host: Host::Host0,
            sample: 0,
        })
    );
    assert_eq!(
        match action {
            PhyRegisterLocalStep::External(action) =>
                super::PhyRegisterExternalBinding::lower(action),
            _ => unreachable!(),
        },
        Ok(super::PhyRegisterExternalBinding::ResetSample(
            PhyRegisterResetSampleBinding::new(Host::Host0, 0)
        ))
    );
}

#[test]
fn stuck_i2c_reset_fails_only_after_bounded_async_samples_and_cleans_up() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Prelude(super::PreludeStep::I2cResetSample {
        host: Host::Host0,
        sample: PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT - 1,
    }));
    transition
        .advance_external(
            &mut phy,
            PhyRegisterCompletion::I2cMasterResetSampled {
                host: Host::Host0,
                sample: PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT - 1,
                busy: true,
            },
        )
        .unwrap();
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::External(PhyRegisterAction::Mmio(
            PhyRegisterMmioAction::SetCalibrationClock { enabled: false }
        ))
    );
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetCalibrationClock { enabled: false },
    );
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetBbpllCalibration {
            calibration: PhyBbpllCalibration::Disabled,
        },
    );
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetHardwareFrequencyControl {
            control: PhyFrequencyControl::Hardware,
        },
    );
    complete_force(&mut transition, &mut phy, ForceTxRx::Release);
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::Failed(PhyRegisterFailure::I2cMasterResetTimedOut {
            host: Host::Host0,
            samples: PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT,
        })
    );
    assert!(transition.failure_cleanup_completed());
    assert!(
        transition.into_completed().is_err(),
        "a failed registration gives no outcome"
    );
}

#[test]
fn success_tail_releases_the_radio_and_completes() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    #[cfg(oer_trace)]
    let diagnostics = Some(super::RfCalibrationDiagnostics {
        charge_pump_locked: false,
        frequency: None,
    });
    #[cfg(oer_trace)]
    {
        transition.rf_calibration = diagnostics;
    }
    transition.phase = Some(super::Phase::Tail(super::TailStep::BbpllOff));
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetBbpllCalibration {
            calibration: PhyBbpllCalibration::Disabled,
        },
    );
    transition
        .advance_external(
            &mut phy,
            PhyRegisterCompletion::FinalI2cRead {
                address: super::PHY_REGISTER_FINAL_I2C_ADDRESS,
                value: 0,
            },
        )
        .unwrap();
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetHardwareFrequencyControl {
            control: PhyFrequencyControl::Hardware,
        },
    );
    complete_force(&mut transition, &mut phy, ForceTxRx::Release);
    let outcome = PhyRegisterOutcome {
        #[cfg(oer_trace)]
        rf_calibration: diagnostics,
    };
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::Complete(outcome)
    );
    assert!(!transition.failure_cleanup_completed());
    assert_eq!(
        transition.into_completed().ok(),
        Some(outcome),
        "a completed registration gives its outcome"
    );
}

#[test]
fn a_late_final_i2c_failure_cleans_up_and_gives_no_outcome() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::Tail(super::TailStep::BbpllOff));
    complete_mmio(
        &mut transition,
        &mut phy,
        PhyRegisterMmioAction::SetBbpllCalibration {
            calibration: PhyBbpllCalibration::Disabled,
        },
    );
    transition
        .advance_external(
            &mut phy,
            PhyRegisterCompletion::FinalI2cDeadlineExceeded {
                address: super::PHY_REGISTER_FINAL_I2C_ADDRESS,
            },
        )
        .unwrap();
    assert!(!transition.failure_cleanup_completed());
    complete_failure_cleanup(&mut transition, &mut phy);
    assert!(transition.failure_cleanup_completed());
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::Failed(PhyRegisterFailure::FinalI2cDeadlineExceeded)
    );
    assert!(transition.into_completed().is_err());
}

/// What the registration's own steps produce, written apart from the code:
/// the action `step_local` gives at each prelude and tail step.
fn produced(transition: &mut PhyRegisterTransition, phase: super::Phase) -> PhyRegisterAction {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    transition.phase = Some(phase);
    match transition.step_local(&mut phy).unwrap() {
        PhyRegisterLocalStep::External(action) => action,
        other => panic!("a step that produces an action gave {other:?}"),
    }
}

#[test]
fn every_prelude_step_produces_the_vendor_s_action() {
    use super::{Phase, PreludeStep as Step};
    let mmio = PhyRegisterAction::Mmio;
    let table = [
        (Step::Prepare, mmio(PhyRegisterMmioAction::PrepareColdStart)),
        (Step::Force, PhyRegisterAction::ForceTxRx(ForceTxRx::Hold)),
        (
            Step::FrequencyReset,
            mmio(PhyRegisterMmioAction::ResetFrequencyModule),
        ),
        (
            Step::DisableHardwareFrequency,
            mmio(PhyRegisterMmioAction::SetHardwareFrequencyControl {
                control: PhyFrequencyControl::Software,
            }),
        ),
        (
            Step::DisableHardwareFrequencyDelay,
            PhyRegisterAction::DelayMicros {
                phase: PhyRegisterDelayPhase::HardwareFrequencyDisabled,
                micros: 2,
            },
        ),
        (
            Step::I2cInitialSample { host: Host::Host1 },
            PhyRegisterAction::SampleI2cMasterReset {
                host: Host::Host1,
                sample: 0,
            },
        ),
        (
            Step::I2cResetPulse { host: Host::Host1 },
            mmio(PhyRegisterMmioAction::PulseI2cMasterReset { host: Host::Host1 }),
        ),
        (
            Step::I2cResetDelay {
                host: Host::Host0,
                sample: 3,
            },
            PhyRegisterAction::DelayMicros {
                phase: PhyRegisterDelayPhase::I2cMasterReset {
                    host: Host::Host0,
                    sample: 3,
                },
                micros: 1,
            },
        ),
        (
            Step::I2cResetSample {
                host: Host::Host0,
                sample: 2,
            },
            PhyRegisterAction::SampleI2cMasterReset {
                host: Host::Host0,
                sample: 2,
            },
        ),
        (
            Step::ConfigureXtal,
            mmio(PhyRegisterMmioAction::ConfigureXtal40Mhz),
        ),
        (
            Step::CalibrationClockOn,
            mmio(PhyRegisterMmioAction::SetCalibrationClock { enabled: true }),
        ),
    ];
    let mut transition = PhyRegisterTransition::production();
    for (step, expected) in table {
        assert_eq!(
            produced(&mut transition, Phase::Prelude(step)),
            expected,
            "{step:?}"
        );
    }
}

/// The tail's steps that produce an action, with the action each gives:
/// the success tail and the failure cleanup share them.
fn tail_table() -> [(super::TailStep, PhyRegisterAction); 5] {
    use super::TailStep as Step;
    let mmio = PhyRegisterAction::Mmio;
    [
        (
            Step::CalibrationClockOff,
            mmio(PhyRegisterMmioAction::SetCalibrationClock { enabled: false }),
        ),
        (
            Step::BbpllOff,
            mmio(PhyRegisterMmioAction::SetBbpllCalibration {
                calibration: PhyBbpllCalibration::Disabled,
            }),
        ),
        (
            Step::FinalI2cRead,
            PhyRegisterAction::ReadFinalI2c {
                address: super::PHY_REGISTER_FINAL_I2C_ADDRESS,
            },
        ),
        (
            Step::EnableHardwareFrequency,
            mmio(PhyRegisterMmioAction::SetHardwareFrequencyControl {
                control: PhyFrequencyControl::Hardware,
            }),
        ),
        (
            Step::Release,
            PhyRegisterAction::ForceTxRx(ForceTxRx::Release),
        ),
    ]
}

#[test]
fn every_tail_step_produces_the_vendor_s_action() {
    let mut transition = PhyRegisterTransition::production();
    for (step, expected) in tail_table() {
        assert_eq!(
            produced(&mut transition, super::Phase::Tail(step)),
            expected,
            "{step:?}"
        );
    }
}

#[test]
fn every_cleanup_step_produces_the_tail_s_action() {
    let mut transition = PhyRegisterTransition::production();
    for (step, expected) in tail_table() {
        // A cleanup's final I2C read is skipped: it goes straight to the
        // BBPLL's disable.
        if step == super::TailStep::FinalI2cRead {
            continue;
        }
        assert_eq!(
            produced(
                &mut transition,
                super::Phase::Cleanup {
                    step,
                    failure: PhyRegisterFailure::FinalI2cDeadlineExceeded,
                },
            ),
            expected,
            "{step:?}"
        );
    }
}

#[test]
fn an_active_transition_refuses_its_end_and_comes_back_whole() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let transition = PhyRegisterTransition::production();
    assert!(!transition.failure_cleanup_completed());
    let mut transition = match transition.into_completed() {
        Ok(_) => panic!("an active registration gives no outcome"),
        Err(transition) => transition,
    };
    // Whole: where it was, and it still steps.
    assert!(matches!(
        transition.phase,
        Some(super::Phase::Prelude(super::PreludeStep::Prepare))
    ));
    assert!(transition.config.is_some());
    assert!(transition.step_local(&mut phy).is_ok());
}

/// A port whose RX gain writes `written` into the tables it is lent and
/// answers `fault`'s error, or its proof; every edge after it is refused,
/// ending the run.
struct RxGainAnswers {
    written: crate::rx::gain_calibration::PhyRxGainTables,
    fault: Option<crate::fault::PhyFault>,
}

impl crate::executor::PhyRegisterPort for RxGainAnswers {
    type Error = ();

    fn rx_gain<'a>(
        &mut self,
        _parameters: crate::rx::gain::PhyRxGainInitParameters,
        tables: &'a mut crate::rx::gain_calibration::PhyRxGainTables,
        _record: &mut crate::record::PhyRecord,
    ) -> Result<crate::rx::gain::RxGainWritten<'a>, crate::fault::PhyFault> {
        *tables = self.written;
        match self.fault {
            Some(fault) => Err(fault),
            None => Ok(crate::rx::gain::RxGainWritten::for_tests(
                tables,
                crate::rx::gain::PhyRxGainInitOutcome {
                    dc: crate::rx::gain_calibration::PhyRxGainDcQuality::EMPTY,
                },
            )),
        }
    }

    fn tx_chain(
        &mut self,
        _results: &mut crate::tx::chain::TxResults,
        _record: &mut crate::record::PhyRecord,
    ) -> Result<
        Result<crate::tx::chain::TxChainDone, crate::calibration::baseband::PhyBbInitFailure>,
        Self::Error,
    > {
        Err(())
    }

    fn complete<'a>(
        &'a mut self,
        _binding: super::PhyRegisterExternalBinding,
        _record: &'a mut crate::record::PhyRecord,
    ) -> impl core::future::Future<Output = Result<PhyRegisterCompletion, Self::Error>> + 'a {
        core::future::ready(Err(()))
    }
}

/// The registration's RX gain writes its tables in the state's place,
/// which the profile step cleared: what it wrote is there after its
/// answer, an outcome or a fault (a failed registration keeps nothing
/// confirmed; the next one's profile step clears the place again).
#[test]
fn the_registration_s_rx_gain_writes_the_state_s_place() {
    use crate::rx::gain_calibration::PhyRxGainTables;
    let written = PhyRxGainTables {
        wifi_index_dc: [[0x111; 2]; 8],
        wifi_fine_dc: [[0x122; 2]; 5],
        shared_index_dc: [[0x133; 2]; 11],
    };
    for fault in [Some(crate::fault::PhyFault::Pbus), None] {
        let mut transition = PhyRegisterTransition::production();
        transition.phase = Some(super::Phase::Baseband(
            crate::calibration::baseband::PhyBbInitTransition::at_rx_gain(),
        ));
        let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
        assert_eq!(state.rx_gain_tables(), PhyRxGainTables::CLEARED);
        let mut port = RxGainAnswers { written, fault };
        let mut context = core::task::Context::from_waker(core::task::Waker::noop());
        {
            let mut run = core::pin::pin!(crate::executor::run_phy_register(
                &mut transition,
                &mut state,
                &mut port
            ));
            assert!(matches!(
                run.as_mut().poll(&mut context),
                core::task::Poll::Ready(Err(crate::executor::PhyRegisterRunError::Port(())))
            ));
        }
        assert_eq!(state.rx_gain_tables(), written, "{fault:?}");
    }
}

/// The profile's step begins a full calibration: whatever a state held,
/// its calibration status is cleared before the first measurement.
#[test]
fn the_profile_step_clears_what_a_state_held() {
    let mut phy = crate::state::PhyState::new(crate::state::PhyConfig::production());
    phy.tx_results_and_record().0.power.final_attenuation = 7;
    phy.rx_gain_tables_and_record().0.wifi_index_dc = [[5; 2]; 8];
    phy.apply_rx_saturation(crate::rx::saturation::PhyRxSaturation {
        saturated_samples: 1,
    });
    phy.write_cold_results_for_tests(crate::calibration::cold::ColdResults::of_parts(
        crate::analog::i2c::PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::of(45),
            0x5a,
        ),
        [1, 2, 3],
    ));
    assert_eq!(phy.calibration_snapshot().wifi.calibrated_attenuation, 7);
    let mut transition = PhyRegisterTransition::production();
    transition.phase = Some(super::Phase::ApplyProfile);
    assert_eq!(
        transition.step_local(&mut phy).unwrap(),
        PhyRegisterLocalStep::StateAdvanced
    );
    // The TX chain's places are written back to their unmeasured values,
    // RX gain's to its cleared tables, the saturation to clear.
    assert_eq!(phy.calibration_snapshot().wifi.calibrated_attenuation, 0x50);
    assert_eq!(
        phy.rx_gain_tables(),
        crate::rx::gain_calibration::PhyRxGainTables::CLEARED
    );
    assert_eq!(
        phy.calibration_snapshot().wifi.rx_saturation,
        crate::rx::saturation::RxSaturation::Clear
    );
    // The cold results' place is written back to its unmeasured value.
    let common = phy.calibration_snapshot().common;
    assert_eq!(
        (
            common.rc_result,
            common.i2c_frequency_parameter,
            common.xtal_duty
        ),
        (0, 0, [0; 3])
    );
}
