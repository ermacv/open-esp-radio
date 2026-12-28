//! Register-local operations of the modem's bus gate and of the PMU's radio words.
#![forbid(unsafe_code)]
use oer_portable_machine_mmio::Placement;

// SOURCE: S31_ESP_PACS_SVD.
pub(crate) fn enable_modem_register_bus_clock<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio<P>,
) {
    registers.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Enabled,
        );
    });
}

// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_ESP_PACS_SVD.
pub(crate) fn disable_modem_register_bus_clock<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio<P>,
) {
    registers.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Disabled,
        );
    });
}

// SOURCE: ESP_HAL_63E97BE_S31_MODEM_CLOCK_MAP, S31_PMU_HEADERS.
pub(crate) fn apply_modem_icg_selection<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.trigger_imm_modem_icg_update_dig_icg_modem_en();
}

// SOURCE: ESP_HAL_63E97BE_S31_MODEM_CLOCK_MAP, S31_PMU_HEADERS.
pub(crate) fn apply_sleep_icg_selection<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.trigger_imm_sleep_sysclk_update_dig_icg_switch();
}

/// The modem's clock gates by the code of a modem that sleeps, its value at
/// power-on, and the two updates that make it count.
///
/// SOURCE: S31_PMU_HEADERS (the code's reset value 0,
/// `HpActiveDigIcgModemCode::Sleep`), ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
pub(crate) fn rest_modem_icg<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    use oer_soc_espressif_esp32s31_pac::pmu::hp_active_icg_modem::HpActiveDigIcgModemCode;
    registers.modify_hp_active_icg_modem(|w| {
        w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Sleep.into());
    });
    apply_modem_icg_selection(registers);
    apply_sleep_icg_selection(registers);
}

// SOURCE: S31_PMU_HEADERS.
pub(crate) fn power_on_rf_circuits<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.modify_rf_pwc(|w| {
        w.set_xpd_rf_circuit(oer_soc_espressif_esp32s31_pac::pmu::rf_pwc::XpdRfCircuit::PoweredOn);
    });
}

// SOURCE: S31_PMU_HEADERS.
pub(crate) fn power_off_rf_circuits<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.modify_rf_pwc(|w| {
        w.set_xpd_rf_circuit(oer_soc_espressif_esp32s31_pac::pmu::rf_pwc::XpdRfCircuit::PoweredOff);
    });
}

/// Tie the baseband analog-I2C power high, or release the tie.
///
/// Releasing writes nothing. `TIE_HIGH_XPD_BB_I2C` (bit 28 of
/// `IMM_HP_CK_POWER_0`) is a write trigger: the header classes it so, and a
/// stand run read the word as zero after a write of the bit and after the
/// vendor's clearing write, so the word holds nothing written.
///
/// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS,
/// HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212.
pub(crate) fn tie_baseband_i2c_power<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.trigger_imm_hp_ck_power_0_tie_high_xpd_bb_i2c();
}

/// Write `IMM_HP_CK_POWER_0` whole as zero, as `phy_xpd_rf_new` does at
/// the close: every field is a write trigger, so a zero starts nothing.
///
/// SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907, S31_PMU_HEADERS.
pub(crate) fn clear_immediate_clock_power<P: Placement>(
    registers: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P>,
) {
    registers.trigger_imm_hp_ck_power_0(|_| {});
}

#[cfg(test)]
mod tests {
    use super::tie_baseband_i2c_power;
    use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuRadio};
    use std::vec;

    /// `IMM_HP_CK_POWER_0`, the word of the immediate clock ties.
    const IMM_HP_CK_POWER_0: usize = 0xf0;

    #[test]
    fn the_tie_stores_its_one_trigger() {
        for fill in [0, u32::MAX] {
            let mut memory = vec![fill; instances::pmu::SIZE.div_ceil(4)];
            let mut expected = memory.clone();
            tie_baseband_i2c_power(&mut PmuRadio::host(&mut memory).expect("PMU"));
            expected[IMM_HP_CK_POWER_0 / 4] = 1 << 28;
            assert_eq!(memory, expected, "the tie stores its one trigger");
        }
    }
}
