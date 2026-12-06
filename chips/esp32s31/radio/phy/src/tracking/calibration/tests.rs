use super::*;
use oer_chips_esp32s31_hal::radio::phy::{
    devices::{AnalogAsWritten, AnalogMaster, HostScript, PbusScript, PhyDevices, WifiBaseband},
    registers::journal::{HostIdle, RadioMemories, with_hardware},
};
use oer_tools_test_journal::AsWritten;
use std::vec::Vec;

const PARAMETERS: PhyCalibrationTrackingParameters = PhyCalibrationTrackingParameters {
    current_temperature: 50,
    common_reference_temperature: 20,
    transmit_reference_temperature: 20,

    threshold_override: None,
    current_channel: 11,
    channel_bandwidth: 1,
    crystal_selector: 0x31,
};

const RX_GAIN_OUTCOME: crate::rx::gain::PhyRxGainInitOutcome =
    crate::rx::gain::PhyRxGainInitOutcome {
        dc: Some(crate::rx::gain_calibration::PhyRxGainDcQuality::EMPTY),
        generated_tables: true,
        wifi_last_index: 69,
        shared_last_index: 75,
    };

const fn channel_outcome(
    channel: u16,
    cbw: u8,
    temperature: i16,
) -> crate::channel::PhyChipChannelOutcome {
    crate::channel::PhyChipChannelOutcome {
        channel,
        frequency_mhz: 2_407 + channel * 5,
        cbw,
        init_complete: cbw != 0,
        temperature: crate::analog::temperature::PhyTemperatureOutcome {
            temperature,
            sensor_index: 2,
            next_dac: 15,
            found_dac: 15,
        },
    }
}

const fn tx_dc_pwdet_outcome() -> crate::tx::dc_power_detector::PhyTxDcPwdetOutcome {
    crate::tx::dc_power_detector::PhyTxDcPwdetOutcome {
        dco: [[0x111; 4]; 3],
        total_measurements: 144,
    }
}

fn completion(action: PhyCalibrationTrackingAction) -> PhyCalibrationTrackingCompletion {
    match action {
        PhyCalibrationTrackingAction::ClearPbus => {
            PhyCalibrationTrackingCompletion::PbusClearCompleted(
                PhyCalibrationPbusClearCompletion {
                    outcome: crate::analog::pbus::PhyPbusClearOutcome::Cleared,
                },
            )
        }
        PhyCalibrationTrackingAction::CalibrateDcode => {
            PhyCalibrationTrackingCompletion::DcodeCompleted(PhyCalibrationDcodeCompletion {
                result: Ok(crate::analog::dcode::PhyDcodeOutcome { codes: [7; 8] }),
            })
        }
        PhyCalibrationTrackingAction::RecalibrateRxGain => {
            PhyCalibrationTrackingCompletion::RxGainRecalibrated(PhyCalibrationRxGainCompletion {
                result: Ok(RX_GAIN_OUTCOME),
            })
        }
        PhyCalibrationTrackingAction::RestoreChipChannel { channel, cbw } => {
            PhyCalibrationTrackingCompletion::ChipChannelRestored(PhyCalibrationChannelCompletion {
                result: Ok(channel_outcome(
                    channel,
                    cbw,
                    PARAMETERS.current_temperature,
                )),
            })
        }
        PhyCalibrationTrackingAction::SetForcedDigitalGain { gain } => {
            PhyCalibrationTrackingCompletion::ForcedDigitalGainSet { gain }
        }
        PhyCalibrationTrackingAction::AwaitSoftwareFrequencySettle => {
            PhyCalibrationTrackingCompletion::SoftwareFrequencySettled
        }
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl { mode } => {
            PhyCalibrationTrackingCompletion::HardwareFrequencyControlSet { mode }
        }
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled } => {
            PhyCalibrationTrackingCompletion::ForceTxRxCompleted(
                PhyCalibrationForceTxRxCompletion { enabled },
            )
        }
        PhyCalibrationTrackingAction::DisableWifiBaseband => {
            PhyCalibrationTrackingCompletion::WifiBasebandDisabled
        }
        PhyCalibrationTrackingAction::ConfigureBasebandChannel { cbw } => {
            PhyCalibrationTrackingCompletion::BasebandChannelConfigured { cbw }
        }
        PhyCalibrationTrackingAction::CalibrateTxDcPwdet => {
            PhyCalibrationTrackingCompletion::TxDcPwdetCalibrated(
                PhyCalibrationTxDcPwdetCompletion {
                    result: Ok(tx_dc_pwdet_outcome()),
                },
            )
        }
        PhyCalibrationTrackingAction::PublishWifiTxGain { channel } => {
            PhyCalibrationTrackingCompletion::TxGainPublished(PhyCalibrationTxGainCompletion {
                channel,
                published: true,
            })
        }
        PhyCalibrationTrackingAction::EnableMacBaseband => {
            PhyCalibrationTrackingCompletion::MacBasebandEnabled
        }
        PhyCalibrationTrackingAction::RestoreTxGainCompensation => {
            PhyCalibrationTrackingCompletion::TxGainCompensationRestored
        }
        PhyCalibrationTrackingAction::SetGrantProtect { enabled } => {
            PhyCalibrationTrackingCompletion::GrantProtectSet { enabled }
        }
        PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_) => {
            panic!("terminal action")
        }
    }
}

/// Consume the grant-protect edge the transition requests next.
fn grant(transition: &mut PhyCalibrationTrackingTransition, enabled: bool) {
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::SetGrantProtect { enabled }
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::GrantProtectSet { enabled })
        .unwrap();
}

/// A transition past its opening grant-protect acquisition, for tests that
/// drive the measurement branch directly.
fn admitted(parameters: PhyCalibrationTrackingParameters) -> PhyCalibrationTrackingTransition {
    let mut transition = PhyCalibrationTrackingTransition::new(parameters);
    if transition.action() == (PhyCalibrationTrackingAction::SetGrantProtect { enabled: true }) {
        transition
            .advance(PhyCalibrationTrackingCompletion::GrantProtectSet { enabled: true })
            .unwrap();
    }
    transition
}

