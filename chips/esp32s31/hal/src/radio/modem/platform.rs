//! Route-owned PMU and upstream radio clock transactions.

use crate::radio::phy::RadioPhyRegisters;

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    #[doc(hidden)]
    pub fn select_hp_active_modem_icg(&mut self) {
        // SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
        use oer_chips_esp32s31_pac::pmu::hp_active_icg_modem::HpActiveDigIcgModemCode;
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
    pub fn analog_i2c_is_powered(&self) -> bool {
        self.peripherals
            .pmu_radio
            .read_ana_peri_pwr_ctrl()
            .xpd_perif_i2c()
    }

    #[doc(hidden)]
    pub fn power_on_analog_i2c(&mut self) {
        super::ops::power_on_analog_i2c(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn power_off_analog_i2c(&mut self) {
        super::ops::power_off_analog_i2c(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn analog_i2c_reset_is_released(&self) -> bool {
        self.peripherals
            .pmu_radio
            .read_ana_peri_pwr_ctrl()
            .rstb_perif_i2c()
    }

    #[doc(hidden)]
    pub fn release_analog_i2c_reset(&mut self) {
        super::ops::release_analog_i2c_reset(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn assert_analog_i2c_reset(&mut self) {
        super::ops::assert_analog_i2c_reset(&mut self.peripherals.pmu_radio);
    }

    #[doc(hidden)]
    pub fn enable_frontend_baseband_power(&mut self) {
        super::ops::enable_frontend_baseband_power(&mut self.peripherals.pmu_radio);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_chips_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadioWords;
    use oer_portable_mmio::Registers;

    #[test]
    fn active_icg_selection_preserves_inherited_bits_and_other_pmu_words() {
        use oer_chips_esp32s31_pac::pmu::{PmuRadio, hp_active_icg_modem};

        for (inherited, selected) in [
            (0x0000_0000, 0x8000_0000),
            (0x4000_0000, 0x8000_0000),
            (0x8000_0000, 0x8000_0000),
            (0xc000_0000, 0x8000_0000),
            (0xffff_ffff, 0xbfff_ffff),
            (0x5555_5555, 0x9555_5555),
            (0xaaaa_aaaa, 0xaaaa_aaaa),
        ] {
            crate::radio::phy::registers::host::with_registers(inherited, |registers| {
                registers.select_hp_active_modem_icg();
                let pmu = &registers.peripherals.pmu_radio;
                assert_eq!(
                    pmu.read_hp_active_icg_modem()
                        .hp_active_dig_icg_modem_code_variant(),
                    Some(hp_active_icg_modem::HpActiveDigIcgModemCode::Active),
                );
                for (index, &offset) in
                    PmuRadio::<oer_portable_mmio::Host<'_>>::RADIO_PHY_REGISTER_IMAGE_OFFSETS
                        .iter()
                        .enumerate()
                {
                    let expected = if offset == hp_active_icg_modem::OFFSET as u32 {
                        selected
                    } else {
                        inherited
                    };
                    assert_eq!(pmu.radio_phy_register_image(index), Some(expected));
                }
            });
        }
    }
}
