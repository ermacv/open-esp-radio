//! Target execution for whole-PHY close and retained-wake transactions.

use super::{
    Kind, PhyInitializationAccess, PhyShortDelay, PhyState, PhyTargetPortError, SharedPhyAccess,
    delay,
};
use crate::scope::within_waiting;
use crate::wake::{CalibrationMode, ForcedTxRx, SoftwareFrequency};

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
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SensorAccess,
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

/// `phy_close_rf`, whole, after its temperature's read, in the vendor's
/// order: the frequency to the software (with its 2 µs), the AGC off, the
/// baseband's RF control cleared, a settle of 1 µs, the RF close control on
/// the bus, the RF circuits' power off and the PMU's immediate ties written
/// zero (`phy_xpd_rf_new`), the front end's and the baseband's clocks
/// closed, the BBPLL calibration enabled, then the two bias registers on the
/// bus.
///
/// The vendor's close runs between two critical-section callbacks that the
/// S31 library installs empty (SOURCE: BLOB_LIBPHY_PHY_CLOSE_RF: its
/// `phy_enter_critical` and `phy_exit_critical` calls; the callbacks are
/// empty functions in the pinned library), so the close has no lock.
///
/// SOURCE: BLOB_LIBPHY_PHY_CLOSE_RF; `cargo vendor-run close` compares it.
///
/// # Errors
///
/// A bus write whose wait ran out: [`PhyTargetPortError::HardwareEdgeTimedOut`],
/// `record` keeping its byte at [`crate::record::WaitSite::CloseI2c`]. The
/// close's other writes run all the same: a stop writes known values.
pub fn execute_rf_close_with_hal<
    D: PhyShortDelay,
    C: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &C,
    registers: &mut impl SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyTargetPortError> {
    use crate::analog::i2c::analog_i2c;
    use oer_chips_esp32s31_hal::radio::phy::{agc, analog_i2c as power, clock, frequency, i2c};
    // Every write of the close runs, as the vendor's has no exit: a bus
    // write whose wait ran out is kept in `record` and answered after the
    // close's last write.
    let mut first: Result<(), PhyTargetPortError> = Ok(());
    let mut bus = |registers: &mut _, byte, value, record: &mut _| {
        let written = crate::analog::i2c::write_byte(
            counter,
            registers,
            byte,
            value,
            record,
            crate::record::WaitSite::CloseI2c,
        );
        if written.is_err() && first.is_ok() {
            first = Err(PhyTargetPortError::HardwareEdgeTimedOut);
        }
    };
    frequency::set_hardware_control(
        registers,
        oer_chips_esp32s31_hal::types::PhyFrequencyControl::Software,
    );
    // SOURCE: rev0 ROM `phy_dis_hw_set_freq` (+0x10): the control word's
    // bit 31 set, then `ets_delay_us(2)` as its tail call.
    D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
    agc::disable(registers);
    clock::clear_rf_baseband_control(registers);
    D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
    bus(
        registers,
        routed_byte!(analog_i2c::bbtop::rf_close_control::ADDRESS),
        0x07,
        record,
    );
    power::power_off_rf_circuits(registers);
    power::clear_immediate_clock_power(registers);
    clock::close_frontend_baseband(registers);
    i2c::configure_bbpll_calibration(
        registers,
        oer_chips_esp32s31_hal::types::PhyBbpllCalibration::Enabled,
    );
    bus(
        registers,
        routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS),
        0x77,
        record,
    );
    bus(
        registers,
        routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS),
        0x77,
        record,
    );
    first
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

/// The retained wake, `phy_wakeup_init`, from the state a registration
/// and a close left, on the tuned `channel`: the vendor's 35 steps in
/// their order, inside the three levels of [`crate::wake`], each made from
/// the one it lies in and taken down on every way out: the baseband mode
/// (calibration, then idle), the forced TX/RX (held, then released) and
/// the frequency under software control, whose take-down gives the
/// frequency back to the hardware, then disables the BBPLL calibration.
/// The calibration's enable is the frequency level's write; its proof is
/// taken by every step that goes through the analog-I2C master or the
/// synthesizer.
///
/// SOURCE: BLOB_LIBPHY_PHY_WAKEUP_INIT (the steps and their order);
/// `cargo vendor-run wake` compares it.
///
/// # Errors
///
/// A wait that ran out: [`PhyTargetPortError::HardwareEdgeTimedOut`], the
/// record keeping its site, after the three take-downs. The SDM not seen
/// stable goes on (the record keeps it).
pub async fn execute_rf_wake_with_hal<D: PhyShortDelay>(
    timer: &(
         impl oer_portable_clock::Timer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    registers: &mut impl PhyInitializationAccess,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), PhyTargetPortError> {
    within_waiting(
        CalibrationMode::over(registers),
        async |mode: &mut CalibrationMode<'_, _>| {
            within_waiting(
                ForcedTxRx::<D, _, _>::within(mode, timer),
                async |forced: &mut ForcedTxRx<'_, '_, D, _, _>| {
                    within_waiting(
                        SoftwareFrequency::within(forced),
                        async |software: &mut SoftwareFrequency<'_, _>| {
                            wake_body::<D, _>(timer, software, state, channel).await
                        },
                    )
                    .await
                },
            )
            .await
        },
    )
    .await
}

