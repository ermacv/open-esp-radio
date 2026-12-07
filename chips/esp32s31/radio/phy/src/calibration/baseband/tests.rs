use super::{
    PHY_TX_CFR_ENTRY_COUNT, PhyBbMmioAction, PhyBbMmioBinding, PhyGainMemoryEntry,
    PhyRegisterInitParameters, PhyRfRxSaturationPhase, PhyRxGainBank, PhyRxGainMemoryParameters,
    PhyRxTableInitParameters, PhyTxCfrAction, PhyTxCfrBindingError, PhyTxCfrCompletion,
    PhyTxCfrEntry, PhyTxCfrMmioBinding, PhyTxCfrOutcome, PhyTxCfrTransition,
    PhyTxCfrTransitionError, generate_phy_rx_gain_table, phy_generated_rx_gain_memory_entry,
};
use oer_chips_esp32s31_hal::types::PhyForcedDigitalGain;
use oer_chips_esp32s31_hal::types::PhyTxPowerTracking;

#[test]
fn the_rx_gain_step_asks_for_the_procedure_and_takes_only_its_completion() {
    let mut parent_state = crate::state::PhyState::default();
    let mut parent = super::PhyBbInitTransition::new();
    parent.step = super::PhyBbInitStep::RxGain;
    assert_eq!(
        parent.step_local(&mut parent_state).expect("pending RX"),
        super::PhyBbInitLocalStep::RxGain(parent_state.rx_gain_init_parameters())
    );
    assert_eq!(
        parent.advance_external(
            &mut parent_state,
            super::PhyBbInitCompletion::Mmio(super::PhyBbMmioCompletion {
                action: PhyBbMmioAction::EnableAgc
            })
        ),
        Err(super::PhyBbInitTransitionError::WrongCompletion)
    );
    assert!(matches!(parent.step, super::PhyBbInitStep::RxGain));
    parent_state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 33,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    let reference = parent_state
        .calibration_snapshot()
        .common
        .rxcal_reference_temperature;
    assert_ne!(reference, 33);
    parent
        .advance_external(
            &mut parent_state,
            super::PhyBbInitCompletion::RxGain(Ok(crate::rx::gain::PhyRxGainInitOutcome {
                dc: crate::rx::gain_calibration::PhyRxGainDcQuality::EMPTY,
            })),
        )
        .expect("the procedure's outcome");
    // The tables' commit makes the temperature the RX calibration's
    // reference.
    assert_eq!(
        parent_state
            .calibration_snapshot()
            .common
            .rxcal_reference_temperature,
        33
    );
    assert!(matches!(
        parent.step,
        super::PhyBbInitStep::RxSaturationFinalize
    ));
}

#[test]
fn the_rx_gain_s_fault_fails_the_baseband_and_publishes_nothing() {
    let mut parent_state = crate::state::PhyState::default();
    let mut parent = super::PhyBbInitTransition::new();
    parent.step = super::PhyBbInitStep::RxGain;
    parent_state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 33,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    let reference = parent_state
        .calibration_snapshot()
        .common
        .rxcal_reference_temperature;
    parent
        .advance_external(
            &mut parent_state,
            super::PhyBbInitCompletion::RxGain(Err(crate::fault::PhyFault::EstimatorReady)),
        )
        .expect("the procedure's fault");
    assert!(matches!(
        parent.step,
        super::PhyBbInitStep::FailureDisableForcedDigitalGain(super::PhyBbInitFailure::RxGain(
            crate::fault::PhyFault::EstimatorReady
        ))
    ));
    assert_eq!(
        parent_state
            .calibration_snapshot()
            .common
            .rxcal_reference_temperature,
        reference
    );
}