fn run(parameters: PhyCalibrationTrackingParameters) -> Vec<PhyCalibrationTrackingAction> {
    let mut transition = PhyCalibrationTrackingTransition::new(parameters);
    let mut actions = Vec::new();
    for _ in 0..CALIBRATION_TRACKING_ACTION_LIMIT {
        let action = transition.action();
        actions.push(action);
        if matches!(
            action,
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_)
        ) {
            return actions;
        }
        transition.advance(completion(action)).unwrap();
    }
    panic!("calibration tracking exceeded its finite path")
}

/// Each grant-protect pair belongs to one branch: the common branch's pair
/// first, then the transmit branch's, and a terminal transition has none.
/// The PHY's RF-hold timing names its intervals by this branch.
#[test]
fn every_grant_protect_pair_belongs_to_one_branch() {
    let mut transition = PhyCalibrationTrackingTransition::new(PARAMETERS);
    let mut edges = Vec::new();
    for _ in 0..CALIBRATION_TRACKING_ACTION_LIMIT {
        let action = transition.action();
        if matches!(
            action,
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_)
        ) {
            assert_eq!(transition.branch(), None);
            break;
        }
        if let PhyCalibrationTrackingAction::SetGrantProtect { enabled } = action {
            edges.push((transition.branch(), enabled));
        }
        transition.advance(completion(action)).unwrap();
    }
    assert_eq!(
        edges,
        [
            (Some(PhyCalibrationTrackingBranch::Common), true),
            (Some(PhyCalibrationTrackingBranch::Common), false),
            (Some(PhyCalibrationTrackingBranch::Transmit), true),
            (Some(PhyCalibrationTrackingBranch::Transmit), false),
        ]
    );
}

#[test]
fn wifi_inclusive_threshold_runs_common_then_wifi_and_restores_every_guard() {
    let actions = run(PARAMETERS);
    assert_eq!(
        actions[0],
        PhyCalibrationTrackingAction::SetGrantProtect { enabled: true }
    );
    assert_eq!(
        actions[1],
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true }
    );
    assert_eq!(actions[2], PhyCalibrationTrackingAction::ClearPbus);
    assert_eq!(actions[3], PhyCalibrationTrackingAction::CalibrateDcode);
    assert!(
        actions.contains(&PhyCalibrationTrackingAction::RestoreChipChannel {
            channel: 11,
            cbw: 1,
        })
    );
    assert!(actions.contains(&PhyCalibrationTrackingAction::CalibrateTxDcPwdet));
    assert_eq!(
        actions[actions.len() - 3],
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    assert_eq!(
        actions[actions.len() - 2],
        PhyCalibrationTrackingAction::SetGrantProtect { enabled: false }
    );
    let PhyCalibrationTrackingAction::Complete(outcome) = actions[actions.len() - 1] else {
        panic!("missing terminal outcome")
    };
    assert!(outcome.common_updated);
    assert!(outcome.transmit_updated);
    assert_eq!(
        outcome.dcode,
        Some(crate::analog::dcode::PhyDcodeOutcome { codes: [7; 8] })
    );
    assert_eq!(outcome.rx_gain, Some(RX_GAIN_OUTCOME));
    assert_eq!(outcome.channel, Some(channel_outcome(11, 1, 50)));
    assert_eq!(outcome.wifi_tx_dc_pwdet, Some(tx_dc_pwdet_outcome()));
    assert_eq!(outcome.common_reference_temperature, 50);
    assert_eq!(outcome.transmit_reference_temperature, 50);
}

#[test]
fn transmit_due_alone_skips_common_and_publishes_the_wifi_gain() {
    let actions = run(PhyCalibrationTrackingParameters {
        common_reference_temperature: 50,
        transmit_reference_temperature: 0,

        ..PARAMETERS
    });
    assert_eq!(
        actions[0],
        PhyCalibrationTrackingAction::SetGrantProtect { enabled: true }
    );
    assert_eq!(
        actions[1],
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Calibration
        }
    );
    assert!(!actions.contains(&PhyCalibrationTrackingAction::CalibrateDcode));
    assert!(actions.contains(&PhyCalibrationTrackingAction::PublishWifiTxGain { channel: 11 }));
}

#[test]
fn below_threshold_completes_without_hardware_operations() {
    let actions = run(PhyCalibrationTrackingParameters {
        threshold_override: Some(31),
        ..PARAMETERS
    });
    assert_eq!(
        actions,
        [PhyCalibrationTrackingAction::Complete(
            PhyCalibrationTrackingOutcome {
                threshold: 31,
                common_reference_temperature: 20,
                transmit_reference_temperature: 20,

                common_updated: false,
                transmit_updated: false,
                dcode: None,
                rx_gain: None,
                channel: None,
                wifi_tx_dc_pwdet: None,
            }
        ),]
    );
}

#[test]
fn common_calibration_restores_gain_before_admitting_the_transmit_branch() {
    {
        for class_due in [false, true] {
            let reference = if class_due { 20 } else { 50 };
            let actions = run(PhyCalibrationTrackingParameters {
                transmit_reference_temperature: reference,

                ..PARAMETERS
            });
            let restored_channel = actions
                .iter()
                .position(|action| {
                    matches!(
                        action,
                        PhyCalibrationTrackingAction::RestoreChipChannel { .. }
                    )
                })
                .unwrap();
            assert_eq!(
                actions[restored_channel + 1],
                PhyCalibrationTrackingAction::EnableMacBaseband
            );
            assert_eq!(
                actions[restored_channel + 2],
                PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false }
            );
            assert_eq!(
                actions[restored_channel + 3],
                PhyCalibrationTrackingAction::RestoreTxGainCompensation
            );
            // The common branch withdraws its grant protection before the
            // transmit branch requests its own.
            assert_eq!(
                actions[restored_channel + 4],
                PhyCalibrationTrackingAction::SetGrantProtect { enabled: false }
            );
            if class_due {
                assert_eq!(
                    actions[restored_channel + 5],
                    PhyCalibrationTrackingAction::SetGrantProtect { enabled: true }
                );
                assert_eq!(
                    actions[restored_channel + 6],
                    PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
                        mode: BasebandMode::Calibration
                    }
                );
            } else {
                assert!(matches!(
                    actions[restored_channel + 5],
                    PhyCalibrationTrackingAction::Complete(_)
                ));
            }
            assert_eq!(
                actions
                    .iter()
                    .filter(|action| **action
                        == PhyCalibrationTrackingAction::RestoreTxGainCompensation)
                    .count(),
                if class_due { 2 } else { 1 }
            );
        }
    }
}

