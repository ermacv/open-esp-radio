//! Target execution for whole-PHY close and retained-wake transactions.

use super::{
    Kind, PhyInitializationAccess, PhyShortDelay, PhyState, PhyTargetPortError, RF_OPERATION_LIMIT,
    SharedPhyAccess, delay, write_i2c_direct,
};
use crate::lifecycle::{PhyRfCloseOperation, drive_rf_close};

/// Why the current-vendor temperature observation that immediately precedes
/// RF close failed.
///
/// Failure precedes every shutdown mutation, so the caller may retain and
/// retry its powered-idle owner. The observation updates only source-owned
/// temperature state and acquisition provenance.
pub enum PhyRfCloseTemperatureFailure {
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

/// The close's temperature read, whole, dated by `clock`, then published to
/// `state`.
///
/// # Errors
///
/// A DAC outside the sensor's table: nothing was sampled or written, so the
/// owner stays usable ([`PhyRfCloseTemperatureFailure::Recoverable`]). A
/// bus wait that ran out: its command may still be in flight
/// ([`PhyRfCloseTemperatureFailure::HardwareAmbiguous`]). The record keeps
/// [`crate::record::WaitSite::CloseTemperature`].
pub fn observe_temperature_with_hal<
    K: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally
        + ?Sized,
>(
    clock: &K,
    registers: &mut impl SharedPhyAccess,
    state: &mut PhyState,
) -> Result<(), PhyRfCloseTemperatureFailure> {
    let started = Some(clock.now().as_micros());
    match crate::analog::temperature::temperature(
        clock,
        registers,
        state.record_mut(),
        crate::record::WaitSite::CloseTemperature,
    ) {
        Ok(outcome) => {
            state.apply_observed_temperature_outcome(
                outcome,
                started,
                Some(clock.now().as_micros()),
            );
            Ok(())
        }
        Err(fault @ crate::fault::PhyFault::TemperatureDac) => {
            Err(PhyRfCloseTemperatureFailure::Recoverable(fault.into()))
        }
        Err(fault) => Err(preclose_i2c_failure(fault.into())),
    }
}

pub fn execute_rf_close_with_hal<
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
            // SOURCE: rev0 ROM `phy_dis_hw_set_freq` (+0x10): the control
            // word's bit 31 set, then `ets_delay_us(2)` as its tail call.
            D::settle(clock, crate::executor::wait::SETTLE_TWO_MICROS);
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
        PhyRfCloseOperation::WriteI2c { byte, value } => {
            write_i2c_direct(clock, registers, byte, value)?;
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

/// The wake's TX capacitance byte, one write transaction of the analog
/// bus: two polls, an observation settle each on `clock` (40 µs at most).
///
/// # Errors
///
/// A wait ran out: its edge's timeout, the record keeping the byte.
fn write_wake_tx_cap<C: oer_portable_settle::SettleCounter + ?Sized>(
    clock: &C,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    tx_cap: u8,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyTargetPortError> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::write_byte(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        routed_byte!(crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::ADDRESS),
        tx_cap,
        crate::executor::wait::poll::observation_settle(clock),
    )
    .map_err(|fault| {
        record.exhausted(
            crate::record::WaitSite::WakeTxCap,
            crate::record::Transaction::AnalogBus(fault.address),
        );
        PhyTargetPortError::HardwareEdgeTimedOut
    })
}

/// The wake's reset of the analog master: each busy host pulsed and polled
/// until idle, one observation settle a host, so at most two polls and a
/// longest stretch of 40 µs of polls and the pulses.
pub(crate) fn reset_wake_i2c_master<
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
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
            record.exhausted(
                crate::record::WaitSite::WakeMasterReset,
                crate::record::Transaction::MasterReset(host),
            );
            return Err(PhyTargetPortError::HardwareEdgeTimedOut);
        }
    }
    Ok(())
}