/// The RX saturation's step takes only the procedure's completion: its
/// measurement goes on to the RX gain, its fault fails the baseband.
#[test]
fn the_rx_saturation_step_takes_its_completion() {
    for (result, saturated) in [
        (
            Ok(crate::rx::saturation::PhyRxSaturation {
                saturated_samples: 3,
            }),
            crate::rx::saturation::RxSaturation::Detected,
        ),
        (
            Ok(crate::rx::saturation::PhyRxSaturation {
                saturated_samples: 0,
            }),
            crate::rx::saturation::RxSaturation::Clear,
        ),
        (
            Err(crate::fault::PhyFault::Pbus),
            crate::rx::saturation::RxSaturation::Clear,
        ),
    ] {
        let mut state = crate::state::PhyState::default();
        let mut parent = super::PhyBbInitTransition::new();
        parent.step = super::PhyBbInitStep::RxSaturation;
        assert_eq!(
            parent.step_local(&mut state).expect("pending saturation"),
            super::PhyBbInitLocalStep::External(super::PhyBbInitAction::RxSaturation)
        );
        parent
            .advance_external(&mut state, super::PhyBbInitCompletion::RxSaturation(result))
            .expect("the procedure's completion");
        match result {
            Ok(_) => assert!(matches!(parent.step, super::PhyBbInitStep::RxGain)),
            Err(fault) => assert!(matches!(
                parent.step,
                super::PhyBbInitStep::FailureDisableForcedDigitalGain(
                    super::PhyBbInitFailure::RxSaturation(found)
                ) if found == fault
            )),
        }
        assert_eq!(state.rx_gain_dc_parameters().rx_saturation, saturated);
    }
}

#[test]
fn rx_gain_generator_reproduces_both_cold_parent_tables() {
    let wifi = generate_phy_rx_gain_table(PhyRxGainBank::Wifi);
    assert_eq!(wifi.last_index, 71);
    assert_eq!(wifi.words[0], 0x0004_0003);
    assert_eq!(wifi.words[70], 0x0007_f3c4);
    assert_eq!(wifi.words[71], 0x0007_f3c5);
    assert_ne!(wifi.words[70], 0);
    assert_ne!(wifi.words[71], 0);
    assert_eq!(wifi.words[72], 0);

    let shared = generate_phy_rx_gain_table(PhyRxGainBank::Shared);
    assert_eq!(shared.last_index, 75);
    assert_eq!(shared.words[0], 0x0004_0000);
    assert_eq!(shared.words[74], 0x0007_f380);
    assert_eq!(shared.words[75], 0x0007_f381);
    assert_eq!(shared.words[76], 0);
}

#[test]
fn rx_gain_memory_entry_uses_only_copied_owner_state() {
    let mut wifi_index_dc = [[0_u16; 2]; 8];
    wifi_index_dc[0] = [3, 4];
    let tables = crate::rx::gain_calibration::PhyRxGainTables {
        wifi_index_dc,
        wifi_fine_dc: [[11, 22]; crate::rx::gain_calibration::FINE_CODES],
        shared_index_dc: [[0; 2]; 11],
    };
    let parameters = PhyRxGainMemoryParameters { wifi_auxiliary: 5 };
    let table = generate_phy_rx_gain_table(PhyRxGainBank::Wifi);
    assert_eq!(
        phy_generated_rx_gain_memory_entry(
            &tables,
            parameters,
            PhyRxGainBank::Wifi,
            &table,
            super::PhyRxGainEntry::FIRST
        ),
        PhyGainMemoryEntry::generated_receive(0, [11, 22], [3, 4], 5, table.words[0], 7, 0xbf,)
    );
}

#[test]
fn transition_reproduces_all_32_reference_entries() {
    let mut transition = PhyTxCfrTransition::new();
    assert_eq!(transition.action(), PhyTxCfrAction::ReadStartIndex);
    transition
        .advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0xfa })
        .unwrap();

    for index in 0..PHY_TX_CFR_ENTRY_COUNT {
        let expected = PhyTxCfrEntry {
            index,
            start_index: 0xfa,
            data: if index < 10 { 0xe13 } else { 0 },
        };
        assert_eq!(transition.action(), PhyTxCfrAction::ProgramEntry(expected));
        transition
            .advance(PhyTxCfrCompletion::EntryProgrammed(expected))
            .unwrap();
    }

    assert_eq!(
        transition.action(),
        PhyTxCfrAction::Complete(PhyTxCfrOutcome {
            entries_written: 32,
            start_index: 0xfa,
        })
    );
}

#[test]
fn memory_index_preserves_reference_byte_wrapping() {
    assert_eq!(
        PhyTxCfrEntry {
            index: 31,
            start_index: 0xfa,
            data: 0,
        }
        .memory_index(),
        0x19
    );
}

