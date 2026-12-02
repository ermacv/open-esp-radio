//! Target execution for whole-PHY close and retained-wake transactions.

use super::{
    HARDWARE_EDGE_LIMIT, Kind, PhyInitializationAccess, PhyShortDelay, PhyState,
    PhyTargetPortError, PhyTemperatureAction, PhyTemperatureExternalBinding,
    PhyTemperatureTransition, RF_OPERATION_LIMIT, SharedPhyAccess, TargetCompleter, delay,
    write_i2c_direct,
};
use crate::lifecycle::{PhyRfCloseOperation, drive_rf_close};

/// Why the current-vendor temperature observation that immediately precedes
/// RF close failed.
///
/// Failure precedes every shutdown mutation, so the caller may retain and
/// retry its powered-idle owner. The observation updates only source-owned
/// temperature state and acquisition provenance.
pub(crate) enum PhyRfCloseTemperatureFailure {
    /// The transition rejected state after every issued hardware transaction
    /// had completed, so the powered-idle owner remains usable.
    Recoverable(PhyTargetPortError),
    /// An I2C command may still be active or partially observed. Reusing the
    /// physical epoch without reset would invent a completion boundary.
    HardwareAmbiguous(PhyTargetPortError),
}

const fn preclose_i2c_failure(error: PhyTargetPortError) -> PhyRfCloseTemperatureFailure {
    PhyRfCloseTemperatureFailure::HardwareAmbiguous(error)
}

pub(super) async fn observe_temperature_with_hal<P, D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    platform: &mut P,
    registers: &mut impl SharedPhyAccess,
    state: &mut PhyState,
) -> Result<(), PhyRfCloseTemperatureFailure> {
    let started = Some(timer.now().as_micros());
    let mut transition = PhyTemperatureTransition::new();
    for _ in 0..RF_OPERATION_LIMIT {
        match transition.action() {
            PhyTemperatureAction::Complete(outcome) => {
                state.apply_observed_temperature_outcome(
                    outcome,
                    started,
                    Some(timer.now().as_micros()),
                );
                return Ok(());
            }
            PhyTemperatureAction::Failed(_) => {
                return Err(PhyRfCloseTemperatureFailure::Recoverable(
                    PhyTargetPortError::HardwareInvariant,
                ));
            }
            action => {
                let binding = PhyTemperatureExternalBinding::lower(action).map_err(|_| {
                    PhyRfCloseTemperatureFailure::Recoverable(PhyTargetPortError::UnexpectedBinding)
                })?;
                let completion = TargetCompleter::<D, _>::new(timer)
                    .complete_temperature(binding, platform, registers)
                    .await
                    .map_err(preclose_i2c_failure)?;
                transition.advance(completion).map_err(|_| {
                    PhyRfCloseTemperatureFailure::Recoverable(PhyTargetPortError::UnexpectedBinding)
                })?;
            }
        }
    }
    Err(PhyRfCloseTemperatureFailure::Recoverable(
        PhyTargetPortError::RfOperationLimit,
    ))
}

pub(super) fn execute_rf_close_with_hal<
    D: PhyShortDelay,
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl SharedPhyAccess,
) -> Result<(), PhyTargetPortError> {
    drive_rf_close(|operation| execute_rf_close_step::<D, C>(clock, registers, operation))
}

