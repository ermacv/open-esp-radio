//! The no-power-save REGDMA link over the journal of register accesses.

use crate::radio::ieee80211::registers::over::Registers;

#[test]
fn regdma_link_selects_the_no_power_save_link() {
    let memory = Registers::filled(0);
    let mut registers = memory.owners();
    registers.power.select_wifi_no_power_save_regdma_link();
    assert_eq!(
        registers
            .power
            .regdma_control
            .read_regdma_control()
            .active_link()
            .to_u8(),
        4
    );
}