#[test]
fn transition_rejects_foreign_or_late_completions() {
    let mut transition = PhyTxCfrTransition::new();
    transition
        .advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0x12 })
        .unwrap();
    assert_eq!(
        transition.advance(PhyTxCfrCompletion::EntryProgrammed(PhyTxCfrEntry {
            index: 1,
            start_index: 0x12,
            data: 0xe13,
        })),
        Err(PhyTxCfrTransitionError::WrongCompletion)
    );

    for index in 0..PHY_TX_CFR_ENTRY_COUNT {
        transition
            .advance(PhyTxCfrCompletion::EntryProgrammed(PhyTxCfrEntry {
                index,
                start_index: 0x12,
                data: if index < 10 { 0xe13 } else { 0 },
            }))
            .unwrap();
    }
    assert_eq!(
        transition.advance(PhyTxCfrCompletion::StartIndexRead { base_index: 0 }),
        Err(PhyTxCfrTransitionError::AlreadyComplete)
    );
}

#[test]
fn binding_rejects_terminal_action_and_preserves_identity() {
    let entry = PhyTxCfrEntry {
        index: 7,
        start_index: 3,
        data: 0xe13,
    };
    let binding = PhyTxCfrMmioBinding::new(PhyTxCfrAction::ProgramEntry(entry)).unwrap();
    assert_eq!(binding.action(), PhyTxCfrAction::ProgramEntry(entry));
    assert_eq!(
        PhyTxCfrMmioBinding::new(PhyTxCfrAction::Complete(PhyTxCfrOutcome {
            entries_written: 32,
            start_index: 3,
        })),
        Err(PhyTxCfrBindingError::TerminalAction)
    );
}

#[test]
fn finite_baseband_mmio_binding_preserves_dynamic_identity() {
    for action in [
        PhyBbMmioAction::EnableBasebandInitialization,
        PhyBbMmioAction::SetBasebandMode {
            mode: oer_chips_esp32s31_hal::types::BasebandMode::Calibration,
        },
        PhyBbMmioAction::UpdateAgcRegisters,
        PhyBbMmioAction::UpdatePostInitRegisters,
        PhyBbMmioAction::EnableAgc,
        PhyBbMmioAction::ConfigureTxPowerTracking {
            tracking: PhyTxPowerTracking::Enabled,
        },
        PhyBbMmioAction::ConfigureRfRxSaturation {
            phase: PhyRfRxSaturationPhase::PrepareCheck,
        },
        PhyBbMmioAction::ConfigureRfRxSaturation {
            phase: PhyRfRxSaturationPhase::Finalize,
        },
        PhyBbMmioAction::ConfigureI2cTxRate,
        PhyBbMmioAction::ConfigurePhyRegisters {
            parameters: PhyRegisterInitParameters {
                parameter_121: 0x4f,
                parameter_120: 0x4e,
            },
        },
        PhyBbMmioAction::ConfigureRxTable {
            parameters: PhyRxTableInitParameters {
                parameter_121: 0x4e,
            },
        },
    ] {
        assert_eq!(PhyBbMmioBinding::new(action).action(), action);
    }
}

fn complete_parent_mmio(
    transition: &mut super::PhyBbInitTransition,
    state: &mut crate::state::PhyState,
    action: PhyBbMmioAction,
) {
    transition
        .advance_external(
            state,
            super::PhyBbInitCompletion::Mmio(super::PhyBbMmioCompletion { action }),
        )
        .unwrap();
}

#[test]
fn complete_parent_enters_the_tx_chain_after_its_forced_gain() {
    let mut fresh_state = crate::state::PhyState::default();
    let mut fresh = super::PhyBbInitTransition::new();
    assert_eq!(
        fresh.step_local(&mut fresh_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(
            PhyBbMmioAction::EnableBasebandInitialization
        ))
    );
    complete_parent_mmio(
        &mut fresh,
        &mut fresh_state,
        PhyBbMmioAction::EnableBasebandInitialization,
    );
    complete_parent_mmio(
        &mut fresh,
        &mut fresh_state,
        PhyBbMmioAction::SetBasebandMode {
            mode: oer_chips_esp32s31_hal::types::BasebandMode::Calibration,
        },
    );
    complete_parent_mmio(
        &mut fresh,
        &mut fresh_state,
        PhyBbMmioAction::SetForcedDigitalGain {
            gain: PhyForcedDigitalGain::Enabled,
        },
    );
    assert_eq!(
        fresh.step_local(&mut fresh_state).unwrap(),
        super::PhyBbInitLocalStep::TxChain
    );
}

