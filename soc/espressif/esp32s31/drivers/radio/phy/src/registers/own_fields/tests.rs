use super::*;
use crate::hooked::with_hardware;
use oer_portable_machine_model::JournalLog;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::BssCbw40Digital;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// Every bit set: the registration's fields at their most.
const ALL: u32 = 0xffff_ffff;

#[test]
fn the_take_down_switches_power_enables_and_resets_off() {
    let log = JournalLog::new(FromFacts);
    log.fill(ALL);
    let read = with_hardware(&log, |hardware| {
        let registers = &mut *hardware.registers;
        switch_off_parts(registers, hardware.phy.proof());
        let parts = registers;
        let baseband = parts
            .modem_syscon_radio
            .read(hardware.phy.proof())
            .read_wifi_bb_cfg();
        (
            baseband.wifi_enable(),
            baseband.bit_28_opaque(),
            ActivePower::new(parts.pmu_active_ck_power.lent()).frontend_baseband_i2c_powered(),
        )
    });
    let (wifi, mac, baseband_i2c) = read;
    assert!(!baseband_i2c, "the baseband's analog-I2C power off");
    assert_eq!(wifi, WifiEnable::Disabled);
    assert_eq!(mac, Bit28Opaque::Disabled);
}

/// The configuration the registration writes and the take-down leaves.
fn config<P: RadioPlaces>(
    parts: &RadioPhyPeripherals<P>,
    phy: &WithPhy,
) -> (
    BssCbw40Digital,
    bool,
    oer_portable_values_bounded::bits::U32<2>,
    oer_portable_values_bounded::bits::U32<6>,
) {
    let baseband = parts.modem_syscon_radio.read(phy).read_wifi_bb_cfg();
    (
        baseband.bss_cbw_40_digital(),
        baseband.bit_11_opaque(),
        baseband.bits_12_13_opaque(),
        parts
            .modem_lpcon_phy_tick
            .read(phy)
            .read_tick_conf()
            .modem_pwr_tick_target(),
    )
}

#[test]
fn configuration_is_left_for_the_next_take() {
    let log = JournalLog::new(FromFacts);
    log.fill(ALL);
    let (before, after) = with_hardware(&log, |hardware| {
        let registers = &mut *hardware.registers;
        let before = config(registers, hardware.phy.proof());
        switch_off_parts(registers, hardware.phy.proof());
        (before, config(registers, hardware.phy.proof()))
    });
    assert_eq!(before, after);
}