#[test]
fn wrong_completion_preserves_action_and_terminal_rejects_more_work() {
    let mut transition = admitted(PARAMETERS);
    assert_eq!(
        transition.advance(PhyCalibrationTrackingCompletion::MacBasebandEnabled),
        Err(PhyCalibrationTrackingTransitionError::WrongCompletion)
    );
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true }
    );
    while !matches!(
        transition.action(),
        PhyCalibrationTrackingAction::Complete(_)
    ) {
        transition.advance(completion(transition.action())).unwrap();
    }
    assert_eq!(
        transition.advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored),
        Err(PhyCalibrationTrackingTransitionError::AlreadyComplete)
    );
}

#[test]
fn external_lowering_owns_only_complete_direct_hardware_leaves() {
    let direct = [
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Calibration,
        },
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Idle,
        },
        PhyCalibrationTrackingAction::ConfigureBasebandChannel { cbw: 0 },
        PhyCalibrationTrackingAction::ConfigureBasebandChannel { cbw: 0x13 },
        PhyCalibrationTrackingAction::DisableWifiBaseband,
        PhyCalibrationTrackingAction::EnableMacBaseband,
        PhyCalibrationTrackingAction::RestoreTxGainCompensation,
    ];
    for action in direct {
        let binding = PhyCalibrationTrackingExternalBinding::lower(action).unwrap();
        let lowered = match &binding {
            PhyCalibrationTrackingExternalBinding::Register(binding) => binding.action(),
            PhyCalibrationTrackingExternalBinding::MacBaseband(binding) => binding.action(),
        };
        assert_eq!(lowered, action);
    }

    let unresolved = [
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::RecalibrateRxGain,
        PhyCalibrationTrackingAction::RestoreChipChannel {
            channel: 11,
            cbw: 1,
        },
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::CalibrateTxDcPwdet,
        PhyCalibrationTrackingAction::PublishWifiTxGain { channel: 11 },
        PhyCalibrationTrackingAction::Complete(PhyCalibrationTrackingOutcome {
            threshold: 30,
            common_reference_temperature: 20,
            transmit_reference_temperature: 20,

            common_updated: false,
            transmit_updated: false,
            dcode: None,
            rx_gain: None,
            channel: None,
            wifi_tx_dc_pwdet: None,
        }),
        PhyCalibrationTrackingAction::Failed(PhyCalibrationTrackingFailure::PbusClearTimedOut),
    ];
    for action in unresolved {
        assert_eq!(
            PhyCalibrationTrackingExternalBinding::lower(action),
            Err(PhyCalibrationTrackingBindingError::UnsupportedAction)
        );
    }
}

#[test]
fn force_txrx_parent_proof_requires_both_writes_and_timer_edges() {
    let mut transition = admitted(PhyCalibrationTrackingParameters {
        common_reference_temperature: 50,
        transmit_reference_temperature: 0,

        ..PARAMETERS
    });
    transition
        .advance(
            PhyCalibrationTrackingCompletion::HardwareFrequencyControlSet {
                mode: BasebandMode::Calibration,
            },
        )
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::AwaitSoftwareFrequencySettle
    );
    assert!(transition.begin_force_txrx().is_err());
    transition
        .advance(PhyCalibrationTrackingCompletion::SoftwareFrequencySettled)
        .unwrap();

    let child = transition.begin_force_txrx().unwrap();
    assert_eq!(child.parent_action(), transition.action());
    // The proof runs the force whole: the journal of the PBUS force's own
    // hold, over a PBUS idle at once.
    let devices = || {
        PhyDevices::new(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AsWritten,
        )
    };
    let mut log = oer_tools_test_journal::JournalLog::new(devices());
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let completion = with_hardware(&log, memories, |hardware| {
        child.run::<crate::RomShortDelay, _>(counter, hardware)
    })
    .unwrap();
    let mut hold = oer_tools_test_journal::JournalLog::new(devices());
    let memories = RadioMemories::new(&mut hold, 0);
    let counter = hold.time();
    with_hardware(&hold, memories, |hardware| {
        crate::analog::pbus::force_txrx::<crate::RomShortDelay, _>(
            counter,
            hardware,
            crate::analog::pbus::ForceTxRx::Hold,
        );
    })
    .unwrap();
    assert!(!hold.accesses().is_empty());
    assert_eq!(log.accesses(), hold.accesses());
    transition.advance(completion).unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::SetForcedDigitalGain {
            gain: PhyForcedDigitalGain::Enabled
        }
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::ForcedDigitalGainSet {
            gain: PhyForcedDigitalGain::Enabled,
        })
        .unwrap();
    assert_eq!(transition.action(), PhyCalibrationTrackingAction::ClearPbus);
}

#[test]
fn dcode_parent_proof_runs_the_dcode_whole_and_records_its_fault() {
    let mut transition = admitted(PARAMETERS);
    transition
        .advance(completion(PhyCalibrationTrackingAction::ForceTxRxOff {
            enabled: true,
        }))
        .unwrap();
    transition
        .advance(completion(PhyCalibrationTrackingAction::ClearPbus))
        .unwrap();

    // The proof runs the D-code whole, at the tracking's site: a frequency
    // never ready ends it with its fault and its record.
    use oer_chips_esp32s31_hal::radio::phy::devices::{FrequencyReadiness, FrequencySynthesizer};
    for (ready, done) in [
        (FrequencyReadiness::After(0), true),
        (FrequencyReadiness::Never, false),
    ] {
        let child = transition.begin_dcode().unwrap();
        // The hosts idle at once over analog registers that read zero
        // before their first write: the codes read zero.
        let mut devices = PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AtFirstRead),
                AnalogAsWritten::new(0),
            ),
            AsWritten,
        );
        devices.fe.frequency = FrequencySynthesizer::with_readiness(0, ready);
        let mut log = oer_tools_test_journal::JournalLog::new(devices);
        let memories = RadioMemories::new(&mut log, 0);
        let counter = log.time();
        let mut record = crate::record::PhyRecord::Clean;
        let completion = with_hardware(&log, memories, |hardware| {
            child.run::<crate::RomShortDelay, _>(counter, hardware, &mut record)
        })
        .expect("each memory holds its block's window");
        let PhyCalibrationTrackingCompletion::DcodeCompleted(PhyCalibrationDcodeCompletion {
            result,
        }) = completion
        else {
            panic!("the D-code's completion: {completion:?}");
        };
        if done {
            assert_eq!(result.map(|outcome| outcome.codes), Ok([0; 8]));
            assert_eq!(record, crate::record::PhyRecord::Clean);
        } else {
            assert_eq!(result, Err(crate::fault::PhyFault::FrequencyReady));
            assert_eq!(
                record.last().map(|last| (last.site, last.transaction)),
                Some((
                    crate::record::WaitSite::TrackingDcode,
                    crate::record::Transaction::FrequencyReady
                ))
            );
        }
    }
}