/// The wake's steps 4 to 31, inside its three levels, in the vendor's
/// order: the steps through the analog-I2C master and the synthesizer take
/// the BBPLL calibration's proof, the others the registers.
async fn wake_body<D: PhyShortDelay, R: PhyInitializationAccess>(
    timer: &(
         impl oer_portable_clock::Timer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    software: &mut SoftwareFrequency<'_, R>,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), PhyTargetPortError> {
    use crate::wake::bus;
    use oer_chips_esp32s31_hal::radio::phy::{agc, baseband, frequency, memory, prelude};
    let timed_out = |_: crate::fault::PhyFault| PhyTargetPortError::HardwareEdgeTimedOut;

    let init_parameters = state.rf_init_parameter_snapshot();
    let crate::channel::ChannelRequest {
        frequency: tuned,
        width,
    } = channel;
    let capacitance = state.tx_results().capacitance().capacitance;
    // `phy_wakeup_init` holds 2 µs after the frequency leaves the
    // hardware, before the master's reset (BLOB_LIBPHY_PHY_WAKEUP_INIT:
    // its `ets_delay_us(2)`).
    D::settle(timer, crate::executor::wait::SETTLE_TWO_MICROS);
    reset_wake_i2c_master(timer, software.registers(), state.record_mut())?;
    software
        .registers()
        .open_frontend_baseband_internal_clocks();
    oer_chips_esp32s31_hal::radio::phy::analog_i2c::enable_frontend_baseband_power(
        software.registers(),
    );
    let mut calibrating = software.enable_bbpll_calibration();
    bus::bias_registers(&mut calibrating, timer, state.record_mut()).map_err(timed_out)?;
    prelude::configure_fixed_xtal_40mhz(calibrating.registers());
    bus::open_i2c_power::<D, _, _>(&mut calibrating, timer, state.record_mut())
        .map_err(timed_out)?;
    // The wake's input until its own area: a force test that ran out ends
    // the wake as its edge's timeout, the record keeping which.
    crate::analog::pbus::pbus_clear::<D, _>(
        timer,
        calibrating.registers(),
        state.record_mut(),
        crate::record::WaitSite::WakePbusClear,
    )
    .map_err(timed_out)?;
    crate::wake::configure_i2c_clock(&mut calibrating);
    baseband::reset_frontend_txrx(calibrating.registers());
    bus::adc_rate_high(&mut calibrating, timer, state.record_mut()).map_err(timed_out)?;
    crate::wake::configure_i2c_master_registers(&mut calibrating);
    crate::wake::configure_frequency_registers(&mut calibrating);
    crate::hardware::configure_phy_front_end_registers(calibrating.registers());
    crate::hardware::configure_phy_front_end_update(calibrating.registers());
    oer_chips_esp32s31_hal::radio::phy::power_detector::initialize_registers(
        calibrating.registers(),
    );
    bus::stage_two(&mut calibrating, timer, init_parameters, state.record_mut())
        .map_err(timed_out)?;
    bus::retained_frequency(&mut calibrating, timer, state.record_mut()).map_err(timed_out)?;
    crate::wake::restore_channel_frequency::<D, _>(
        &mut calibrating,
        timer,
        crate::analog::frequency::phy_frequency_channel_index(tuned),
    );
    // `phy_set_pbus_reg`: the six boundary words, each stored whole.
    memory::restore_pbus_memory_group_boundaries(calibrating.registers());
    crate::hardware::configure_phy_registers(
        calibrating.registers(),
        crate::calibration::baseband::REGISTER_INIT,
    );
    agc::update_post_initialization(calibrating.registers());
    agc::update_baseband_registers(calibrating.registers());
    // `phy_set_chan_reg`: the BSS bandwidth, the RX compensation, the TX
    // capacitance as `phy_set_txcap_reg` writes it (the channel group's low
    // nibble under `0xc0`), the NRX's frequency.
    frequency::configure_bss_cbw(calibrating.registers(), width);
    agc::configure_rx_compensation(calibrating.registers());
    bus::tx_capacitance(
        &mut calibrating,
        timer,
        crate::channel::tx_cap_value(tuned, capacitance),
        state.record_mut(),
    )
    .map_err(timed_out)?;
    frequency::configure_nrx_frequency(calibrating.registers(), u32::from(tuned.mhz()));
    // `phy_set_txcap_reset`: both nibbles of the channel group.
    bus::tx_capacitance(
        &mut calibrating,
        timer,
        crate::channel::retained_tx_cap_value(tuned, capacitance),
        state.record_mut(),
    )
    .map_err(timed_out)?;
    frequency::configure_channel_cbw(calibrating.registers(), width);
    agc::enable(calibrating.registers());
    // The synthesizer's readiness: a 20 µs edge deadline, retried at the
    // vendor's 10 µs cadence through the timer.
    let deadline = timer
        .deadline_after(oer_portable_time::Duration::from_micros(20))
        .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
    while !crate::wake::frequency_ready(&mut calibrating) {
        if timer.now() >= deadline {
            return Err(PhyTargetPortError::HardwareEdgeTimedOut);
        }
        delay::<D, _>(timer, Kind::Completion, 10).await?;
    }
    bus::reset_clock_generator(&mut calibrating, timer, state.record_mut()).map_err(timed_out)?;
    Ok(())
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
