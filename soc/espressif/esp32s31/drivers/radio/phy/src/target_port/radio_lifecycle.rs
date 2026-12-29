//! Target execution for whole-PHY close and retained-wake transactions.

use super::{CalibrationAccess, Kind, PhyFault, PhyState, SharedPhyAccess, delay};
use crate::scope::within_waiting;
use crate::wake::{CalibrationMode, ForcedTxRx, SoftwareFrequency};

/// The close's temperature read, whole, dated by `clock`, then published to
/// `state`.
///
/// # Errors
///
/// The temperature procedure's fault: a DAC outside the sensor's table
/// (nothing sampled or written) or a bus wait that ran out. The record
/// keeps [`crate::record::WaitSite::CloseTemperature`].
pub fn observe_temperature_with_hal<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault> {
    let outcome = crate::analog::temperature::temperature(
        counter,
        registers,
        state.record_mut(),
        crate::record::WaitSite::CloseTemperature,
    )?;
    state.apply_temperature_outcome(outcome);
    Ok(())
}

/// `phy_xpd_rf_new`, whole, in the vendor's order: the AGC off, the
/// baseband's RF control cleared, a settle of 1 µs, the RF close control on
/// the bus, the RF circuits' power off and the PMU's immediate ties written
/// zero, the front end's and the baseband's clocks closed
/// (`phy_close_fe_bb_clk`, its tail call).
///
/// SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907; `cargo vendor-run pair xpd-rf` compares it.
///
/// # Errors
///
/// [`PhyFault`]: the bus write's wait ran out, `record` keeping its byte at
/// [`crate::record::WaitSite::CloseI2c`]. The other writes run all the same,
/// as the vendor's have no exit.
pub fn power_off_rf<
    C: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &C,
    registers: &mut impl SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    use crate::analog::i2c::analog_i2c;
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).disable();
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(registers)
        .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Disabled);
    crate::wait::short_settle(counter, crate::wait::SETTLE_ONE_MICRO);
    let closed = crate::analog::i2c::write_byte(
        counter,
        registers,
        routed_byte!(analog_i2c::bbtop::rf_close_control::ADDRESS),
        crate::analog::i2c::RF_CLOSED,
        record,
        crate::record::WaitSite::CloseI2c,
    );
    let supply = oer_soc_espressif_esp32s31_hal::radio::phy::radio_supply(registers);
    supply.cut_rf_circuits();
    supply.clear_immediate_ties();
    crate::hardware::close_phy_front_end_clocks(registers);
    closed
}

/// `phy_close_rf`, whole, after its temperature's read, in the vendor's
/// order: the frequency to the software (with its 2 µs), the RF circuits off
/// ([`power_off_rf`]), the BBPLL calibration enabled, then the two bias
/// registers on the bus.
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
/// A bus write whose wait ran out: [`PhyFault`],
/// `record` keeping its byte at [`crate::record::WaitSite::CloseI2c`]. The
/// close's other writes run all the same: a stop writes known values.
pub fn execute_rf_close_with_hal<
    C: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &C,
    registers: &mut impl SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    use crate::analog::i2c::analog_i2c;
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers)
        .set_hardware_control(
        oer_ip_espressif_fe_block::registers::frequency_control::HardwareFrequencyDisable::Software,
    );
    // SOURCE: rev0 ROM `phy_dis_hw_set_freq` (+0x10): the control word's
    // bit 31 set, then `ets_delay_us(2)` as its tail call.
    crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
    let circuits = power_off_rf(counter, registers, record);
    let mut bus = |registers: &mut _, byte, value| {
        crate::analog::i2c::write_byte(
            counter,
            registers,
            byte,
            value,
            record,
            crate::record::WaitSite::CloseI2c,
        )
    };
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers)
        .set_bbpll_calibration(oer_soc_espressif_esp32s31_hal::types::PhyBbpllCalibration::Enabled);
    let first_bias = bus(
        registers,
        routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS),
        0x77,
    );
    let second_bias = bus(
        registers,
        routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS),
        0x77,
    );
    // Every write of the close has run, as the vendor's has no exit; the first
    // that ran out is the answer.
    circuits.and(first_bias).and(second_bias)
}

