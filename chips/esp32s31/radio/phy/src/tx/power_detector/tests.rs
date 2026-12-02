use super::*;
use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

const PARAMETERS: PhyPwdetParameters = PhyPwdetParameters {
    already_calibrated: false,
    pbus_tx_path_value: 0x1f,
    pbus_rx_path_value: 0xbf,
    dco: [0x101, 0x102, 0x103, 0x104],
    clear_tone_after_ready: true,
    reference_codes: [0, 0],
};

fn complete_direct_prefix(transition: &mut PhyPwdetTransition) {
    transition
        .advance(PhyPwdetCompletion::PbusDebugModeConfigured)
        .unwrap();
    for index in 0..ENTER_PBUS_COUNT {
        let transaction = enter_pbus_transaction(index, PARAMETERS);
        assert_eq!(transition.action(), PhyPwdetAction::ForcePbus(transaction));
        transition
            .advance(PhyPwdetCompletion::PbusCompleted(transaction))
            .unwrap();
    }
    transition
        .advance(PhyPwdetCompletion::TxClockConfigured {
            state: PhyClockPair::Enabled,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::PowerDetectorConfigured)
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::CalibrationModeConfigured)
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::ToneConfigured)
        .unwrap();
}

fn complete_sample(
    transition: &mut PhyPwdetTransition,
    measurement_index: u8,
    sample_index: u8,
    sample: u16,
) {
    transition
        .advance(PhyPwdetCompletion::ToneArmed {
            measurement_index,
            sample_index,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::DelayElapsed {
            phase: PhyPwdetDelayPhase::ToneArmed {
                measurement_index,
                sample_index,
            },
            micros: 1,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::SarTriggered {
            measurement_index,
            sample_index,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::DelayElapsed {
            phase: PhyPwdetDelayPhase::SarTriggered {
                measurement_index,
                sample_index,
            },
            micros: 2,
        })
        .unwrap();

    let poll = transition.action();
    assert!(PhyPwdetReadyBinding::new(poll).is_ok());
    transition
        .advance(PhyPwdetCompletion::SarReadyObserved {
            measurement_index,
            sample_index,
            not_ready_samples: sample % 3,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::ToneArmCleared {
            measurement_index,
            sample_index,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::SarSampled {
            measurement_index,
            sample_index,
            value: sample,
        })
        .unwrap();
}

fn complete_restore(transition: &mut PhyPwdetTransition, expected_terminal: PhyPwdetAction) {
    transition.advance(PhyPwdetCompletion::ToneStopped).unwrap();
    transition
        .advance(PhyPwdetCompletion::TxClockConfigured {
            state: PhyClockPair::Disabled,
        })
        .unwrap();
    for index in 0..EXIT_PBUS_COUNT {
        let transaction = exit_pbus_transaction(index, PARAMETERS);
        transition
            .advance(PhyPwdetCompletion::PbusCompleted(transaction))
            .unwrap();
    }
    transition
        .advance(PhyPwdetCompletion::PbusWorkModeConfigured {
            settle_required: false,
        })
        .unwrap();
    assert_eq!(transition.action(), expected_terminal);
}

#[test]
fn pbus_sequences_match_both_recovered_helpers() {
    let enter = [
        (Selector::Rfrx, PbusPath::First, 0x080),
        (Selector::Rfrx, PbusPath::Second, 0),
        (Selector::RftxA, PbusPath::Second, 0),
        (Selector::Bb, PbusPath::First, 0x07c),
        (Selector::DcoA, PbusPath::First, 0x100),
        (Selector::DcoB, PbusPath::First, 0x100),
        (Selector::DcoA, PbusPath::Second, 0x100),
        (Selector::DcoB, PbusPath::Second, 0x100),
        (Selector::Bb, PbusPath::Second, 0),
        (Selector::RftxA, PbusPath::First, 0x00b),
        (Selector::RftxB, PbusPath::First, 0x1df),
        (Selector::DcoA, PbusPath::First, 0x101),
        (Selector::DcoB, PbusPath::First, 0x102),
        (Selector::DcoA, PbusPath::Second, 0x103),
        (Selector::DcoB, PbusPath::Second, 0x104),
    ];
    for (index, (selector, path, value)) in enter.into_iter().enumerate() {
        assert_eq!(
            enter_pbus_transaction(index as u8, PARAMETERS),
            ForceTest::new(PbusPoint::new(selector, path), value)
        );
    }
    let exit = [
        (Selector::RftxA, PbusPath::First, 0),
        (Selector::RftxA, PbusPath::Second, 1),
        (Selector::RftxB, PbusPath::First, 0),
        (Selector::Rfrx, PbusPath::First, 0x40),
        (Selector::Rfrx, PbusPath::Second, 0xbf),
        (Selector::Bb, PbusPath::First, 0x189),
        (Selector::Bb, PbusPath::Second, 0),
    ];
    for (index, (selector, path, value)) in exit.into_iter().enumerate() {
        assert_eq!(
            exit_pbus_transaction(index as u8, PARAMETERS),
            ForceTest::new(PbusPoint::new(selector, path), value)
        );
    }
}

#[test]
fn two_reference_measurements_poll_without_spinning_and_restore() {
    let mut transition = PhyPwdetTransition::new(PARAMETERS);
    complete_direct_prefix(&mut transition);

    let mut expected_references = PARAMETERS.reference_codes;
    for measurement_index in 0..2 {
        let control = reference_control(measurement_index);
        assert_eq!(
            transition.action(),
            PhyPwdetAction::WriteReferenceControl { value: control }
        );
        transition
            .advance(PhyPwdetCompletion::ReferenceControlWritten { value: control })
            .unwrap();
        for sample_index in 0..PHY_PWDET_SAMPLES_PER_REFERENCE {
            complete_sample(
                &mut transition,
                measurement_index,
                sample_index,
                100 + u16::from(measurement_index) + u16::from(sample_index) * 2,
            );
        }
        let average = 103 + u16::from(measurement_index);
        expected_references[measurement_index as usize] = average as i16;
    }
    assert_eq!(
        transition.action(),
        PhyPwdetAction::WriteReferenceControl { value: 0xaaaa }
    );
    transition
        .advance(PhyPwdetCompletion::ReferenceControlWritten { value: 0xaaaa })
        .unwrap();
    let outcome = PhyPwdetOutcome {
        reference_codes: expected_references,
        calibrated: true,
        measurement_performed: true,
    };
    complete_restore(&mut transition, PhyPwdetAction::Complete(outcome));
}

#[test]
fn ready_deadline_failure_still_runs_full_hardware_restore() {
    let mut transition = PhyPwdetTransition::new(PARAMETERS);
    complete_direct_prefix(&mut transition);
    transition
        .advance(PhyPwdetCompletion::ReferenceControlWritten { value: 0 })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::ToneArmed {
            measurement_index: 0,
            sample_index: 0,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::DelayElapsed {
            phase: PhyPwdetDelayPhase::ToneArmed {
                measurement_index: 0,
                sample_index: 0,
            },
            micros: 1,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::SarTriggered {
            measurement_index: 0,
            sample_index: 0,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::DelayElapsed {
            phase: PhyPwdetDelayPhase::SarTriggered {
                measurement_index: 0,
                sample_index: 0,
            },
            micros: 2,
        })
        .unwrap();
    transition
        .advance(PhyPwdetCompletion::SarReadyDeadlineElapsed {
            measurement_index: 0,
            sample_index: 0,
        })
        .unwrap();
    assert_eq!(transition.action(), PhyPwdetAction::StopTone);
    complete_restore(
        &mut transition,
        PhyPwdetAction::Failed(PhyPwdetFailure::SarReadyDeadlineElapsed {
            measurement_index: 0,
            sample_index: 0,
        }),
    );
}

#[test]
fn already_calibrated_path_has_no_hardware_action() {
    let transition = PhyPwdetTransition::new(PhyPwdetParameters {
        already_calibrated: true,
        reference_codes: [-12, 34],
        ..PARAMETERS
    });
    assert_eq!(
        transition.action(),
        PhyPwdetAction::Complete(PhyPwdetOutcome {
            reference_codes: [-12, 34],
            calibrated: true,
            measurement_performed: false,
        })
    );
}

#[test]
fn pure_sar_translation_matches_rom_unsigned_rules() {
    assert_eq!(sar_signal_reference(100, [25, 75]), [100, 50]);
    assert_eq!(sar_signal_reference(0xffff, [0, -1]), [24, -1]);
}

#[test]
fn terminal_and_non_poll_actions_cannot_be_lowered_as_ready_samples() {
    assert_eq!(
        PhyPwdetReadyBinding::new(PhyPwdetAction::StopTone),
        Err(PhyPwdetBindingError::NotReadyPoll)
    );
    assert_eq!(
        PhyPwdetMmioBinding::new(PhyPwdetAction::Complete(PhyPwdetOutcome {
            reference_codes: [0, 0],
            calibrated: true,
            measurement_performed: true,
        })),
        Err(PhyPwdetBindingError::NotDirectMmio)
    );
}

#[test]
fn pbus_and_timer_bindings_keep_the_command_and_its_two_inputs() {
    let transaction = ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1df);
    use crate::analog::pbus::ParentForceTest;
    let pbus = PhyPwdetPbusBinding::new(PhyPwdetAction::ForcePbus(transaction)).unwrap();
    assert_eq!(pbus.command(), transaction);
    assert_eq!(
        pbus.completed(),
        PhyPwdetCompletion::PbusCompleted(transaction)
    );
    let pbus = PhyPwdetPbusBinding::new(PhyPwdetAction::ForcePbus(transaction)).unwrap();
    assert_eq!(
        pbus.timed_out(),
        PhyPwdetCompletion::PbusTimedOut(transaction)
    );

    let phase = PhyPwdetDelayPhase::ToneArmed {
        measurement_index: 1,
        sample_index: 0,
    };
    let timer =
        PhyPwdetTimerBinding::new(PhyPwdetAction::DelayMicros { phase, micros: 1 }).unwrap();
    assert_eq!(timer.micros(), 1);
    assert_eq!(
        timer.into_completion(),
        PhyPwdetCompletion::DelayElapsed { phase, micros: 1 }
    );
}

#[test]
fn external_lowering_covers_each_pwdet_operation_class_and_rejects_terminals() {
    assert!(matches!(
        PhyPwdetExternalBinding::lower(PhyPwdetAction::ConfigurePowerDetector),
        Ok(PhyPwdetExternalBinding::Mmio(_))
    ));
    assert!(matches!(
        PhyPwdetExternalBinding::lower(PhyPwdetAction::ForcePbus(ForceTest::new(
            PbusPoint::new(Selector::RftxA, PbusPath::First),
            0
        ))),
        Ok(PhyPwdetExternalBinding::Pbus(_))
    ));
    assert!(matches!(
        PhyPwdetExternalBinding::lower(PhyPwdetAction::DelayMicros {
            phase: PhyPwdetDelayPhase::PbusWorkMode,
            micros: 1,
        }),
        Ok(PhyPwdetExternalBinding::Timer(_))
    ));
    assert!(matches!(
        PhyPwdetExternalBinding::lower(PhyPwdetAction::PollSarReady {
            measurement_index: 0,
            sample_index: 0,
        }),
        Ok(PhyPwdetExternalBinding::Ready(_))
    ));
    assert!(
        PhyPwdetExternalBinding::lower(PhyPwdetAction::Complete(PhyPwdetOutcome {
            reference_codes: [0; 2],
            calibrated: true,
            measurement_performed: true,
        }))
        .is_err()
    );
}

#[test]
fn the_tx_clock_steps_produce_their_pair_s_state() {
    use oer_chips_esp32s31_hal::types::PhyClockPair;
    let mut transition = PhyPwdetTransition::new(PARAMETERS);
    transition.step = PhyPwdetStep::EnableTxClock;
    assert_eq!(
        transition.action(),
        PhyPwdetAction::ConfigureTxClock {
            state: PhyClockPair::Enabled
        }
    );
    transition.step = PhyPwdetStep::DisableTxClock(PhyPwdetTerminal::Failed(
        PhyPwdetFailure::SarReadyDeadlineElapsed {
            measurement_index: 0,
            sample_index: 0,
        },
    ));
    assert_eq!(
        transition.action(),
        PhyPwdetAction::ConfigureTxClock {
            state: PhyClockPair::Disabled
        }
    );
}
