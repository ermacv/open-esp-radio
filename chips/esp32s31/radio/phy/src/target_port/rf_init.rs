//! `phy_rf_init`, whole, as one procedure: its calls in the vendor's
//! order, each a procedure or a HAL operation, its values locals of the
//! text (SOURCE: pinned libphy `phy_rf_init`, Blobray `function-records`;
//! oer-notes/research/671-registration-path-table-2026-12-13.md, table 1b).

use oer_chips_esp32s31_hal::{
    radio::phy::{
        analog_i2c, i2c as hal_i2c,
        i2c::{PhyAdcRate, PhyI2cConfigurationOperation as Configuration},
        power_detector,
    },
    system::owner::SharedPhyContext,
    types::PhyBbpllCalibration,
};

use super::{PhyTargetPortError, TargetCompleter, Timer};
use crate::{
    analog::{
        crystal_duty::{FIRST_PASS, crystal_duty},
        frequency::{PhyChannelFrequencyInitRequest, channel_frequency_init},
        i2c::{
            PhyRfInitParameterSnapshot, adc_rate, configure_i2c_master_command_memory, filter_dcap,
            i2c_configuration, i2c_init1, open_i2c_xpd, rc_calibration, read_parameter_18e,
            read_sar2_initial_code, rfpll_charge_pump,
        },
        pbus::pbus_clear,
    },
    calibration::cold::ColdResults,
    executor::wait::{Kind, PhyShortDelay, delay},
    fault::PhyFault,
    record::WaitSite,
    state::PhyState,
};

/// The interval after the analog supply's opening.
///
/// SOURCE: pinned libphy `phy_rf_init`: `ets_delay_us(10)` after
/// `phy_open_i2c_xpd_new`.
const POST_I2C_MICROS: u64 = 10;

/// `phy_rf_init`, whole, over `state`'s record and its cold results' place.
/// The place is written once, at the end, with the parameters and the
/// three crystal duties; a fault leaves it as the registration made it.
/// The radio's failure is the inner answer, with its site in the record;
/// the port's (a refused wait, a HAL invariant) the outer.
pub(super) async fn rf_init<D, T, R>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<Result<(), PhyFault>, PhyTargetPortError>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: SharedPhyContext,
{
    let timer = completer.timer;
    let record = state.record_mut();
    const I2C: WaitSite = WaitSite::ColdI2cConfiguration;

    registers.open_frontend_baseband_internal_clocks();
    analog_i2c::enable_frontend_baseband_power(registers);
    hal_i2c::configure_bbpll_calibration(registers, PhyBbpllCalibration::Enabled);
    if let Err(fault) =
        i2c_configuration(timer, registers, Configuration::BiasRegisters, record, I2C)
    {
        return Ok(Err(fault));
    }
    // Both ends of the SDM's poll go on, as the vendor's does; the record
    // keeps a poll that did not see the value.
    if let Err(fault) =
        open_i2c_xpd::<D, _>(timer, registers, record, WaitSite::ColdOpenI2c).await?
    {
        return Ok(Err(fault));
    }
    delay::<D, _>(timer, Kind::Settle, POST_I2C_MICROS).await?;
    if let Err(fault) = pbus_clear::<D, _>(timer, registers, record, WaitSite::ColdPbusClear) {
        return Ok(Err(fault));
    }
    hal_i2c::configure_clock_selection(registers);
    if let Err(fault) = i2c_configuration(
        timer,
        registers,
        Configuration::EnableBbpllCalibration,
        record,
        I2C,
    ) {
        return Ok(Err(fault));
    }
    if let Err(fault) = adc_rate(timer, registers, PhyAdcRate::High, record, I2C) {
        return Ok(Err(fault));
    }
    hal_i2c::configure_master_registers(registers);
    power_detector::initialize_registers(registers)
        .map_err(|_| PhyTargetPortError::HardwareInvariant)?;
    crate::hardware::configure_phy_front_end_registers(registers);
    // The vendor's `phy_tsens_read_init` and its override's power-on of
    // the temperature sensor stand here; the sensor's owner powered it
    // before the registration (the owner's word, 2026-12-14, tasks/681).
    power_detector::configure_background(registers);
    if let Err(fault) = i2c_configuration(
        timer,
        registers,
        Configuration::RcCalibrationSettings,
        record,
        I2C,
    ) {
        return Ok(Err(fault));
    }
    let rc = match rc_calibration::<D, _>(timer, registers, record, WaitSite::ColdRcCalibration)
        .await?
    {
        Ok(rc) => rc,
        Err(fault) => return Ok(Err(fault)),
    };
    if let Err(fault) = filter_dcap(timer, registers, rc.filter_dcap(), record, I2C) {
        return Ok(Err(fault));
    }
    let parameter = match read_parameter_18e(timer, registers, record, I2C) {
        Ok(value) => PhyRfInitParameterSnapshot::new(rc, value),
        Err(fault) => return Ok(Err(fault)),
    };
    if let Err(fault) = i2c_init1(timer, registers, parameter, record, I2C) {
        return Ok(Err(fault));
    }
    let parameter =
        match rfpll_charge_pump::<D, _>(timer, registers, record, WaitSite::ColdChargePump) {
            Ok(pump) => parameter.with_parameter_18e(pump.parameter_18e),
            Err(fault) => return Ok(Err(fault)),
        };
    configure_i2c_master_command_memory(registers, parameter);
    match read_sar2_initial_code(timer, registers, record, I2C) {
        // SOURCE: pinned libphy `phy_rf_init` +0xf0: a zero code asks for
        // `phy_i2c_sar2_init_code`.
        Ok(0) => {
            if let Err(fault) = i2c_configuration(
                timer,
                registers,
                Configuration::Sar2Initialization,
                record,
                I2C,
            ) {
                return Ok(Err(fault));
            }
        }
        Ok(_) => {}
        Err(fault) => return Ok(Err(fault)),
    }
    crate::hardware::configure_phy_front_end_update(registers);
    let xtal_duty =
        match crystal_duty::<D, _>(timer, registers, FIRST_PASS, record, WaitSite::CrystalDuty) {
            Ok(xtal_duty) => xtal_duty,
            Err(fault) => return Ok(Err(fault)),
        };
    let request = PhyChannelFrequencyInitRequest {
        middle_xtal_duty: xtal_duty.low_frequency.best_candidate,
        outer_xtal_duty: xtal_duty.high_frequency.best_candidate,
    };
    if let Err(fault) = channel_frequency_init::<D, _>(timer, registers, request, record) {
        return Ok(Err(fault));
    }
    *state.cold_results_mut() = ColdResults::new(
        parameter,
        [
            xtal_duty.initial_duty,
            xtal_duty.low_frequency.best_candidate,
            xtal_duty.high_frequency.best_candidate,
        ],
    );
    Ok(Ok(()))
}
