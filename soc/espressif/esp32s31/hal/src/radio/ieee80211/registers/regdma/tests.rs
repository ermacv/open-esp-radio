//! The no-power-save REGDMA link over host memory.

use crate::radio::ieee80211::registers::HostWords;

#[test]
fn regdma_link_selects_the_no_power_save_link() {
    let mut memory = HostWords::filled(0);
    let mut owners = memory.owners();
    owners
        .registers
        .power
        .select_wifi_no_power_save_regdma_link();
    assert_eq!(
        owners
            .registers
            .power
            .regdma_control
            .read_regdma_control()
            .active_link()
            .to_u8(),
        4
    );
}