/// The chain's end makes its TX IQ's temperature the state's and goes on
/// to the TX CFR with the chain's proof; its fault takes the forced gain
/// down with the fault as the failure.
#[test]
fn the_chain_s_answer_leads_to_the_tx_cfr_or_to_the_failure() {
    let mut state = crate::state::PhyState::default();
    state.tx_results_and_record().0.iq.temperature.temperature = 31;
    let mut transition = super::PhyBbInitTransition::new();
    transition.step = super::PhyBbInitStep::TxChain;
    transition
        .advance_external(
            &mut state,
            super::PhyBbInitCompletion::TxChain(Ok(crate::tx::chain::TxChainDone::for_tests())),
        )
        .unwrap();
    assert!(matches!(transition.step, super::PhyBbInitStep::TxCfr(_, _)));
    assert_eq!(state.calibration_snapshot().common.temperature, 31);

    let mut state = crate::state::PhyState::default();
    let failure = super::PhyBbInitFailure::TxCap(crate::fault::PhyFault::FrequencyReady);
    let mut transition = super::PhyBbInitTransition::new();
    transition.step = super::PhyBbInitStep::TxChain;
    transition
        .advance_external(
            &mut state,
            super::PhyBbInitCompletion::TxChain(Err(failure)),
        )
        .unwrap();
    assert!(matches!(
        transition.step,
        super::PhyBbInitStep::FailureDisableForcedDigitalGain(found) if found == failure
    ));
    // A chain that did not end leaves the state's temperature.
    assert_eq!(state.calibration_snapshot().common.temperature, 0);
}

#[test]
fn complete_parent_enters_the_recovered_bluetooth_gain_parent() {
    let mut transition_state = crate::state::PhyState::default();
    let mut transition = super::PhyBbInitTransition::new();
    transition.step = super::PhyBbInitStep::TxCfr(
        PhyTxCfrTransition::new(),
        crate::tx::chain::TxChainDone::for_tests(),
    );
    transition
        .advance_external(
            &mut transition_state,
            super::PhyBbInitCompletion::TxCfr(PhyTxCfrCompletion::StartIndexRead { base_index: 3 }),
        )
        .unwrap();
    let mut index = 0;
    while index != PHY_TX_CFR_ENTRY_COUNT {
        let action = match transition.step_local(&mut transition_state).unwrap() {
            super::PhyBbInitLocalStep::External(super::PhyBbInitAction::TxCfr(
                PhyTxCfrAction::ProgramEntry(entry),
            )) => entry,
            other => panic!("unexpected CFR action: {other:?}"),
        };
        transition
            .advance_external(
                &mut transition_state,
                super::PhyBbInitCompletion::TxCfr(PhyTxCfrCompletion::EntryProgrammed(action)),
            )
            .unwrap();
        index += 1;
    }
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::StateAdvanced
    );
    assert!(matches!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::BluetoothTxGain(
            crate::calibration::bluetooth::PhyBluetoothTxGainInitAction::Rfpll(_)
        ))
    ));
}

#[test]
fn complete_parent_tail_runs_i2c_rate_then_tracking_after_idle() {
    let mut transition_state = crate::state::PhyState::default();
    let mut transition = super::PhyBbInitTransition::new();
    transition.step = super::PhyBbInitStep::SetIdleMode;

    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::SetBasebandMode {
            mode: oer_chips_esp32s31_hal::types::BasebandMode::Idle,
        },
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(
            PhyBbMmioAction::ConfigureI2cTxRate
        ))
    );
    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::ConfigureI2cTxRate,
    );
    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::ConfigureTxPowerTracking {
            tracking: PhyTxPowerTracking::Enabled,
        },
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::Complete(super::PhyBbInitOutcome {
            calibration_performed: false,
        })
    );
}

