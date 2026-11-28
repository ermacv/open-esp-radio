//! The modem's power state: the edge of "any holder" of the modem clock
//! accounting.
//!
//! Whoever writes a modem register needs the modem's register bus clock,
//! the active ICG code and the ICG state maps. So the first hold of any
//! modem clock dependency publishes them, after reading what it finds, and
//! the last release of everything writes that back, the bus clock last.

use oer_chips_esp32s31_pac::{
    Bits, dictionaries::IcgStateMap, hp_sys_clkrst::modem_ctrl0::RegModemClkEn,
};

use crate::radio::phy::RadioPhyRegisters;

/// What the publication found: each field it writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ModemPowerFound {
    bus_clock: RegModemClkEn,
    icg_code: Bits<2>,
    syscon: SysconMaps,
    lpcon: LpconMaps,
}

/// `MODEM_SYSCON.CLK_CONF_POWER_ST`'s maps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SysconMaps {
    zb: IcgStateMap,
    fe: IcgStateMap,
    bt: IcgStateMap,
    wifi: IcgStateMap,
    modem_peri: IcgStateMap,
    modem_apb: IcgStateMap,
}

/// `MODEM_LPCON.CLK_CONF_POWER_ST`'s maps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LpconMaps {
    wifipwr: IcgStateMap,
    coex: IcgStateMap,
    i2c_mst: IcgStateMap,
    lp_apb: IcgStateMap,
}

#[cfg(test)]
impl ModemPowerFound {
    /// A value a test's port gives as found, which no register read.
    pub(crate) const fn for_test() -> Self {
        let none = IcgStateMap::EMPTY;
        Self {
            bus_clock: RegModemClkEn::Disabled,
            icg_code: Bits::constant::<0>(),
            syscon: SysconMaps {
                zb: none,
                fe: none,
                bt: none,
                wifi: none,
                modem_peri: none,
                modem_apb: none,
            },
            lpcon: LpconMaps {
                wifipwr: none,
                coex: none,
                i2c_mst: none,
                lp_apb: none,
            },
        }
    }
}

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// Read the modem's power state as it is, before the first hold's
    /// publication writes it.
    fn modem_power_found(&self) -> ModemPowerFound {
        let syscon = self
            .peripherals
            .modem_syscon_clock_reset
            .read_clk_conf_power_st();
        let lpcon = self.peripherals.modem_lpcon_power.read_clk_conf_power_st();
        ModemPowerFound {
            bus_clock: self
                .peripherals
                .hp_sys_clkrst_radio
                .read_modem_ctrl0()
                .reg_modem_clk_en(),
            icg_code: self
                .peripherals
                .pmu_radio
                .read_hp_active_icg_modem()
                .hp_active_dig_icg_modem_code(),
            syscon: SysconMaps {
                zb: syscon.clk_zb_st_map(),
                fe: syscon.clk_fe_st_map(),
                bt: syscon.clk_bt_st_map(),
                wifi: syscon.clk_wifi_st_map(),
                modem_peri: syscon.clk_modem_peri_st_map(),
                modem_apb: syscon.clk_modem_apb_st_map(),
            },
            lpcon: LpconMaps {
                wifipwr: lpcon.clk_wifipwr_st_map(),
                coex: lpcon.clk_coex_st_map(),
                i2c_mst: lpcon.clk_i2c_mst_st_map(),
                lp_apb: lpcon.clk_lp_apb_st_map(),
            },
        }
    }

    /// The first hold of anything: the bus clock, the active ICG code and
    /// both maps, after reading what they were.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `bootloader_esp32s31.c:53` (the bus
    /// clock); `port/esp32s31/pmu_init.c:93-95,137-139` (the code and its
    /// updates); `modem_clock.c:42-45` with `modem_clock_domain_icg_config`
    /// (the maps). The vendor sets each once and never undoes it.
    pub(crate) fn publish_modem_power_state(&mut self) -> ModemPowerFound {
        let found = self.modem_power_found();
        self.enable_modem_register_bus_clock();
        self.select_hp_active_modem_icg();
        self.apply_modem_icg_selection();
        self.apply_sleep_icg_selection();
        self.prepare_modem_syscon_clock_map();
        self.prepare_shared_modem_clock_map();
        found
    }

    /// The last release of everything: the maps, the code and, last, the
    /// bus clock go back to what the first hold found.
    pub(crate) fn withdraw_modem_power_state(&mut self, found: ModemPowerFound) {
        let ModemPowerFound {
            bus_clock,
            icg_code,
            syscon,
            lpcon,
        } = found;
        self.peripherals
            .modem_lpcon_power
            .modify_clk_conf_power_st(|w| {
                w.set_clk_wifipwr_st_map(lpcon.wifipwr)
                    .set_clk_coex_st_map(lpcon.coex)
                    .set_clk_i2c_mst_st_map(lpcon.i2c_mst)
                    .set_clk_lp_apb_st_map(lpcon.lp_apb);
            });
        self.peripherals
            .modem_syscon_clock_reset
            .modify_clk_conf_power_st(|w| {
                w.set_clk_zb_st_map(syscon.zb)
                    .set_clk_fe_st_map(syscon.fe)
                    .set_clk_bt_st_map(syscon.bt)
                    .set_clk_wifi_st_map(syscon.wifi)
                    .set_clk_modem_peri_st_map(syscon.modem_peri)
                    .set_clk_modem_apb_st_map(syscon.modem_apb);
            });
        self.peripherals.pmu_radio.modify_hp_active_icg_modem(|w| {
            w.set_hp_active_dig_icg_modem_code(icg_code);
        });
        self.apply_modem_icg_selection();
        self.apply_sleep_icg_selection();
        super::ops::restore_modem_register_bus_clock(
            &mut self.peripherals.hp_sys_clkrst_radio,
            bus_clock,
        );
    }
}

#[cfg(test)]
mod tests {
    /// The publication selects the active code and both maps; the
    /// withdrawal gives back every field it found, from either fill.
    #[test]
    fn the_last_release_gives_back_what_the_first_hold_found() {
        for fill in [0, u32::MAX] {
            crate::radio::phy::registers::host::with_registers(fill, |registers| {
                let before = registers.modem_power_found();
                let found = registers.publish_modem_power_state();
                assert_eq!(found, before);
                let published = registers.modem_power_found();
                assert_eq!(
                    published.icg_code,
                    oer_chips_esp32s31_pac::pmu::hp_active_icg_modem::HpActiveDigIcgModemCode::Active
                        .into()
                );
                if fill == 0 {
                    assert_ne!(published, before, "the publication writes");
                }
                registers.withdraw_modem_power_state(found);
                assert_eq!(registers.modem_power_found(), before);
            });
        }
    }
}
