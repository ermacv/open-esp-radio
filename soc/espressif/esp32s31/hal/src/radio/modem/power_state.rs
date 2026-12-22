//! The modem's power state: the edge of "any holder" of the modem clock
//! accounting.
//!
//! Whoever writes a modem register needs the modem's register bus clock,
//! the active ICG code and the ICG state maps. So the first hold of any
//! modem clock dependency publishes them, and the last release of
//! everything withdraws them to known idle values, the bus clock last:
//! the register reset values, read nowhere first. The radio is the words'
//! one writer at run time; the vendor's bootloader opens the bus clock
//! before the radio exists, and the radio closes it at rest.

use oer_soc_espressif_esp32s31_pac::{
    dictionaries::IcgStateMap, pmu::hp_active_icg_modem::HpActiveDigIcgModemCode,
};

use crate::radio::phy::RadioPhyRegisters;

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// The first hold of anything: the bus clock, the active ICG code and
    /// both maps.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `bootloader_esp32s31.c:53` (the bus
    /// clock); `port/esp32s31/pmu_init.c:93-95,137-139` (the code and its
    /// updates); `modem_clock.c:42-45` with `modem_clock_domain_icg_config`
    /// (the maps). The vendor sets each once and never undoes it.
    pub(crate) fn publish_modem_power_state(&mut self) {
        self.enable_modem_register_bus_clock();
        self.select_hp_active_modem_icg();
        self.apply_modem_icg_selection();
        self.apply_sleep_icg_selection();
        self.prepare_modem_syscon_clock_map();
        self.prepare_shared_modem_clock_map();
    }

    /// The last release of everything: the maps empty, the code its reset
    /// value and, last, the bus clock disabled.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_MODEM_LPCON_STRUCT and
    /// S31_PMU_HEADERS (each field's reset value 0: `IcgStateMap::EMPTY`,
    /// `HpActiveDigIcgModemCode::Sleep`, `RegModemClkEn::Disabled`);
    /// HW_S31_RADIO_POWER_ON_WORDS_20261128 (the power-on code and maps
    /// read the same; the bus clock the vendor's bootloader opens).
    pub(crate) fn withdraw_modem_power_state(&mut self) {
        let none = IcgStateMap::EMPTY;
        self.peripherals
            .modem_lpcon_power
            .modify_clk_conf_power_st(|w| {
                w.set_clk_wifipwr_st_map(none)
                    .set_clk_coex_st_map(none)
                    .set_clk_i2c_mst_st_map(none)
                    .set_clk_lp_apb_st_map(none);
            });
        self.peripherals
            .modem_syscon_clock_reset
            .modify_clk_conf_power_st(|w| {
                w.set_clk_zb_st_map(none)
                    .set_clk_fe_st_map(none)
                    .set_clk_bt_st_map(none)
                    .set_clk_wifi_st_map(none)
                    .set_clk_modem_peri_st_map(none)
                    .set_clk_modem_apb_st_map(none);
            });
        self.peripherals.pmu_radio.modify_hp_active_icg_modem(|w| {
            w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Sleep.into());
        });
        self.apply_modem_icg_selection();
        self.apply_sleep_icg_selection();
        super::ops::disable_modem_register_bus_clock(&mut self.peripherals.hp_sys_clkrst_radio);
    }
}

#[cfg(test)]
mod tests;