/// One edge of `phy_close_rf`. Only the analog write can miss its bound.
pub(super) fn execute_rf_close_step<
    D: PhyShortDelay,
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl SharedPhyAccess,
    operation: PhyRfCloseOperation,
) -> Result<(), PhyTargetPortError> {
    match operation {
        // The current ESP32-S31 library installs empty critical-section
        // callbacks. Preserve the boundaries in the graph without
        // inventing a CPU interrupt lock as an RF ownership proof.
        PhyRfCloseOperation::EnterCritical | PhyRfCloseOperation::ExitCritical => {}
        PhyRfCloseOperation::DisableHardwareFrequencyControl => {
            oer_chips_esp32s31_hal::radio::phy::frequency::set_hardware_control(
                registers,
                oer_chips_esp32s31_hal::types::PhyFrequencyControl::Software,
            );
        }
        PhyRfCloseOperation::SettleOneMicrosecond => {
            D::settle(clock, crate::executor::wait::SETTLE_ONE_MICRO);
        }
        PhyRfCloseOperation::DisableAgc => {
            oer_chips_esp32s31_hal::radio::phy::agc::disable(registers);
        }
        PhyRfCloseOperation::ClearBasebandControl => {
            oer_chips_esp32s31_hal::radio::phy::clock::clear_rf_baseband_control(registers);
        }
        PhyRfCloseOperation::WriteI2c { address, value } => {
            write_i2c_direct(clock, registers, address, value)?;
        }
        PhyRfCloseOperation::PowerOffRfCircuits => {
            oer_chips_esp32s31_hal::radio::phy::analog_i2c::power_off_rf_circuits(registers);
        }
        PhyRfCloseOperation::ClearImmediateClockPower => {
            // The vendor writes 0 to `PMU.IMM_HP_CK_POWER_0` here
            // (SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907). Every field
            // of that register is write-trigger by the PMU header
            // (S31_PMU_HEADERS), so a write of zero starts no action:
            // the step writes nothing.
        }
        PhyRfCloseOperation::CloseFrontendBasebandClocks => {
            oer_chips_esp32s31_hal::radio::phy::clock::close_frontend_baseband(registers);
        }
        PhyRfCloseOperation::EnableBbpllCalibration => {
            oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
                registers,
                oer_chips_esp32s31_hal::types::PhyBbpllCalibration::Enabled,
            );
        }
    }
    Ok(())
}

async fn drive_wake_i2c_configuration<D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    operation: oer_chips_esp32s31_hal::radio::phy::i2c::PhyI2cConfigurationOperation,
) -> Result<(), PhyTargetPortError> {
    use oer_chips_esp32s31_hal::radio::phy::i2c::{
        PhyI2cConfigurationAction, PhyI2cConfigurationError, PhyI2cConfigurationObservation,
        PhyI2cConfigurationTransaction,
    };

    let mut transaction = PhyI2cConfigurationTransaction::new(operation);
    for _ in 0..RF_OPERATION_LIMIT {
        match transaction.action() {
            PhyI2cConfigurationAction::StartCommand => {
                match oer_chips_esp32s31_hal::radio::phy::i2c::start_configuration(
                    &mut transaction,
                    registers,
                ) {
                    Ok(()) => {}
                    Err(PhyI2cConfigurationError::BusyAtStart) => {
                        delay::<D, _>(timer, Kind::BusBusy, 1).await?;
                    }
                    Err(_) => return Err(PhyTargetPortError::UnexpectedBinding),
                }
            }
            PhyI2cConfigurationAction::AwaitCompletionEdge => {
                delay::<D, _>(timer, Kind::Completion, 1).await?;
                match oer_chips_esp32s31_hal::radio::phy::i2c::observe_configuration(
                    &mut transaction,
                    registers,
                ) {
                    Ok(PhyI2cConfigurationObservation::StillPending)
                    | Ok(PhyI2cConfigurationObservation::EdgeConsumed) => {}
                    Err(_) => return Err(PhyTargetPortError::UnexpectedBinding),
                }
            }
            PhyI2cConfigurationAction::Complete => return Ok(()),
        }
    }
    Err(PhyTargetPortError::RfOperationLimit)
}

pub(crate) fn reset_wake_i2c_master<
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> Result<(), PhyTargetPortError> {
    use oer_chips_esp32s31_hal::radio::phy::i2c::{
        Host, pulse_master_reset, sample_master_reset_busy,
    };

    for host in [Host::Host0, Host::Host1] {
        if !sample_master_reset_busy(registers, host) {
            continue;
        }
        pulse_master_reset(registers, host);
        let idle =
            crate::executor::wait::poll::bounded::<core::convert::Infallible, _>(clock, || {
                Ok(!sample_master_reset_busy(registers, host))
            })
            .unwrap_or_else(|never| match never {});
        if !idle {
            return Err(PhyTargetPortError::HardwareEdgeTimedOut);
        }
    }
    Ok(())
}

