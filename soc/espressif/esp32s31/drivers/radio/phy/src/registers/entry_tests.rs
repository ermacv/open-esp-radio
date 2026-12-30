//! The entries the PHY calls that forward to a tested operation: each run
//! on the journal against the operation it names on a second journal, so
//! that a test reaches the entry itself, over memory of no bits and of
//! every bit set.

use oer_soc_espressif_esp32s31_ip_modem_syscon_block::WifiEnable;

use crate::registers::on_journal::{Hardware, quiet, same_accesses};

fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_take_down_entry_switches_the_parts_off() {
    same(
        |hardware| super::own_fields::switch_off(hardware),
        |hardware| {
            let mut baseband = super::modem_baseband(hardware);
            baseband.set_wifi(WifiEnable::Disabled);
            baseband.set_mac_side(
                oer_soc_espressif_esp32s31_ip_modem_syscon_block::Bit28Opaque::Disabled,
            );
            super::active_power(hardware).disable_frontend_baseband_i2c_power();
        },
    );
}
