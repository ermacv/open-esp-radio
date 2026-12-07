//! The entries the PHY calls that forward to a tested operation: each run
//! on the journal against the operation it names on a second journal, so
//! that a test reaches the entry itself, over memory of no bits and of
//! every bit set.

use oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;

use crate::{
    phy_blocks_mut,
    radio::phy::on_journal::{Hardware, on_journal, quiet, same_accesses},
    system::owner::{PhyInitializationAccess, SharedPhyAccess},
    types::{PhyRxGainDcCalibration, PhyTxPowerTracking},
};

fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_saturation_and_11b_entries_are_their_agc_operations() {
    use super::agc::{self, ops};
    same(
        |hardware| agc::enable_rf_rx_saturation(hardware),
        |hardware| ops::enable_rf_rx_saturation(&mut phy_blocks_mut(hardware).phy_agc_oracle),
    );
    same(
        |hardware| agc::disable_rf_rx_saturation(hardware),
        |hardware| ops::disable_rf_rx_saturation(&mut phy_blocks_mut(hardware).phy_agc_oracle),
    );
    same(
        |hardware| agc::disable_rx_11b_optimization(hardware),
        |hardware| {
            ops::disable_rx_11b_optimization(&mut phy_blocks_mut(hardware).phy_agc_oracle);
        },
    );
}

#[test]
fn the_tracking_and_dc_calibration_entries_write_the_value_given() {
    use super::baseband::{self, ops};
    for tracking in [PhyTxPowerTracking::Enabled, PhyTxPowerTracking::Disabled] {
        same(
            |hardware| baseband::configure_tx_power_tracking(hardware, tracking),
            |hardware| {
                ops::configure_tx_power_tracking(
                    &mut phy_blocks_mut(hardware).phy_baseband_config_oracle,
                    tracking,
                );
            },
        );
    }
    for calibration in [
        PhyRxGainDcCalibration::Enabled,
        PhyRxGainDcCalibration::Disabled,
    ] {
        same(
            |hardware| hardware.set_rx_gain_dc_calibration(calibration),
            |hardware| {
                ops::set_rx_gain_dc_calibration(
                    &mut phy_blocks_mut(hardware).phy_baseband_config_oracle,
                    calibration,
                );
            },
        );
    }
}

#[test]
fn the_calibration_clock_s_disable_is_its_clock_operation() {
    same(
        |hardware| hardware.disable_phy_calibration_clock(),
        |hardware| {
            super::clock::ops::disable_calibration_clock(
                &mut phy_blocks_mut(hardware).phy_clock_oracle,
            );
        },
    );
}

#[test]
fn the_wifi_enable_entries_write_the_wifi_enable_each_way() {
    for (enable, value) in [(true, WifiEnable::Enabled), (false, WifiEnable::Disabled)] {
        same(
            |hardware| {
                if enable {
                    super::frequency::enable_wifi(hardware);
                } else {
                    super::frequency::disable_wifi(hardware);
                }
            },
            |hardware| {
                phy_blocks_mut(hardware)
                    .modem_syscon_radio
                    .modify_wifi_bb_cfg(|w| {
                        w.set_wifi_enable(value);
                    });
            },
        );
    }
}

#[test]
fn the_command_memory_entry_loads_the_entries_of_its_inputs() {
    let inputs =
        super::i2c::commands::PhyI2cCommandMemoryInputs::new(0x11, 0x22, 0x33, 0x3e, 0x55, 0x66);
    same(
        |hardware| super::i2c::configure_command_memory(hardware, inputs),
        |hardware| {
            crate::peripherals::analog_bus::load_command_memory(
                &mut phy_blocks_mut(hardware).phy_i2c_command_ram,
                |slot| inputs.command_memory_entry(slot),
            );
        },
    );
}

#[test]
fn the_take_down_entry_switches_the_parts_off() {
    same(
        |hardware| super::own_fields::switch_off(hardware),
        |hardware| {
            hardware.assert_analog_i2c_reset();
            hardware.power_off_analog_i2c();
            let blocks = phy_blocks_mut(hardware);
            blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                w.set_wifi_enable(WifiEnable::Disabled);
            });
            blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                w.set_bit_28_opaque(
                    oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::Bit28Opaque::Disabled,
                );
            });
            blocks.active_power.disable_frontend_baseband_i2c_power();
        },
    );
}

#[test]
fn each_registration_retires_the_one_before() {
    let mut log = oer_tools_test_journal::JournalLog::new(quiet());
    on_journal(&mut log, 0, |hardware| {
        let first = hardware.begin_registration().epoch();
        let second = hardware.begin_registration().epoch();
        assert_ne!(first, second);
    });
}

#[test]
fn the_bluetooth_restore_entries_refuse_without_tsens_and_out_of_phase() {
    use super::i2c::{
        BluetoothTxPowerControlError, BluetoothTxPowerControlOperation,
        BluetoothTxPowerControlTransaction, observe_bluetooth_tx_power_control,
        start_bluetooth_tx_power_control,
    };
    let mut log = oer_tools_test_journal::JournalLog::new(quiet());
    on_journal(&mut log, 0, |hardware| {
        let mut prepare = BluetoothTxPowerControlTransaction::new(
            BluetoothTxPowerControlOperation::PrepareRestore,
        );
        assert_eq!(
            observe_bluetooth_tx_power_control(&mut prepare, hardware),
            Err(BluetoothTxPowerControlError::WrongAction)
        );
        assert_eq!(
            start_bluetooth_tx_power_control(&mut prepare, hardware),
            Err(BluetoothTxPowerControlError::TemperatureUnavailable)
        );
    });
}
