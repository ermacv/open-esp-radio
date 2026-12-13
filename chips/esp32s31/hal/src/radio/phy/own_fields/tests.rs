use super::*;
use crate::radio::phy::registers::host::with_registers_memory;

/// Every bit set: the registration's fields at their most.
const ALL: u32 = 0xffff_ffff;

#[test]
fn the_take_down_switches_power_enables_and_resets_off() {
    let (read, _) = with_registers_memory(ALL, |registers| {
        switch_off_parts(&mut registers.peripherals);
        let parts = &registers.peripherals;
        let analog = parts.pmu_radio.read_ana_peri_pwr_ctrl();
        let baseband = parts.modem_syscon_radio.read_wifi_bb_cfg();
        (
            analog.rstb_perif_i2c(),
            analog.xpd_perif_i2c(),
            baseband.wifi_enable(),
            baseband.bit_28_opaque(),
            parts.active_power.frontend_baseband_i2c_powered(),
        )
    });
    let (reset_released, powered, wifi, mac, baseband_i2c) = read;
    assert!(!baseband_i2c, "the baseband's analog-I2C power off");
    assert!(!reset_released, "the analog-I2C reset asserted");
    assert!(!powered, "the analog-I2C power off");
    assert_eq!(wifi, WifiEnable::Disabled);
    assert_eq!(mac, Bit28Opaque::Disabled);
}

/// The configuration the registration writes and the take-down leaves.
fn config<P: RadioPlacement>(
    parts: &RadioPhyParts<P>,
) -> (
    oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital,
    bool,
    oer_portable_bounded::bits::U32<2>,
    oer_portable_bounded::bits::U32<6>,
) {
    let baseband = parts.modem_syscon_radio.read_wifi_bb_cfg();
    (
        baseband.bss_cbw_40_digital(),
        baseband.bit_11_opaque(),
        baseband.bits_12_13_opaque(),
        parts
            .modem_lpcon_phy_tick
            .read_tick_conf()
            .modem_pwr_tick_target(),
    )
}

#[test]
fn configuration_is_left_for_the_next_take() {
    let ((before, after), _) = with_registers_memory(ALL, |registers| {
        let before = config(&registers.peripherals);
        switch_off_parts(&mut registers.peripherals);
        (before, config(&registers.peripherals))
    });
    assert_eq!(before, after);
}
