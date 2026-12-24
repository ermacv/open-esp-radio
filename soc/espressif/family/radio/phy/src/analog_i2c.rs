//! The RF circuits' power and the baseband I2C's tie around the analog
//! bus's opening. SOURCE(esp32s31): complete libphy `phy_open_i2c_xpd_new`.
//!
//! The vendor's function also reads the peripheral (SAR) analog I2C's power
//! and reset and switches them on where it finds them off. That word is the
//! temperature sensor's device's, powered by its owner before a
//! registration; the PHY neither reads nor writes it.

pub trait AnalogI2cPowerAccess {
    fn set_rf_circuit_power(&mut self, enabled: bool);
    fn set_bb_i2c_power_tie(&mut self, enabled: bool);
}

pub fn prepare_open_i2c_pre_delay(registers: &mut impl AnalogI2cPowerAccess) {
    registers.set_rf_circuit_power(false);
    registers.set_bb_i2c_power_tie(false);
}

pub fn complete_open_i2c_power(registers: &mut impl AnalogI2cPowerAccess) {
    registers.set_rf_circuit_power(true);
    registers.set_bb_i2c_power_tie(true);
}

#[cfg(test)]
mod tests;