#[test]
fn complete_parent_failure_always_restores_idle_mode_and_agc() {
    let state = crate::state::PhyState::default();
    let parameters = state.channel_parameters();
    let mut transition_state = state;
    let mut transition = super::PhyBbInitTransition::new();
    transition.step =
        super::PhyBbInitStep::Channel(crate::channel::PhyChipChannelTransition::at_depth(
            crate::channel::PhyChipChannelRequest {
                channel_or_frequency: 0,
                cbw: 0,
                parameters,
            },
            crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST.nested(),
        ));
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::StateAdvanced
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(
            PhyBbMmioAction::SetForcedDigitalGain {
                gain: PhyForcedDigitalGain::Disabled
            }
        ))
    );
    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::SetForcedDigitalGain {
            gain: PhyForcedDigitalGain::Disabled,
        },
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(
            PhyBbMmioAction::SetBasebandMode {
                mode: oer_chips_esp32s31_hal::types::BasebandMode::Idle,
            }
        ))
    );
    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::SetBasebandMode {
            mode: oer_chips_esp32s31_hal::types::BasebandMode::Idle,
        },
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(
            PhyBbMmioAction::EnableAgc
        ))
    );
    complete_parent_mmio(
        &mut transition,
        &mut transition_state,
        PhyBbMmioAction::EnableAgc,
    );
    assert_eq!(
        transition.step_local(&mut transition_state).unwrap(),
        super::PhyBbInitLocalStep::Failed(super::PhyBbInitFailure::Channel(
            crate::channel::PhyChipChannelFailure::UnsupportedChannel(0)
        ))
    );
}

#[test]
fn every_generated_word_records_the_base_gain_it_came_from() {
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = generate_phy_rx_gain_table(bank);
        let mut entry = Some(super::PhyRxGainEntry::FIRST);
        while let Some(at) = entry
            && at.get() <= table.last_index
        {
            let base = (at.at(&table.words) >> 12) as u16;
            let recorded = match at.at(&table.sources) {
                super::PhyRxGainSource::Wifi(source) => source.at(&super::PHY_RX_GAIN_BASE_BANK_0),
                super::PhyRxGainSource::Shared(source) => {
                    source.at(&super::PHY_RX_GAIN_BASE_BANK_1)
                }
            };
            assert_eq!(recorded, base);
            entry = at.next();
        }
    }
}

