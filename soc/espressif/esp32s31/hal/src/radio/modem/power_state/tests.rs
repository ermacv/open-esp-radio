use super::*;
use crate::radio::phy::registers::host::with_registers;
use oer_soc_espressif_esp32s31_pac::dictionaries::IcgStateMap;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
use oer_soc_espressif_esp32s31_pac::pmu::hp_active_icg_modem::HpActiveDigIcgModemCode;

/// The power state's fields as the registers hold them.
fn read<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &RadioPhyRegisters<P>,
) -> (
    RegModemClkEn,
    oer_portable_values_bounded::bits::U32<2>,
    [IcgStateMap; 10],
) {
    let parts = &registers.peripherals;
    let syscon = parts.modem_syscon_clocks.maps();
    let lpcon = parts.modem_lpcon_power.maps();
    (
        parts
            .hp_sys_clkrst_radio
            .read_modem_ctrl0()
            .reg_modem_clk_en(),
        parts
            .pmu_radio
            .read_hp_active_icg_modem()
            .hp_active_dig_icg_modem_code(),
        [
            syscon.clk_zb_st_map(),
            syscon.clk_fe_st_map(),
            syscon.clk_bt_st_map(),
            syscon.clk_wifi_st_map(),
            syscon.clk_modem_peri_st_map(),
            syscon.clk_modem_apb_st_map(),
            lpcon.clk_wifipwr_st_map(),
            lpcon.clk_coex_st_map(),
            lpcon.clk_i2c_mst_st_map(),
            lpcon.clk_lp_apb_st_map(),
        ],
    )
}

/// The publication selects the active code and opens the bus; the
/// withdrawal writes the idle values whatever the registers held before
/// the publication, an image that is not the reset one among them.
#[test]
fn the_last_release_writes_the_idle_values_whatever_was_there_before() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        with_registers(fill, |registers| {
            registers.publish_modem_power_state();
            let (bus, code, _) = read(registers);
            assert_eq!(bus, RegModemClkEn::Enabled);
            assert_eq!(code, HpActiveDigIcgModemCode::Active.into());
            registers.withdraw_modem_power_state();
            assert_eq!(
                read(registers),
                (
                    RegModemClkEn::Disabled,
                    HpActiveDigIcgModemCode::Sleep.into(),
                    [IcgStateMap::EMPTY; 10]
                ),
                "fill {fill:#x}"
            );
        });
    }
}
