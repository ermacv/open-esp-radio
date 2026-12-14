//! Analog-I2C power/reset order. SOURCE: complete libphy phy_open_i2c_xpd_new.

pub trait AnalogI2cPowerAccess {
    fn set_rf_circuit_power(&mut self, enabled: bool);
    fn set_bb_i2c_power_tie(&mut self, enabled: bool);
    fn analog_i2c_is_powered(&self) -> bool;
    fn set_analog_i2c_power(&mut self, enabled: bool);
    fn analog_i2c_reset_is_released(&self) -> bool;
    fn set_analog_i2c_reset_released(&mut self, released: bool);
}

pub fn prepare_open_i2c_pre_delay(registers: &mut impl AnalogI2cPowerAccess) {
    registers.set_rf_circuit_power(false);
    registers.set_bb_i2c_power_tie(false);
}

/// The RF circuits' power and the baseband I2C's tie are the PHY's, written
/// by their place. The peripheral (SAR) analog I2C's power and reset are
/// not: the word is shared with the temperature sensor's power, and the
/// two reads stand for the vendor's count of its users. Its state at a
/// registration is not one fact: the power-on value leaves it powered and
/// out of reset (SOURCE: `registers/evidence/hw-radio-rest.toml`,
/// `PMU.ANA_PERI_PWR_CTRL 0xc0000000` after a verified power cycle), a
/// take-down leaves it off and in reset, and the sensor's acquire powers it
/// before a wake's call.
pub fn complete_open_i2c_power_and_reset(registers: &mut impl AnalogI2cPowerAccess) {
    registers.set_rf_circuit_power(true);
    registers.set_bb_i2c_power_tie(true);

    if !registers.analog_i2c_is_powered() {
        registers.set_analog_i2c_power(true);
        registers.set_analog_i2c_reset_released(false);
        registers.set_analog_i2c_reset_released(true);
    }
    if !registers.analog_i2c_reset_is_released() {
        registers.set_analog_i2c_reset_released(true);
    }
}

#[cfg(test)]
mod tests;