#[test]
fn every_parent_step_produces_the_vendor_s_register_action() {
    use super::PhyBbInitStep as Step;
    let failure = super::PhyBbInitFailure::Temperature {
        pass: super::PhyBbTemperaturePass::First,
        fault: crate::fault::PhyFault::TemperatureDac,
    };
    let rx_table = PhyRxTableInitParameters {
        parameter_121: 0x4e,
    };
    let registers = PhyRegisterInitParameters {
        parameter_121: 0x4f,
        parameter_120: 0x4e,
    };
    let idle = PhyBbMmioAction::SetBasebandMode {
        mode: oer_chips_esp32s31_hal::types::BasebandMode::Idle,
    };
    let gain_off = PhyBbMmioAction::SetForcedDigitalGain {
        gain: PhyForcedDigitalGain::Disabled,
    };
    // The names the vendor's parent writes at each of its own steps,
    // written apart from the code.
    let table = [
        (
            Step::EnableInitialization,
            PhyBbMmioAction::EnableBasebandInitialization,
        ),
        (
            Step::SetCalibrationMode,
            PhyBbMmioAction::SetBasebandMode {
                mode: oer_chips_esp32s31_hal::types::BasebandMode::Calibration,
            },
        ),
        (
            Step::EnableForcedDigitalGain,
            PhyBbMmioAction::SetForcedDigitalGain {
                gain: PhyForcedDigitalGain::Enabled,
            },
        ),
        (Step::DisableForcedDigitalGain, gain_off),
        (Step::FailureDisableForcedDigitalGain(failure), gain_off),
        (
            Step::RxTable(rx_table),
            PhyBbMmioAction::ConfigureRxTable {
                parameters: rx_table,
            },
        ),
        (
            Step::RxSaturationPrepare,
            PhyBbMmioAction::ConfigureRfRxSaturation {
                phase: PhyRfRxSaturationPhase::PrepareCheck,
            },
        ),
        (
            Step::RxSaturationFinalize,
            PhyBbMmioAction::ConfigureRfRxSaturation {
                phase: PhyRfRxSaturationPhase::Finalize,
            },
        ),
        (
            Step::RegisterInit(registers),
            PhyBbMmioAction::ConfigurePhyRegisters {
                parameters: registers,
            },
        ),
        (Step::UpdateAgc, PhyBbMmioAction::UpdateAgcRegisters),
        (
            Step::UpdatePostInit,
            PhyBbMmioAction::UpdatePostInitRegisters,
        ),
        (Step::EnableAgc, PhyBbMmioAction::EnableAgc),
        (Step::FailureEnableAgc(failure), PhyBbMmioAction::EnableAgc),
        (Step::SetIdleMode, idle),
        (Step::FailureSetIdle(failure), idle),
        (
            Step::ConfigureI2cTxRate,
            PhyBbMmioAction::ConfigureI2cTxRate,
        ),
        (
            Step::ConfigureTxPowerTracking,
            PhyBbMmioAction::ConfigureTxPowerTracking {
                tracking: PhyTxPowerTracking::Enabled,
            },
        ),
    ];
    let mut transition_state = crate::state::PhyState::default();
    let mut transition = super::PhyBbInitTransition::new();
    for (row, (step, expected)) in table.into_iter().enumerate() {
        transition.step = step;
        assert_eq!(
            transition.step_local(&mut transition_state).unwrap(),
            super::PhyBbInitLocalStep::External(super::PhyBbInitAction::Mmio(expected)),
            "row {row}"
        );
    }
}

/// Each Wi-Fi entry takes the fine pair of the population of its encoded
/// gain's bits 4..=9; a shared entry takes none.
#[test]
fn each_entry_takes_the_fine_pair_of_its_population() {
    use crate::rx::gain_calibration::{FINE_CODES, PhyRxGainTables};
    let mut fine = [[0_u16; 2]; FINE_CODES];
    for (code, pair) in (0_u16..).zip(fine.iter_mut()) {
        *pair = [0x10 + code, 0x20 + code];
    }
    let distinct = PhyRxGainTables {
        wifi_index_dc: [[1, 2]; 8],
        wifi_fine_dc: fine,
        shared_index_dc: [[3, 4]; 11],
    };
    let parameters = PhyRxGainMemoryParameters { wifi_auxiliary: 5 };
    let mut populations = [0_usize; 7];
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        let table = generate_phy_rx_gain_table(bank);
        let mut entry = super::PhyRxGainEntry::FIRST;
        loop {
            let population = ((entry.at(&table.words) >> 4) & 0x3f).count_ones() as usize;
            let code = population.min(FINE_CODES - 1);
            // A Wi-Fi entry sees its own code's pair in every place; a
            // shared one sees no fine pair at all.
            let expected = PhyRxGainTables {
                wifi_fine_dc: match bank {
                    PhyRxGainBank::Wifi => [fine[code]; FINE_CODES],
                    PhyRxGainBank::Shared => [[0; 2]; FINE_CODES],
                },
                ..distinct
            };
            assert_eq!(
                phy_generated_rx_gain_memory_entry(&distinct, parameters, bank, &table, entry),
                phy_generated_rx_gain_memory_entry(&expected, parameters, bank, &table, entry),
                "{bank:?} entry {}",
                entry.get()
            );
            if bank == PhyRxGainBank::Wifi {
                populations[population] += 1;
            }
            match entry.next() {
                Some(next) if entry.get() != table.last_index => entry = next,
                _ => break,
            }
        }
    }
    // Every fine code is taken by some Wi-Fi entry. No generated entry's
    // population passes the last code: the vendor's saturation is never
    // reached by the tables the generator makes.
    assert!(
        populations[..FINE_CODES]
            .iter()
            .all(|&entries| entries != 0)
    );
    assert!(
        populations[FINE_CODES..]
            .iter()
            .all(|&entries| entries == 0)
    );
}