fn open_wake_i2c_power<
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> Result<(), PhyTargetPortError> {
    use crate::analog::i2c::{
        OpenI2cXpdAction, OpenI2cXpdCompletion, OpenI2cXpdOutcome, OpenI2cXpdTransition,
    };
    let mut transition = OpenI2cXpdTransition::new(false);
    for _ in 0..RF_OPERATION_LIMIT {
        let completion = match transition.action() {
            OpenI2cXpdAction::ConfigurePowerAndPulse => {
                crate::analog::i2c::configure_open_i2c_power_and_pulse(registers);
                OpenI2cXpdCompletion::PowerAndPulseConfigured {
                    started_at_cycle:
                        oer_chips_esp32s31_hal::radio::phy::prelude::sample_sdm_deadline_counter(
                            registers,
                        ),
                }
            }
            OpenI2cXpdAction::CheckSdmDeadline {
                started_at_cycle,
                maximum_cycles,
            } => {
                let current =
                    oer_chips_esp32s31_hal::radio::phy::prelude::sample_sdm_deadline_counter(
                        registers,
                    );
                OpenI2cXpdCompletion::DeadlineObserved {
                    expired: current.wrapping_sub(started_at_cycle) > maximum_cycles,
                }
            }
            OpenI2cXpdAction::ReadSdmSample { address } => OpenI2cXpdCompletion::SdmSample(
                crate::target_executor::read_i2c_direct(clock, registers, address)?,
            ),
            OpenI2cXpdAction::Complete(OpenI2cXpdOutcome::Stable) => return Ok(()),
            OpenI2cXpdAction::Complete(OpenI2cXpdOutcome::TimedOut) => {
                return Err(PhyTargetPortError::HardwareEdgeTimedOut);
            }
            OpenI2cXpdAction::ConfigurePreDelay | OpenI2cXpdAction::DelayMicros(_) => {
                return Err(PhyTargetPortError::UnexpectedBinding);
            }
        };
        transition
            .advance(completion)
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
    }
    Err(PhyTargetPortError::RfOperationLimit)
}

pub(super) fn publish_wake_frequency_i2c<
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    front_end_parameter_bit: bool,
) -> Result<(), PhyTargetPortError> {
    use crate::analog::frequency::{
        PhyFrequencyI2cAction, PhyFrequencyI2cCompletion, PhyFrequencyI2cRequest,
        PhyFrequencyI2cTransition,
    };
    let mut transition = PhyFrequencyI2cTransition::new(PhyFrequencyI2cRequest::retained_wake(
        front_end_parameter_bit,
    ));
    for _ in 0..RF_OPERATION_LIMIT {
        let completion = match transition.action() {
            PhyFrequencyI2cAction::WriteMasked { value } => {
                crate::target_executor::write_i2c_field_direct(clock, registers, value)?;
                PhyFrequencyI2cCompletion::MaskedWrite {
                    field: value.field(),
                }
            }
            PhyFrequencyI2cAction::ReadByte { address } => {
                let value = crate::target_executor::read_i2c_direct(clock, registers, address)?;
                PhyFrequencyI2cCompletion::ByteRead { address, value }
            }
            PhyFrequencyI2cAction::ConfigureNumberAddresses(addresses) => {
                oer_chips_esp32s31_hal::radio::phy::frequency::configure_i2c_number_addresses(
                    registers, addresses,
                );
                PhyFrequencyI2cCompletion::NumberAddressesConfigured(addresses)
            }
            PhyFrequencyI2cAction::Complete(_) => return Ok(()),
            PhyFrequencyI2cAction::WriteMemory { .. } => {
                return Err(PhyTargetPortError::UnexpectedBinding);
            }
        };
        transition
            .advance(completion)
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
    }
    Err(PhyTargetPortError::RfOperationLimit)
}

