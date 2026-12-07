//! The family port's translation of its flags into the owner's power
//! atoms, on the journal of register accesses: each flag against the atom
//! it names on a second journal, over memory of no bits and of every bit
//! set.

use oer_chips_family_radio_phy::analog_i2c::AnalogI2cPowerAccess;

use crate::{
    radio::phy::on_journal::{quiet, same_accesses},
    system::owner::SharedPhyAccess,
};

#[test]
fn each_flag_of_the_power_port_is_the_atom_it_names() {
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                let mut port = super::power_port(hardware);
                // Each tie between two atoms, so that its place is seen.
                port.set_rf_circuit_power(true);
                port.set_bb_i2c_power_tie(true);
                port.set_rf_circuit_power(false);
                port.set_bb_i2c_power_tie(false);
                port.set_analog_i2c_power(true);
                port.set_analog_i2c_power(false);
                port.set_analog_i2c_reset_released(true);
                port.set_analog_i2c_reset_released(false);
                let _powered = port.analog_i2c_is_powered();
                let _released = port.analog_i2c_reset_is_released();
            },
            |hardware| {
                hardware.power_on_rf_circuits();
                hardware.tie_baseband_i2c_power();
                hardware.power_off_rf_circuits();
                // The tie's release writes nothing: it is a write trigger.
                hardware.power_on_analog_i2c();
                hardware.power_off_analog_i2c();
                hardware.release_analog_i2c_reset();
                hardware.assert_analog_i2c_reset();
                let _powered = hardware.analog_i2c_is_powered();
                let _released = hardware.analog_i2c_reset_is_released();
            },
        );
    }
}

#[test]
fn each_reader_of_the_power_port_reads_what_its_atom_wrote() {
    use oer_tools_test_journal::JournalLog;

    use crate::radio::phy::on_journal::on_journal;
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(quiet());
        on_journal(&mut log, fill, |hardware| {
            let mut port = super::power_port(hardware);
            port.set_analog_i2c_power(true);
            assert!(port.analog_i2c_is_powered());
            port.set_analog_i2c_power(false);
            assert!(!port.analog_i2c_is_powered());
            port.set_analog_i2c_reset_released(true);
            assert!(port.analog_i2c_reset_is_released());
            port.set_analog_i2c_reset_released(false);
            assert!(!port.analog_i2c_reset_is_released());
        });
    }
}

#[test]
fn the_front_end_baseband_power_is_the_atom_it_names() {
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| super::enable_frontend_baseband_power(hardware),
            |hardware| hardware.enable_frontend_baseband_power(),
        );
    }
}
