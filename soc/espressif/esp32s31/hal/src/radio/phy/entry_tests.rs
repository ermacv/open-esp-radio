//! The entries the PHY calls that forward to a tested operation: each run
//! on the journal against the operation it names on a second journal, so
//! that a test reaches the entry itself, over memory of no bits and of
//! every bit set.

use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;

use crate::{
    phy_blocks_mut,
    radio::phy::on_journal::{Hardware, on_journal, quiet, same_accesses},
    system::owner::PhyInitializationAccess,
};

fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_command_memory_entry_loads_the_entries_of_its_inputs() {
    let inputs =
        super::i2c::commands::PhyI2cCommandMemoryInputs::new(0x11, 0x22, 0x33, 0x3e, 0x55, 0x66);
    same(
        |hardware| super::i2c::configure_command_memory(hardware, inputs),
        |hardware| {
            crate::system::owner::analog_bus_mut(hardware)
                .load_command_memory(|slot| inputs.command_memory_entry(slot));
        },
    );
}

#[test]
fn the_take_down_entry_switches_the_parts_off() {
    same(
        |hardware| super::own_fields::switch_off(hardware),
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            blocks.modem_syscon_radio.set_wifi(WifiEnable::Disabled);
            blocks.modem_syscon_radio.set_mac_side(
                oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::Bit28Opaque::Disabled,
            );
            blocks.active_power.disable_frontend_baseband_i2c_power();
        },
    );
}

#[test]
fn each_registration_retires_the_one_before() {
    let mut log = oer_portable_machine_model::JournalLog::new(quiet());
    on_journal(&mut log, 0, |hardware| {
        let first = hardware.begin_registration().epoch();
        let second = hardware.begin_registration().epoch();
        assert_ne!(first, second);
    });
}