#[test]
fn dcode_failure_restores_gain_without_publishing_common_progress() {
    let mut transition = admitted(PARAMETERS);
    transition
        .advance(completion(PhyCalibrationTrackingAction::ForceTxRxOff {
            enabled: true,
        }))
        .unwrap();
    transition
        .advance(completion(PhyCalibrationTrackingAction::ClearPbus))
        .unwrap();
    let failure = crate::fault::PhyFault::FrequencyReady;
    transition
        .advance(PhyCalibrationTrackingCompletion::DcodeCompleted(
            PhyCalibrationDcodeCompletion {
                result: Err(failure),
            },
        ))
        .unwrap();
    // The failed common branch still leaves its force-TX/RX level.
    let release = PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false };
    assert_eq!(transition.action(), release);
    transition.advance(completion(release)).unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    // The shared failure tail closes the bracket the common branch opened:
    // the transmit branch never acquired the request.
    assert_eq!(
        transition.branch(),
        Some(PhyCalibrationTrackingBranch::Common)
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
        .unwrap();
    assert_eq!(
        transition.branch(),
        Some(PhyCalibrationTrackingBranch::Common)
    );
    grant(&mut transition, false);
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::Failed(PhyCalibrationTrackingFailure::Dcode(failure))
    );
}

#[test]
fn rx_gain_parent_proof_forces_dc_and_tables_through_complete_hardware_graph() {
    let mut transition = admitted(PARAMETERS);
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
    ] {
        assert_eq!(transition.action(), action);
        transition.advance(completion(action)).unwrap();
    }

    let child = transition
        .begin_rx_gain_recalibration(crate::rx::gain::PhyRxGainInitParameters {
            dc_calibrated: true,
            tables_initialized: true,
            dc: crate::rx::gain_calibration::PhyRxGainDcParameters {
                crystal_selector: 0x31,
                pbus_rx_path_value: 3,
                rx_saturation_detected: false,
            },
            memory: crate::calibration::baseband::PhyRxGainMemoryParameters {
                parameter_002: 3,
                wifi_auxiliary: 0,
            },
        })
        .unwrap();
    // The recalibration runs the whole graph: the DC calibration and the
    // tables' publication, whatever the state says was done.
    assert!(!child.parameters.dc_calibrated);
    assert!(!child.parameters.tables_initialized);
}

#[test]
fn channel_parent_proof_starts_the_complete_async_hardware_graph() {
    let mut transition = admitted(PARAMETERS);
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
        PhyCalibrationTrackingAction::RecalibrateRxGain,
    ] {
        assert_eq!(transition.action(), action);
        transition.advance(completion(action)).unwrap();
    }

    let state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let child = transition
        .begin_channel_restore(state.channel_parameters())
        .unwrap();
    assert_eq!(
        child.action(),
        crate::channel::PhyChipChannelAction::SetAgc { enabled: false }
    );
    assert!(matches!(
        child.lower_external(),
        Ok(crate::channel::PhyChipChannelExternalBinding::Mmio(_))
    ));
    assert!(child.commit().is_err());
}

#[test]
fn restored_channel_temperature_drives_following_class_threshold_and_references() {
    let mut transition = admitted(PhyCalibrationTrackingParameters {
        transmit_reference_temperature: 30,
        ..PARAMETERS
    });
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
        PhyCalibrationTrackingAction::RecalibrateRxGain,
    ] {
        transition.advance(completion(action)).unwrap();
    }
    transition
        .advance(PhyCalibrationTrackingCompletion::ChipChannelRestored(
            PhyCalibrationChannelCompletion {
                result: Ok(channel_outcome(11, 1, 60)),
            },
        ))
        .unwrap();
    transition
        .advance(PhyCalibrationTrackingCompletion::MacBasebandEnabled)
        .unwrap();
    transition
        .advance(completion(PhyCalibrationTrackingAction::ForceTxRxOff {
            enabled: false,
        }))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
        .unwrap();
    grant(&mut transition, false);
    grant(&mut transition, true);
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Calibration
        }
    );

    loop {
        let action = transition.action();
        if let PhyCalibrationTrackingAction::Complete(outcome) = action {
            assert_eq!(outcome.common_reference_temperature, 60);
            assert_eq!(outcome.transmit_reference_temperature, 60);
            assert_eq!(outcome.channel, Some(channel_outcome(11, 1, 60)));
            break;
        }
        transition.advance(completion(action)).unwrap();
    }
}

#[test]
fn restored_temperature_can_remove_tx_demand_without_committing_tx_reference() {
    let mut transition = admitted(PARAMETERS);
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
        PhyCalibrationTrackingAction::RecalibrateRxGain,
    ] {
        transition.advance(completion(action)).unwrap();
    }
    transition
        .advance(PhyCalibrationTrackingCompletion::ChipChannelRestored(
            PhyCalibrationChannelCompletion {
                result: Ok(channel_outcome(11, 1, 21)),
            },
        ))
        .unwrap();
    transition
        .advance(PhyCalibrationTrackingCompletion::MacBasebandEnabled)
        .unwrap();
    transition
        .advance(completion(PhyCalibrationTrackingAction::ForceTxRxOff {
            enabled: false,
        }))
        .unwrap();
    transition
        .advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
        .unwrap();
    grant(&mut transition, false);
    let PhyCalibrationTrackingAction::Complete(outcome) = transition.action() else {
        panic!("TX demand must be reevaluated after channel restoration");
    };
    assert!(outcome.common_updated);
    assert!(!outcome.transmit_updated);
    assert_eq!(outcome.common_reference_temperature, 21);
    assert_eq!(
        outcome.transmit_reference_temperature,
        PARAMETERS.transmit_reference_temperature
    );
    assert_eq!(
        outcome.transmit_reference_temperature,
        PARAMETERS.transmit_reference_temperature
    );
    assert!(outcome.wifi_tx_dc_pwdet.is_none());
}

