//! Route-owned PMU and upstream radio clock transactions.

use crate::radio::phy::RadioPhyRegisters;

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    #[doc(hidden)]
    pub fn select_hp_active_modem_icg(&mut self) {
        // SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
        use oer_soc_espressif_esp32s31_pac::pmu::hp_active_icg_modem::HpActiveDigIcgModemCode;
        self.peripherals.pmu_radio.modify_hp_active_icg_modem(|w| {
            w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Active.into());
        });
    }

    #[doc(hidden)]
    pub fn apply_modem_icg_selection(&mut self) {
        super::ops::apply_modem_icg_selection(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn apply_sleep_icg_selection(&mut self) {
        super::ops::apply_sleep_icg_selection(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn enable_modem_register_bus_clock(&mut self) {
        super::ops::enable_modem_register_bus_clock(&mut self.peripherals.hp_sys_clkrst_radio);
    }

    #[doc(hidden)]
    pub fn power_on_rf_circuits(&mut self) {
        super::ops::power_on_rf_circuits(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn power_off_rf_circuits(&mut self) {
        super::ops::power_off_rf_circuits(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn tie_baseband_i2c_power(&mut self) {
        super::ops::tie_baseband_i2c_power(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn clear_immediate_clock_power(&mut self) {
        super::ops::clear_immediate_clock_power(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn enable_frontend_baseband_power(&mut self) {
        self.peripherals
            .active_power
            .enable_frontend_baseband_power();
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn active_icg_selection_preserves_inherited_bits_and_other_pmu_words() {
        use oer_soc_espressif_esp32s31_pac::pmu::hp_active_icg_modem;

        for (inherited, selected) in [
            (0x0000_0000, 0x8000_0000),
            (0x4000_0000, 0x8000_0000),
            (0x8000_0000, 0x8000_0000),
            (0xc000_0000, 0x8000_0000),
            (0xffff_ffff, 0xbfff_ffff),
            (0x5555_5555, 0x9555_5555),
            (0xaaaa_aaaa, 0xaaaa_aaaa),
        ] {
            let (code, memory) =
                crate::radio::phy::registers::host::with_registers_memory(inherited, |registers| {
                    registers.select_hp_active_modem_icg();
                    registers
                        .peripherals
                        .pmu_radio
                        .read_hp_active_icg_modem()
                        .hp_active_dig_icg_modem_code_variant()
                });
            assert_eq!(
                code,
                Some(hp_active_icg_modem::HpActiveDigIcgModemCode::Active)
            );
            let (_, words) = memory
                .iter()
                .find(|(part, _)| *part == "pmu_radio")
                .expect("the part's memory");
            for (index, word) in words.iter().enumerate() {
                let expected = if index == hp_active_icg_modem::OFFSET / 4 {
                    selected
                } else {
                    inherited
                };
                assert_eq!(*word, expected, "word {index}");
            }
        }
    }
}