/// The wake's reset of the analog master: each busy host pulsed and polled
/// until idle, one observation settle a host, so at most two polls and a
/// longest stretch of 40 µs of polls and the pulses. The registration gives the same poll a
/// thousand microseconds; neither bound is measured (`registration::MASTER_RESET`).
pub(crate) fn reset_wake_i2c_master<
    C: oer_portable_time_contracts_clock::Clock
        + ?Sized
        + oer_portable_time_contracts_settle::SettleCounter,
>(
    clock: &C,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    use oer_soc_espressif_esp32s31_hal::analog_i2c::Host;

    for host in [Host::Host0, Host::Host1] {
        if !oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).is_busy(host) {
            continue;
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).pulse_master_reset(host);
        let idle = crate::wait::poll::settled(clock, || {
            (!oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).is_busy(host))
                .then_some(())
        });
        if idle.is_err() {
            record.exhausted(
                crate::record::WaitSite::WakeMasterReset,
                crate::record::Transaction::MasterReset(host),
            );
            return Err(PhyFault);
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
/// A wait that ran out: [`PhyFault`], the
/// record keeping its site, after the three take-downs. The SDM not seen
/// stable goes on (the record keeps it).
pub async fn execute_rf_wake_with_hal(
    timer: &(
         impl oer_portable_time_contracts_clock::Timer
         + oer_portable_time_contracts_settle::SettleCounter
         + crate::wait::WaitTally
     ),
    registers: &mut impl CalibrationAccess,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), PhyFault> {
    within_waiting(
        CalibrationMode::over(registers),
        async |mode: &mut CalibrationMode<'_, _>| {
            within_waiting(
                ForcedTxRx::<_, _>::within(mode, timer),
                async |forced: &mut ForcedTxRx<'_, '_, _, _>| {
                    within_waiting(
                        SoftwareFrequency::within(forced),
                        async |software: &mut SoftwareFrequency<'_, _>| {
                            wake_body::<_>(timer, software, state, channel).await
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
async fn wake_body<R: CalibrationAccess>(
    timer: &(
         impl oer_portable_time_contracts_clock::Timer
         + oer_portable_time_contracts_settle::SettleCounter
         + crate::wait::WaitTally
     ),
    software: &mut SoftwareFrequency<'_, R>,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), PhyFault> {
    use crate::wake::bus;
    use oer_soc_espressif_esp32s31_hal::radio::phy::prelude;

    let init_parameters = state.rf_init_parameter_snapshot();
    let crate::channel::ChannelRequest {
        frequency: tuned,
        width,
    } = channel;
    let capacitance = state.tx_results().capacitance().capacitance.at(tuned);
    // `phy_wakeup_init` holds 2 µs after the frequency leaves the
    // hardware, before the master's reset (BLOB_LIBPHY_PHY_WAKEUP_INIT:
    // its `ets_delay_us(2)`).
    crate::wait::short_settle(timer, crate::wait::SETTLE_TWO_MICROS);
    reset_wake_i2c_master(timer, software.registers(), state.record_mut())?;
    crate::hardware::open_phy_front_end_clocks(software.registers());
    oer_soc_espressif_esp32s31_hal::radio::phy::active_power(software.registers())
        .enable_frontend_baseband_power();
    let mut calibrating = software.enable_bbpll_calibration();
    bus::bias_registers(&mut calibrating, timer, state.record_mut())?;
    prelude::configure_fixed_xtal_40mhz(calibrating.registers());
    bus::open_i2c_power::<_, _>(&mut calibrating, timer, state.record_mut())?;
    // The wake's input until its own area: a force test that ran out ends
    // the wake as its fault, the record keeping which.
    crate::analog::pbus::pbus_clear::<_>(
        timer,
        calibrating.registers(),
        state.record_mut(),
        crate::record::WaitSite::WakePbusClear,
    )?;
    crate::wake::configure_i2c_clock(&mut calibrating);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_data(calibrating.registers())
        .reset_frontend_txrx();
    bus::adc_rate_high(&mut calibrating, timer, state.record_mut())?;
    crate::wake::configure_i2c_master_registers(&mut calibrating);
    crate::wake::configure_frequency_registers(&mut calibrating);
    crate::hardware::configure_phy_front_end_registers(calibrating.registers());
    // REDUNDANT: the DAC scale's two writes that end the update: the word
    // holds their value already. The registration's update wrote it, and it
    // lived through the closed RF, 0x00ffff00 before each of seven wakes
    // (HW_S31_DAC_SCALE_ABOUT_THE_FRONT_END_UPDATE_20261223); the vendor's own
    // wake writes the value that stands there. Not known: other levels of
    // sleep, and an effect of the writes beyond their value. So they stay, and
    // the update is one function in the registration and in the wake.
    crate::hardware::configure_phy_front_end_update(calibrating.registers());
    crate::hardware::initialize_phy_power_detector(calibrating.registers());
    bus::stage_two(&mut calibrating, timer, init_parameters, state.record_mut())?;
    bus::retained_frequency(&mut calibrating, timer, state.record_mut())?;
    crate::wake::restore_channel_frequency::<_>(&mut calibrating, timer, tuned.index());
    // `phy_set_pbus_reg`: the six boundary words, each stored whole.
    crate::analog::pbus::memory::restore_group_boundaries(calibrating.registers());
    crate::hardware::configure_phy_registers(
        calibrating.registers(),
        crate::calibration::baseband::REGISTER_INIT,
    );
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(calibrating.registers())
        .update_post_initialization();
    crate::hardware::configure_phy_bb_agc_register_update(calibrating.registers());
    // `phy_set_chan_reg`: the BSS bandwidth, the RX compensation, the TX
    // capacitance as `phy_set_txcap_reg` writes it (the channel group's low
    // nibble under `0xc0`), the NRX's frequency.
    crate::hardware::configure_phy_bss_bandwidth(calibrating.registers(), width);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(calibrating.registers())
        .configure_rx_compensation();
    bus::tx_capacitance(
        &mut calibrating,
        timer,
        capacitance.command(),
        state.record_mut(),
    )?;
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_channel(calibrating.registers())
        .configure_receiver_frequency(oer_ip_espressif_wifi_bb_block::channel::ReceiverMhz::new(
            tuned.mhz(),
        ));
    // `phy_set_txcap_reset`: both nibbles of the channel group.
    bus::tx_capacitance(
        &mut calibrating,
        timer,
        capacitance.both(),
        state.record_mut(),
    )?;
    crate::hardware::configure_phy_channel_bandwidth(calibrating.registers(), width);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(calibrating.registers()).enable();
    // The synthesizer's readiness: a 20 µs edge deadline, retried at the
    // vendor's 10 µs cadence through the timer.
    use crate::record::{Transaction, WaitSite};
    use oer_portable_time_values::Duration;
    const READY: WaitSite = WaitSite::WakeFrequencyReady;
    const READY_WITHIN: Duration = Duration::from_micros(20);
    const READY_RETRY: Duration = Duration::from_micros(10);
    let Ok(deadline) = timer.deadline_after(READY_WITHIN) else {
        state
            .record_mut()
            .exhausted(READY, Transaction::DeadlineRefused);
        return Err(PhyFault);
    };
    while !crate::wake::frequency_ready(&mut calibrating) {
        if timer.now() >= deadline {
            state
                .record_mut()
                .exhausted(READY, Transaction::FrequencyReady);
            return Err(PhyFault);
        }
        delay::<_>(
            timer,
            Kind::Completion,
            READY_RETRY,
            state.record_mut(),
            READY,
        )
        .await?;
    }
    bus::reset_clock_generator(&mut calibrating, timer, state.record_mut())?;
    Ok(())
}