#[test]
fn tx_dc_pwdet_parent_selects_the_complete_hardware_graph() {
    {
        let mut transition = admitted(PhyCalibrationTrackingParameters {
            common_reference_temperature: 50,
            ..PARAMETERS
        });
        while !matches!(
            transition.action(),
            PhyCalibrationTrackingAction::CalibrateTxDcPwdet
        ) {
            let action = transition.action();
            transition.advance(completion(action)).unwrap();
        }

        let state = crate::state::PhyState::new(crate::state::PhyConfig::production());
        let child = transition
            .begin_tx_dc_pwdet(state.tx_dc_pwdet_parameters())
            .unwrap();
        assert_eq!(child.parameters(), state.tx_dc_pwdet_parameters());
    }
}

#[test]
fn tx_gain_publication_captures_the_pending_dco() {
    {
        let mut transition = admitted(PhyCalibrationTrackingParameters {
            common_reference_temperature: 50,
            ..PARAMETERS
        });
        while !matches!(
            transition.action(),
            PhyCalibrationTrackingAction::CalibrateTxDcPwdet
        ) {
            let action = transition.action();
            transition.advance(completion(action)).unwrap();
        }
        transition
            .advance(PhyCalibrationTrackingCompletion::TxDcPwdetCalibrated(
                PhyCalibrationTxDcPwdetCompletion {
                    result: Ok(tx_dc_pwdet_outcome()),
                },
            ))
            .unwrap();

        let state = crate::state::PhyState::new(crate::state::PhyConfig::production());
        let binding = transition.begin_tx_gain_publication(&state).unwrap();
        assert_eq!(binding.action(), transition.action());
        let dco = 0x111;
        let expected_seed = [dco | (dco << 16); 6];
        assert_eq!(binding.publication.channel, PARAMETERS.current_channel);
        assert_eq!(binding.publication.image.unwrap().seed, expected_seed);

        // A publication on another channel is not this one's completion.
        let wrong = PhyCalibrationTxGainCompletion {
            channel: PARAMETERS.current_channel + 1,
            published: true,
        };
        assert_eq!(
            transition.advance(PhyCalibrationTrackingCompletion::TxGainPublished(wrong)),
            Err(PhyCalibrationTrackingTransitionError::WrongCompletion)
        );
    }
}

#[test]
fn tx_dc_pwdet_failure_runs_outer_force_frequency_and_gain_cleanup() {
    let mut transition = admitted(PhyCalibrationTrackingParameters {
        common_reference_temperature: 50,
        ..PARAMETERS
    });
    while !matches!(
        transition.action(),
        PhyCalibrationTrackingAction::CalibrateTxDcPwdet
    ) {
        let action = transition.action();
        transition.advance(completion(action)).unwrap();
    }
    let failure = crate::fault::PhyFault::Pbus;
    transition
        .advance(PhyCalibrationTrackingCompletion::TxDcPwdetCalibrated(
            PhyCalibrationTxDcPwdetCompletion {
                result: Err(failure),
            },
        ))
        .unwrap();
    for expected in [
        PhyCalibrationTrackingAction::SetForcedDigitalGain {
            gain: PhyForcedDigitalGain::Disabled,
        },
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false },
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Idle,
        },
        PhyCalibrationTrackingAction::RestoreTxGainCompensation,
        PhyCalibrationTrackingAction::SetGrantProtect { enabled: false },
    ] {
        assert_eq!(transition.action(), expected);
        transition.advance(completion(expected)).unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::Failed(PhyCalibrationTrackingFailure::TxDcPwdet(failure))
    );
}

#[test]
fn rx_gain_failure_restores_gain_without_publishing_common_progress() {
    let mut transition = admitted(PARAMETERS);
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
    ] {
        transition.advance(completion(action)).unwrap();
    }
    let failure = crate::fault::PhyFault::Pbus;
    transition
        .advance(PhyCalibrationTrackingCompletion::RxGainRecalibrated(
            PhyCalibrationRxGainCompletion {
                result: Err(failure),
            },
        ))
        .unwrap();
    // The failed common branch still leaves its force-TX/RX level.
    let release = PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false };
    assert_eq!(transition.action(), release);
    transition.advance(completion(release)).unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
        .unwrap();
    grant(&mut transition, false);
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::Failed(PhyCalibrationTrackingFailure::RxGain(failure))
    );
}

#[test]
fn class_pbus_timeout_restores_force_frequency_and_gain_before_failure() {
    let mut transition = admitted(PhyCalibrationTrackingParameters {
        common_reference_temperature: 50,
        transmit_reference_temperature: 0,

        ..PARAMETERS
    });
    transition
        .advance(
            PhyCalibrationTrackingCompletion::HardwareFrequencyControlSet {
                mode: BasebandMode::Calibration,
            },
        )
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::AwaitSoftwareFrequencySettle
    );
    assert!(transition.begin_force_txrx().is_err());
    transition
        .advance(PhyCalibrationTrackingCompletion::SoftwareFrequencySettled)
        .unwrap();
    transition
        .advance(PhyCalibrationTrackingCompletion::ForceTxRxCompleted(
            PhyCalibrationForceTxRxCompletion { enabled: true },
        ))
        .unwrap();

    transition
        .advance(PhyCalibrationTrackingCompletion::ForcedDigitalGainSet {
            gain: PhyForcedDigitalGain::Enabled,
        })
        .unwrap();
    // The clear runs whole over a PBUS that never finishes: its first force
    // test runs out and is recorded.
    let child = transition.begin_pbus_clear().unwrap();
    let mut record = crate::record::PhyRecord::Clean;
    let mut log = oer_tools_test_journal::JournalLog::new(PhyDevices::new(
        PbusScript::Idle(HostIdle::Never),
        WifiBaseband::Enabled,
        AsWritten,
    ));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let completion = with_hardware(&log, memories, |hardware| {
        child.run::<crate::RomShortDelay, _>(counter, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    transition.advance(completion).unwrap();
    assert_eq!(
        record.last().map(|last| last.site),
        Some(crate::record::WaitSite::TrackingPbusClear)
    );

    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::SetForcedDigitalGain {
            gain: PhyForcedDigitalGain::Disabled
        }
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::ForcedDigitalGainSet {
            gain: PhyForcedDigitalGain::Disabled,
        })
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false }
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::ForceTxRxCompleted(
            PhyCalibrationForceTxRxCompletion { enabled: false },
        ))
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Idle
        }
    );
    transition
        .advance(
            PhyCalibrationTrackingCompletion::HardwareFrequencyControlSet {
                mode: BasebandMode::Idle,
            },
        )
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    transition
        .advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
        .unwrap();
    grant(&mut transition, false);
    assert_eq!(
        transition.action(),
        PhyCalibrationTrackingAction::Failed(PhyCalibrationTrackingFailure::PbusClearTimedOut)
    );
    assert_eq!(
        transition.advance(PhyCalibrationTrackingCompletion::TxGainCompensationRestored),
        Err(PhyCalibrationTrackingTransitionError::AlreadyComplete)
    );
}

