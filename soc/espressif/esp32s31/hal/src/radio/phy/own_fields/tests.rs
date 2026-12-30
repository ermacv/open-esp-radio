use super::*;
use crate::radio::over_journal::with_hardware;
use oer_portable_machine_mmio::StandsOn;
use oer_portable_machine_model::JournalLog;
use oer_soc_espressif_esp32s31_pac::{
    modem_lpcon::clocks as low_power, modem_syscon::clocks as modem_system,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// Every bit set: the registration's fields at their most.
const ALL: u32 = 0xffff_ffff;

#[test]
fn the_take_down_switches_power_enables_and_resets_off() {
    let log = JournalLog::new(FromFacts);
    log.fill(ALL);
    let read = with_hardware(&log, |hardware| {
        let registers = &mut *hardware.registers;
        switch_off_parts(&mut registers.peripherals, hardware.phy.proof());
        let parts = &registers.peripherals;
        let baseband = parts
            .modem_syscon_radio
            .read(hardware.phy.proof())
            .read_wifi_bb_cfg();
        (
            baseband.wifi_enable(),
            baseband.bit_28_opaque(),
            parts.active_power.frontend_baseband_i2c_powered(),
        )
    });
    let (wifi, mac, baseband_i2c) = read;
    assert!(!baseband_i2c, "the baseband's analog-I2C power off");
    assert_eq!(wifi, WifiEnable::Disabled);
    assert_eq!(mac, Bit28Opaque::Disabled);
}

/// The configuration the registration writes and the take-down leaves.
fn config<
    P: RadioPlaces<
            LowPower: StandsOn<low_power::Bus, ()>,
            ModemSystem: StandsOn<modem_system::Bus, ()>,
        >,
>(
    parts: &RadioPhyParts<P>,
) -> (
    oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital,
    bool,
    oer_portable_values_bounded::bits::U32<2>,
    oer_portable_values_bounded::bits::U32<6>,
) {
    let baseband = parts.modem_syscon_radio.read(&()).read_wifi_bb_cfg();
    (
        baseband.bss_cbw_40_digital(),
        baseband.bit_11_opaque(),
        baseband.bits_12_13_opaque(),
        parts
            .modem_lpcon_phy_tick
            .read(&())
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
        let before = config(&registers.peripherals);
        switch_off_parts(&mut registers.peripherals, hardware.phy.proof());
        (before, config(&registers.peripherals))
    });
    assert_eq!(before, after);
}