/// Execute current-vendor retained RF wake against the existing registered
/// calibration state, through any route's shared-PHY borrow.
///
/// The parent transition enforces exact child order. Every child is finite;
/// completion is published only after frequency control, BBPLL, force-TX/RX
/// and baseband mode have all returned to their operational values.
pub(super) async fn execute_rf_wake_with_hal<D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    registers: &mut impl PhyInitializationAccess,
    state: &mut PhyState,
) -> Result<(), PhyTargetPortError> {
    use crate::lifecycle::{PhyRfWakeAction, PhyRfWakeCompletion, PhyRfWakeOperation};
    use oer_chips_esp32s31_hal::radio::phy::i2c::{PhyAdcRate, PhyI2cConfigurationOperation};

    let init_parameters = state.rf_init_parameter_snapshot();
    let channel_parameters = state.channel_parameters();
    let channel = state.current_wifi_channel();
    let cbw = state.current_wifi_channel_bandwidth();
    let frequency_index = crate::analog::frequency::phy_frequency_channel_index(channel);
    let frequency_mhz = crate::channel::channel_to_frequency(channel);
    let tx_cap = crate::channel::retained_tx_cap_value(channel, channel_parameters.tx_capacitance);
    let register_parameters = state.register_init_parameters();
    let frequency_control = state.channel_frequency_control();
    let mut transition = crate::lifecycle::PhyRfWakeTransition::new();

    for _ in 0..RF_OPERATION_LIMIT {
        let PhyRfWakeAction::Execute(operation) = transition.action() else {
            return Ok(());
        };
        {
            match operation {
                PhyRfWakeOperation::SetBasebandMode { mode } => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
                        registers, mode,
                    );
                }
                PhyRfWakeOperation::ForceTxRxOff { enabled } => {
                    crate::analog::pbus::force_txrx::<D, _>(
                        timer,
                        registers,
                        if enabled {
                            crate::analog::pbus::ForceTxRx::Hold
                        } else {
                            crate::analog::pbus::ForceTxRx::Release
                        },
                    );
                }
                PhyRfWakeOperation::SetHardwareFrequencyControl { control } => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::set_hardware_control(
                        registers, control,
                    );
                }
                PhyRfWakeOperation::ResetI2cMaster => reset_wake_i2c_master(timer, registers)?,
                PhyRfWakeOperation::OpenFrontendBasebandClocks => {
                    registers.open_frontend_baseband_internal_clocks();
                    oer_chips_esp32s31_hal::radio::phy::analog_i2c::enable_frontend_baseband_power(
                        registers,
                    );
                }
                PhyRfWakeOperation::SetBbpllCalibration { calibration } => {
                    oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
                        registers,
                        calibration,
                    );
                }
                PhyRfWakeOperation::ConfigureBiasRegisters => {
                    drive_wake_i2c_configuration::<D>(
                        timer,
                        registers,
                        PhyI2cConfigurationOperation::BiasRegisters,
                    )
                    .await?;
                }
                PhyRfWakeOperation::PowerTemperatureSensor => {
                    oer_chips_esp32s31_hal::radio::phy::temperature::acquire(registers, || {
                        D::settle(
                            timer,
                            oer_chips_esp32s31_hal::radio::phy::temperature::SAR_I2C_RESET_SETTLE,
                        );
                    })
                    .map_err(|_| PhyTargetPortError::HardwareInvariant)?;
                }
                PhyRfWakeOperation::ReadXtalFrequency => {
                    oer_chips_esp32s31_hal::radio::phy::prelude::configure_fixed_xtal_40mhz(
                        registers,
                    );
                }
                PhyRfWakeOperation::OpenI2cPower => open_wake_i2c_power(timer, registers)?,
                PhyRfWakeOperation::ClearPbusRegisters => {
                    // The wake's input until its own area: a force test that
                    // ran out ends the wake as its edge's timeout, the record
                    // keeping which.
                    crate::analog::pbus::pbus_clear::<D, _>(
                        timer,
                        registers,
                        state.record_mut(),
                        crate::record::WaitSite::WakePbusClear,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                }
                PhyRfWakeOperation::ConfigureI2cClock => {
                    oer_chips_esp32s31_hal::radio::phy::i2c::configure_clock_selection(registers);
                }
                PhyRfWakeOperation::ResetFrontendTxRx => {
                    oer_chips_esp32s31_hal::radio::phy::baseband::reset_frontend_txrx(registers);
                }
                PhyRfWakeOperation::ConfigureAdcRate => {
                    drive_wake_i2c_configuration::<D>(
                        timer,
                        registers,
                        PhyI2cConfigurationOperation::ConfigureAdcRate(PhyAdcRate::High),
                    )
                    .await?;
                    crate::hardware::configure_phy_adc_rate(registers, PhyAdcRate::High);
                }
                PhyRfWakeOperation::ConfigureI2cMasterRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::i2c::configure_master_registers(registers);
                }
                PhyRfWakeOperation::ConfigureFrequencyRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::initialize_registers(
                        registers,
                        frequency_control.frequency_register_mode,
                    );
                }
                PhyRfWakeOperation::ConfigureFrontendRegisters => {
                    crate::hardware::configure_phy_front_end_registers(registers);
                }
                PhyRfWakeOperation::UpdateFrontendRegisters => {
                    crate::hardware::configure_phy_front_end_update(registers);
                }
                PhyRfWakeOperation::ConfigurePowerDetectorRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::power_detector::initialize_registers(
                        registers,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareInvariant)?;
                }
                PhyRfWakeOperation::ConfigureI2cStageTwo => {
                    crate::analog::i2c::configure_i2c_initialization_stage_two(
                        registers,
                        init_parameters,
                        u32::from(HARDWARE_EDGE_LIMIT),
                        async || delay::<D, _>(timer, Kind::Completion, 1).await,
                    )
                    .await
                    .map_err(|error| {
                        match error {
                        oer_chips_family_radio_phy::i2c::PhyI2cInitializationStageTwoError::Wait(
                            refused,
                        ) => refused.into(),
                        _ => PhyTargetPortError::HardwareEdgeTimedOut,
                    }
                    })?;
                }
                PhyRfWakeOperation::PublishRetainedFrequencyI2c => {
                    publish_wake_frequency_i2c(
                        timer,
                        registers,
                        frequency_control.front_end_parameter_bit,
                    )?;
                }
                PhyRfWakeOperation::RestoreChannelFrequency => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::start_channel_switch(
                        registers,
                        frequency_index,
                    );
                    D::settle(timer, crate::executor::wait::SETTLE_ONE_MICRO);
                    oer_chips_esp32s31_hal::radio::phy::frequency::clear_channel_switch(registers);
                }
                PhyRfWakeOperation::RestorePbusBoundaries => {
                    crate::analog::pbus::memory::pbus_boundary_restore(registers);
                }
                PhyRfWakeOperation::ConfigurePhyRegisters => {
                    crate::hardware::configure_phy_registers(registers, register_parameters);
                }
                PhyRfWakeOperation::UpdatePhyRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::agc::update_post_initialization(registers);
                }
                PhyRfWakeOperation::UpdateAgcRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::agc::update_baseband_registers(registers);
                }
                PhyRfWakeOperation::RestoreChannelRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::configure_bss_cbw(
                        registers, cbw,
                    );
                    oer_chips_esp32s31_hal::radio::phy::agc::configure_rx_compensation(registers);
                    write_i2c_direct(
                        timer,
                        registers,
                        crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::ADDRESS,
                        tx_cap,
                    )?;
                    oer_chips_esp32s31_hal::radio::phy::frequency::configure_nrx_frequency(
                        registers,
                        u32::from(frequency_mhz),
                    );
                }
                PhyRfWakeOperation::RestoreTxCapacitance => {
                    write_i2c_direct(
                        timer,
                        registers,
                        crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::ADDRESS,
                        tx_cap,
                    )?;
                }
                PhyRfWakeOperation::RestoreBasebandChannelWidth => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(
                        registers,
                        u32::from(cbw),
                    );
                }
                PhyRfWakeOperation::EnableAgc => {
                    oer_chips_esp32s31_hal::radio::phy::agc::enable(registers);
                }
                PhyRfWakeOperation::WaitFrequencyReady => {
                    // This site already lives in the asynchronous wake transaction.
                    // It shares the measured direct tier's 20 µs edge deadline,
                    // but retries yield to the timer at the specified 10 µs cadence.
                    let deadline = timer
                        .deadline_after(oer_portable_time::Duration::from_micros(20))
                        .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                    loop {
                        if oer_chips_esp32s31_hal::radio::phy::frequency::sample_frequency_ready(
                            registers,
                        ) {
                            break;
                        }
                        if timer.now() >= deadline {
                            return Err(PhyTargetPortError::HardwareEdgeTimedOut);
                        }
                        delay::<D, _>(timer, Kind::Completion, 10).await?;
                    }
                }
                PhyRfWakeOperation::ResetClockGenerator => {
                    crate::target_executor::reset_clock_generator_direct(timer, registers)?;
                }
            }
        }
        transition
            .advance(PhyRfWakeCompletion::executed(operation))
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
    }
    Err(PhyTargetPortError::RfOperationLimit)
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn preclose_i2c_failure_never_returns_a_reusable_epoch() {
        let failure = preclose_i2c_failure(PhyTargetPortError::HardwareEdgeTimedOut);
        assert!(matches!(
            failure,
            PhyRfCloseTemperatureFailure::HardwareAmbiguous(
                PhyTargetPortError::HardwareEdgeTimedOut
            )
        ));
    }
}