#[test]
fn failed_calibration_cannot_publish_partial_results_even_after_cleanup() {
    use crate::tracking::calibration::{
        PhyCalibrationDcodeCompletion, PhyCalibrationPbusClearCompletion,
        PhyCalibrationRxGainCompletion, PhyCalibrationTrackingAction as Action,
        PhyCalibrationTrackingCompletion as Completion, PhyCalibrationTrackingFailure,
    };
    use crate::tracking::parameters::{
        PhyParamTrackingCompletion, PhyParamTrackingPolicy, PhyParamTrackingTransition,
        PhyTrackingDiagnostics,
    };

    let policy = PhyParamTrackingPolicy {
        rfpll_cap_tracking_enabled: false,
        tracking_inhibited: false,
        rfpll_cap_tracking_threshold: None,
        calibration_tracking_threshold: None,
        diagnostics: PhyTrackingDiagnostics::Enabled,
        calibration_tracking_enabled: true,
        relaxed_power_tracking_threshold: false,
    };
    let mut parent = PhyParamTrackingTransition::new(policy);
    parent
        .advance(PhyParamTrackingCompletion::EnteredCritical)
        .unwrap();
    parent
        .advance(PhyParamTrackingCompletion::WifiI2cTracked {
            band_changed: false,
        })
        .unwrap();
    parent
        .advance(PhyParamTrackingCompletion::WifiTxPowerTracked {
            enabled: true,
            gain_updated: false,
        })
        .unwrap();
    let parent_action = parent.action();
    let mut state = crate::PhyState::new(crate::PhyConfig::production());
    state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 50,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    });
    let before = state.calibration_tracking_parameters(None);
    let mut child = parent.begin_calibration_tracking(&mut state).unwrap();
    assert_eq!(child.action(), Action::SetGrantProtect { enabled: true });
    child
        .advance(completion(Action::SetGrantProtect { enabled: true }))
        .unwrap();
    assert_eq!(child.action(), Action::ForceTxRxOff { enabled: true });
    child
        .advance(completion(Action::ForceTxRxOff { enabled: true }))
        .unwrap();
    assert_eq!(child.action(), Action::ClearPbus);
    child
        .advance(Completion::PbusClearCompleted(
            PhyCalibrationPbusClearCompletion {
                outcome: crate::analog::pbus::PhyPbusClearOutcome::Cleared,
            },
        ))
        .unwrap();
    child
        .advance(Completion::DcodeCompleted(PhyCalibrationDcodeCompletion {
            result: Ok(crate::analog::dcode::PhyDcodeOutcome { codes: [7; 8] }),
        }))
        .unwrap();
    let failure = crate::fault::PhyFault::Pbus;
    child.advance(Completion::WifiBasebandDisabled).unwrap();
    child
        .advance(Completion::RxGainRecalibrated(
            PhyCalibrationRxGainCompletion {
                result: Err(failure),
            },
        ))
        .unwrap();

    // Cleanup is still pending; the partially completed common branch cannot commit.
    let mut child = child.commit().unwrap_err();
    assert_eq!(child.action(), Action::ForceTxRxOff { enabled: false });
    child
        .advance(completion(Action::ForceTxRxOff { enabled: false }))
        .unwrap();
    let mut child = child.commit().unwrap_err();
    assert_eq!(child.action(), Action::RestoreTxGainCompensation);
    assert_eq!(child.state().calibration_tracking_parameters(None), before);
    child
        .advance(Completion::TxGainCompensationRestored)
        .unwrap();
    let mut child = child.commit().unwrap_err();
    assert_eq!(child.action(), Action::SetGrantProtect { enabled: false });
    child
        .advance(Completion::GrantProtectSet { enabled: false })
        .unwrap();
    // Completing cleanup is not a successful calibration proof either.
    let child = child.commit().unwrap_err();
    assert_eq!(
        child.action(),
        Action::Failed(PhyCalibrationTrackingFailure::RxGain(failure))
    );
    assert_eq!(child.state().calibration_tracking_parameters(None), before);
    assert_eq!(parent.action(), parent_action);
}

#[test]
fn zero_threshold_runs_both_branches_without_changing_temperature() {
    let actions = run(PhyCalibrationTrackingParameters {
        current_temperature: 50,
        common_reference_temperature: 50,
        transmit_reference_temperature: 50,

        threshold_override: Some(0),
        ..PARAMETERS
    });
    let PhyCalibrationTrackingAction::Complete(outcome) = actions[actions.len() - 1] else {
        panic!("missing terminal outcome")
    };
    assert!(outcome.common_updated);
    assert!(outcome.transmit_updated);
    assert_eq!(outcome.common_reference_temperature, 50);
    assert_eq!(outcome.transmit_reference_temperature, 50);
    assert!(outcome.dcode.is_some());
    assert!(outcome.rx_gain.is_some());
    assert!(outcome.channel.is_some());
    assert!(outcome.wifi_tx_dc_pwdet.is_some());
}

#[test]
fn the_longest_path_fills_the_driver_action_bound() {
    let actions = run(PhyCalibrationTrackingParameters {
        threshold_override: Some(0),
        ..PARAMETERS
    });
    assert!(matches!(
        actions.last(),
        Some(PhyCalibrationTrackingAction::Complete(_))
    ));
    assert_eq!(
        actions.len(),
        usize::from(CALIBRATION_TRACKING_ACTION_LIMIT)
    );
}