/// Execute current-vendor retained RF wake against the existing registered
/// calibration state on the tuned `channel`, the closed guard's, through
/// any route's shared-PHY borrow.
///
/// The parent transition enforces exact child order. Every child is finite;
/// completion is published only after frequency control, BBPLL, force-TX/RX
/// and baseband mode have all returned to their operational values.
pub(super) async fn execute_rf_wake_with_hal<D: PhyShortDelay>(
    timer: &(
         impl oer_portable_clock::Timer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    registers: &mut impl PhyInitializationAccess,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), PhyTargetPortError> {
    use crate::lifecycle::{PhyRfWakeAction, PhyRfWakeCompletion, PhyRfWakeOperation};
    use oer_chips_esp32s31_hal::radio::phy::i2c::{PhyAdcRate, PhyI2cConfigurationOperation};

    let init_parameters = state.rf_init_parameter_snapshot();
    let crate::channel::ChannelRequest { frequency, width } = channel;
    let frequency_index = crate::analog::frequency::phy_frequency_channel_index(frequency);
    let frequency_mhz = frequency.mhz();
    let tx_cap = crate::channel::retained_tx_cap_value(
        frequency,
        state.tx_results().capacitance().capacitance,
    );
    let register_parameters = crate::calibration::baseband::REGISTER_INIT;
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
                PhyRfWakeOperation::ResetI2cMaster => {
                    reset_wake_i2c_master(timer, registers, state.record_mut())?
                }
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
                    // A wait that runs out ends the wake as its edge's
                    // timeout, the record keeping which.
                    crate::analog::i2c::i2c_configuration(
                        timer,
                        registers,
                        PhyI2cConfigurationOperation::BiasRegisters,
                        state.record_mut(),
                        crate::record::WaitSite::WakeI2cConfiguration,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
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
                PhyRfWakeOperation::OpenI2cPower => {
                    // A poll that never sees the SDM stable goes on, as the
                    // vendor's does; the record keeps it. A sample's wait
                    // that runs out ends the wake as its edge's timeout.
                    crate::analog::i2c::open_i2c_power::<D, _>(
                        timer,
                        registers,
                        state.record_mut(),
                        crate::record::WaitSite::WakeOpenI2c,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                }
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
                    crate::analog::i2c::adc_rate(
                        timer,
                        registers,
                        PhyAdcRate::High,
                        state.record_mut(),
                        crate::record::WaitSite::WakeI2cConfiguration,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                }
                PhyRfWakeOperation::ConfigureI2cMasterRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::i2c::configure_master_registers(registers);
                }
                PhyRfWakeOperation::ConfigureFrequencyRegisters => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::initialize_registers(registers);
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
                    // A wait that runs out ends the wake as its edge's
                    // timeout, the record keeping which byte.
                    crate::analog::i2c::configure_i2c_initialization_stage_two(
                        timer,
                        registers,
                        init_parameters,
                        state.record_mut(),
                        crate::record::WaitSite::WakeI2cStageTwo,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                }
                PhyRfWakeOperation::PublishRetainedFrequencyI2c => {
                    // A bus window that runs out ends the wake as its edge's
                    // timeout, the record keeping which.
                    crate::analog::frequency::frequency_i2c(
                        timer,
                        registers,
                        crate::analog::frequency::PhyFrequencyI2cRequest::retained_wake(),
                        state.record_mut(),
                        crate::record::WaitSite::WakeFrequencyI2c,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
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
                        registers, width,
                    );
                    oer_chips_esp32s31_hal::radio::phy::agc::configure_rx_compensation(registers);
                    write_wake_tx_cap(timer, registers, tx_cap, state.record_mut())?;
                    oer_chips_esp32s31_hal::radio::phy::frequency::configure_nrx_frequency(
                        registers,
                        u32::from(frequency_mhz),
                    );
                }
                PhyRfWakeOperation::RestoreTxCapacitance => {
                    write_wake_tx_cap(timer, registers, tx_cap, state.record_mut())?;
                }
                PhyRfWakeOperation::RestoreBasebandChannelWidth => {
                    oer_chips_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(
                        registers, width,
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
                    // As the publication above: the record keeps which window.
                    crate::analog::dcode::reset_ckgen(
                        timer,
                        registers,
                        state.record_mut(),
                        crate::record::WaitSite::WakeClockGenerator,
                    )
                    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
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
