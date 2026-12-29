//! `phy_rf_init`, whole, as one procedure: its calls in the vendor's order,
//! each a procedure or a HAL operation, its values locals of the text
//! (SOURCE: pinned libphy `phy_rf_init`, Blobray `function-records`).

use oer_ip_espressif_fe_block::front_end::AdcRate as PhyAdcRate;
use oer_soc_espressif_esp32s31_hal::{
    radio::phy::active_power, system::owner::SharedPhyContext, types::PhyBbpllCalibration,
};

use super::Timer;
use crate::{
    analog::{
        crystal_duty::{FIRST_PASS, crystal_duty},
        frequency::{PhyChannelFrequencyInitRequest, channel_frequency_init},
        i2c::{
            PhyRfInitParameterSnapshot, Sar2InitialCode, adc_rate, bias_registers,
            configure_i2c_master_command_memory, enable_bbpll_calibration, filter_dcap, i2c_init1,
            open_i2c_xpd, rc_calibration, rc_calibration_settings, read_charge_pump,
            read_sar2_initial_code, rfpll_charge_pump, sar2_initialization,
        },
        pbus::pbus_clear,
    },
    calibration::cold::ColdResults,
    fault::PhyFault,
    record::WaitSite,
    state::PhyState,
    wait::{Kind, delay},
};

/// The interval after the analog supply's opening.
///
/// SOURCE: pinned libphy `phy_rf_init`: `ets_delay_us(10)` after
/// `phy_open_i2c_xpd_new`.
const POST_I2C: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(10);

/// `phy_rf_init`, whole, over `state`'s record and its cold results' place.
/// The place is written once, at the end, with the parameters and the
/// three crystal duties; a fault leaves it as the registration made it.
/// A fault keeps its site in the record.
pub(super) async fn rf_init<T, R>(
    timer: &T,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: SharedPhyContext,
{
    let record = state.record_mut();
    const I2C: WaitSite = WaitSite::ColdI2cConfiguration;

    crate::hardware::open_phy_front_end_clocks(registers);
    active_power(registers).enable_frontend_baseband_power();
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers)
        .set_bbpll_calibration(PhyBbpllCalibration::Enabled);
    bias_registers(timer, registers, record, I2C)?;
    // Both ends of the SDM's poll go on, as the vendor's does; the record
    // keeps a poll that did not see the value.
    open_i2c_xpd::<_>(timer, registers, record, WaitSite::ColdOpenI2c).await?;
    super::known_values::known_values(timer, registers, record)?;
    delay::<_>(timer, Kind::Settle, POST_I2C, record, WaitSite::ColdOpenI2c).await?;
    pbus_clear::<_>(timer, registers, record, WaitSite::ColdPbusClear)?;
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).configure_clock_selection();
    enable_bbpll_calibration(timer, registers, record, I2C)?;
    adc_rate(timer, registers, PhyAdcRate::High, record, I2C)?;
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).configure_master_registers();
    crate::hardware::initialize_phy_power_detector(registers);
    crate::hardware::configure_phy_front_end_registers(registers);
    // The vendor's `phy_tsens_read_init` and its override's power-on of
    // the temperature sensor stand here; the sensor's owner powered it
    // before the registration (the owner's word, 2026-12-14).
    crate::hardware::configure_phy_power_detector_background(registers);
    rc_calibration_settings(timer, registers, record, I2C)?;
    let rc = rc_calibration::<_>(timer, registers, record, WaitSite::ColdRcCalibration).await?;
    filter_dcap(timer, registers, rc.filter_dcap(), record, I2C)?;
    let parameter =
        PhyRfInitParameterSnapshot::new(rc, read_charge_pump(timer, registers, record, I2C)?);
    i2c_init1(timer, registers, parameter, record, I2C)?;
    let pump = rfpll_charge_pump::<_>(timer, registers, record, WaitSite::ColdChargePump)?;
    let parameter = parameter.with_charge_pump(pump.byte);
    configure_i2c_master_command_memory(registers, parameter);
    // SOURCE: pinned libphy `phy_rf_init` +0xf0: a zero code asks for
    // `phy_i2c_sar2_init_code`.
    if read_sar2_initial_code(timer, registers, record, I2C)? == Sar2InitialCode::Unset {
        sar2_initialization(timer, registers, record, I2C)?;
    }
    crate::hardware::configure_phy_front_end_update(registers);
    let xtal_duty =
        crystal_duty::<_>(timer, registers, FIRST_PASS, record, WaitSite::CrystalDuty)?.duties();
    let request = PhyChannelFrequencyInitRequest {
        middle_xtal_duty: xtal_duty.middle,
        outer_xtal_duty: xtal_duty.outer,
    };
    channel_frequency_init::<_>(timer, registers, request, record)?;
    *state.cold_results_mut() = ColdResults::new(parameter, xtal_duty);
    Ok(())
}