#[test]
fn each_measurement_branch_disables_wifi_baseband_before_its_children() {
    let actions = run(PARAMETERS);
    let boundaries: Vec<_> = actions
        .windows(3)
        .filter(|window| window[1] == PhyCalibrationTrackingAction::DisableWifiBaseband)
        .collect();
    assert_eq!(boundaries.len(), 2);
    assert_eq!(
        boundaries[0],
        &[
            PhyCalibrationTrackingAction::CalibrateDcode,
            PhyCalibrationTrackingAction::DisableWifiBaseband,
            PhyCalibrationTrackingAction::RecalibrateRxGain,
        ]
    );
    assert_eq!(
        boundaries[1],
        &[
            PhyCalibrationTrackingAction::ClearPbus,
            PhyCalibrationTrackingAction::DisableWifiBaseband,
            PhyCalibrationTrackingAction::ConfigureBasebandChannel { cbw: 0 },
        ]
    );
}

#[test]
fn nested_gain_children_force_again_when_leaving_the_transmit_pair_level() {
    let actions = run(PARAMETERS);
    let force = PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true };
    let publication = PhyCalibrationTrackingAction::PublishWifiTxGain { channel: 11 };
    let index = actions.iter().position(|a| *a == publication).unwrap();
    assert_eq!(actions[index + 1], force);
    // Common pair, transmit pair, and one re-force by the gain child.
    assert_eq!(actions.iter().filter(|a| **a == force).count(), 3);
    assert_eq!(
        actions
            .iter()
            .filter(|a| **a == PhyCalibrationTrackingAction::ForceTxRxOff { enabled: false })
            .count(),
        2
    );
}

/// `phy_cal_param_track` brackets each measurement branch separately: the
/// common branch from its first TX/RX force through its gain-compensation
/// restore, and the transmit branch from hardware frequency disable through
/// the final restore.
#[test]
fn grant_protection_brackets_each_measurement_branch_like_the_vendor() {
    let actions = run(PARAMETERS);
    let grants: Vec<(usize, bool)> = actions
        .iter()
        .enumerate()
        .filter_map(|(index, action)| match action {
            PhyCalibrationTrackingAction::SetGrantProtect { enabled } => Some((index, *enabled)),
            _ => None,
        })
        .collect();
    assert_eq!(
        grants
            .iter()
            .map(|(_, enabled)| *enabled)
            .collect::<Vec<_>>(),
        [true, false, true, false]
    );
    let [
        (common_start, _),
        (common_end, _),
        (class_start, _),
        (class_end, _),
    ] = grants[..]
    else {
        unreachable!()
    };
    assert_eq!(
        actions[common_start + 1],
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true }
    );
    assert_eq!(
        actions[common_end - 1],
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    assert_eq!(class_start, common_end + 1);
    assert_eq!(
        actions[class_start + 1],
        PhyCalibrationTrackingAction::SetHardwareFrequencyControl {
            mode: BasebandMode::Calibration
        }
    );
    assert_eq!(
        actions[class_end - 1],
        PhyCalibrationTrackingAction::RestoreTxGainCompensation
    );
    assert!(matches!(
        actions[class_end + 1],
        PhyCalibrationTrackingAction::Complete(_)
    ));
}

/// Every action of a complete pass with both classes, mapped to its RF-hold
/// edge, gives balanced intervals: one common and one transmit grant-protect
/// bracket, every Wi-Fi baseband-off window closed, and no edge at the
/// terminal action.
#[test]
fn a_complete_pass_maps_to_balanced_rf_hold_intervals() {
    use crate::tracking::observation::{Operation, Recorder, calibration_hold_edge};

    let mut transition = PhyCalibrationTrackingTransition::new(PARAMETERS);
    let mut recorder = Recorder::default();
    let mut now = 0;
    for _ in 0..CALIBRATION_TRACKING_ACTION_LIMIT {
        let action = transition.action();
        now += 10;
        if matches!(
            action,
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_)
        ) {
            assert_eq!(calibration_hold_edge(action, transition.branch()), None);
            break;
        }
        if let Some((operation, event)) = calibration_hold_edge(action, transition.branch()) {
            recorder.observe(operation, event, now);
        }
        transition.advance(completion(action)).unwrap();
    }
    let report = recorder.report();
    assert!(!report.invalid);
    for operation in [
        Operation::GrantProtectCommon,
        Operation::GrantProtectTransmit,
    ] {
        let timing = report.timing(operation);
        assert_eq!((timing.started, timing.completed), (1, 1), "{operation:?}");
    }
    let baseband = report.timing(Operation::WifiBasebandOff);
    assert!(baseband.completed >= 2);
    assert_eq!(baseband.started, baseband.completed);
}

/// The completion of another value than the step asks: the force's other
/// direction, another channel or width, another channel's gain. Each is
/// refused and leaves the step where it was.
fn wrong_twins(action: PhyCalibrationTrackingAction) -> Vec<PhyCalibrationTrackingCompletion> {
    match action {
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled } => {
            std::vec![PhyCalibrationTrackingCompletion::ForceTxRxCompleted(
                PhyCalibrationForceTxRxCompletion { enabled: !enabled },
            )]
        }
        PhyCalibrationTrackingAction::ConfigureBasebandChannel { cbw } => {
            std::vec![
                PhyCalibrationTrackingCompletion::BasebandChannelConfigured {
                    cbw: cbw.wrapping_add(1),
                }
            ]
        }
        PhyCalibrationTrackingAction::RestoreChipChannel { channel, cbw } => [
            (channel.wrapping_add(1), cbw),
            (channel, cbw.wrapping_add(1)),
        ]
        .map(|(channel, cbw)| {
            PhyCalibrationTrackingCompletion::ChipChannelRestored(PhyCalibrationChannelCompletion {
                result: Ok(channel_outcome(
                    channel,
                    cbw,
                    PARAMETERS.current_temperature,
                )),
            })
        })
        .to_vec(),
        PhyCalibrationTrackingAction::PublishWifiTxGain { channel } => {
            std::vec![PhyCalibrationTrackingCompletion::TxGainPublished(
                PhyCalibrationTxGainCompletion {
                    channel: channel.wrapping_add(1),
                    published: true,
                },
            )]
        }
        _ => Vec::new(),
    }
}

/// Along the whole run of both branches, every step refuses a completion
/// of another value and moves on its own.
#[test]
fn each_step_refuses_a_completion_of_another_value_and_moves_on_its_own() {
    let mut transition = PhyCalibrationTrackingTransition::new(PARAMETERS);
    let mut refused = 0;
    for _ in 0..CALIBRATION_TRACKING_ACTION_LIMIT {
        let action = transition.action();
        if matches!(
            action,
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_)
        ) {
            break;
        }
        for wrong in wrong_twins(action) {
            assert_eq!(
                transition.advance(wrong),
                Err(PhyCalibrationTrackingTransitionError::WrongCompletion),
                "{action:?}: {wrong:?}"
            );
            assert_eq!(transition.action(), action);
            refused += 1;
        }
        transition.advance(completion(action)).unwrap();
        assert_ne!(transition.action(), action, "{action:?} moves on");
    }
    // Five force edges (the common force and release, the transmit force,
    // reassertion and release), the channel's two, the two widths and the
    // gain's channel.
    assert_eq!(refused, 10);
}

/// A run with only the transmit branch due holds its grant pair in the
/// transmit branch from its very first step.
#[test]
fn a_transmit_branch_alone_holds_its_grant_pair_in_the_transmit_branch() {
    let mut transition = PhyCalibrationTrackingTransition::new(PhyCalibrationTrackingParameters {
        common_reference_temperature: 50,
        transmit_reference_temperature: 0,
        ..PARAMETERS
    });
    let mut edges = Vec::new();
    for _ in 0..CALIBRATION_TRACKING_ACTION_LIMIT {
        let action = transition.action();
        if matches!(
            action,
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_)
        ) {
            break;
        }
        if let PhyCalibrationTrackingAction::SetGrantProtect { enabled } = action {
            edges.push((transition.branch(), enabled));
        }
        transition.advance(completion(action)).unwrap();
    }
    assert_eq!(
        edges,
        [
            (Some(PhyCalibrationTrackingBranch::Transmit), true),
            (Some(PhyCalibrationTrackingBranch::Transmit), false),
        ]
    );
}

/// The tracking's channel child at its parent's channel, driven to its end
/// with each completion of the channel's own tests; `temperature` answers
/// its sensor. Its commit before the end returns it.
fn channel_child(
    temperature: Result<crate::analog::temperature::PhyTemperatureOutcome, crate::fault::PhyFault>,
) -> PhyCalibrationTrackingCompletion {
    let mut transition = admitted(PARAMETERS);
    for action in [
        PhyCalibrationTrackingAction::ForceTxRxOff { enabled: true },
        PhyCalibrationTrackingAction::ClearPbus,
        PhyCalibrationTrackingAction::CalibrateDcode,
        PhyCalibrationTrackingAction::DisableWifiBaseband,
        PhyCalibrationTrackingAction::RecalibrateRxGain,
    ] {
        transition.advance(completion(action)).unwrap();
    }
    let state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut child = transition
        .begin_channel_restore(state.channel_parameters())
        .unwrap();
    for _ in 0..200 {
        if child.is_terminal() {
            return child.commit().expect("a terminal child commits");
        }
        let action = child.action();
        let next = match action {
            crate::channel::PhyChipChannelAction::Temperature => {
                crate::channel::PhyChipChannelCompletion::Temperature(temperature)
            }
            _ => crate::channel::tests::direct_completion(action, true),
        };
        child.advance(next).unwrap();
        assert!(
            child.action() != action || child.is_terminal(),
            "{action:?} moves on"
        );
    }
    panic!("the channel child ends within its steps")
}

#[test]
fn the_channel_child_commits_its_outcome_at_the_parent_s_channel() {
    let PhyCalibrationTrackingCompletion::ChipChannelRestored(PhyCalibrationChannelCompletion {
        result: Ok(outcome),
    }) = channel_child(Ok(crate::analog::temperature::PhyTemperatureOutcome {
        temperature: 35,
        sensor_index: 2,
        next_dac: 15,
        found_dac: 15,
    }))
    else {
        panic!("the channel restored")
    };
    assert_eq!(
        (
            outcome.channel,
            outcome.cbw,
            outcome.temperature.temperature
        ),
        (PARAMETERS.current_channel, PARAMETERS.channel_bandwidth, 35)
    );
}

#[test]
fn the_channel_child_commits_its_failure() {
    assert!(matches!(
        channel_child(Err(crate::fault::PhyFault::TemperatureDac)),
        PhyCalibrationTrackingCompletion::ChipChannelRestored(PhyCalibrationChannelCompletion {
            result: Err(_),
        })
    ));
}

/// The forced digital gain's binding writes both gains at -120 through
/// the HAL's force, enabled or disabled.
///
/// SOURCE: BLOB_LIBPHY_CALIBRATION_20260907 (`phy_force_dig_gain`); the
/// gains -120 are the binding's own (`calibration.rs`), no evidence record
/// names the tracking's arguments.
#[test]
fn the_forced_gain_s_binding_writes_both_gains_at_minus_120() {
    for gain in [
        PhyForcedDigitalGain::Enabled,
        PhyForcedDigitalGain::Disabled,
    ] {
        let devices = || {
            PhyDevices::new(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
                AsWritten,
            )
        };
        let mut bound = oer_tools_test_journal::JournalLog::new(devices());
        let memories = RadioMemories::new(&mut bound, 0);
        let PhyCalibrationTrackingExternalBinding::Register(binding) =
            PhyCalibrationTrackingExternalBinding::lower(
                PhyCalibrationTrackingAction::SetForcedDigitalGain { gain },
            )
            .unwrap()
        else {
            panic!("a register binding")
        };
        let completion = with_hardware(&bound, memories, |hardware| {
            binding.execute_target(hardware)
        })
        .unwrap();
        assert_eq!(
            completion,
            PhyCalibrationTrackingCompletion::ForcedDigitalGainSet { gain }
        );
        let mut vendor = oer_tools_test_journal::JournalLog::new(devices());
        let memories = RadioMemories::new(&mut vendor, 0);
        with_hardware(&vendor, memories, |hardware| {
            oer_chips_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
                hardware, gain, -120, -120,
            );
        })
        .unwrap();
        assert_eq!(bound.accesses(), vendor.accesses());
    }
}
