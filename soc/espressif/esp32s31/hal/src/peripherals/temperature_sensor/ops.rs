//! What the chip does around the temperature sensor's unit (`ip/espressif/tsens`): its clock
//! and its reset, and the power and the reset of the analog side it stands on.

#![forbid(unsafe_code)]

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::lp_peri_clkrst::LpPericlkrst;

/// Enable or disable the LP temperature-sensor peripheral clock.
///
/// SOURCE: BLOB_LIBPHY_PHY_TSENS_READ_INIT.
pub(crate) fn set_clock<P: Placement>(
    periclkrst: &mut LpPericlkrst<P>,
    clock: oer_soc_espressif_esp32s31_pac::lp_peri_clkrst::tsens_ctrl::LpTsensClkEn,
) {
    periclkrst.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_clk_en(clock);
    });
}

/// Assert or release the first-owner TSENS peripheral reset.
///
/// SOURCE: IDF_S31_TSENS_POWER_LIFECYCLE.
pub(crate) fn set_reset<P: Placement>(
    periclkrst: &mut LpPericlkrst<P>,
    reset: oer_soc_espressif_esp32s31_pac::dictionaries::Reset,
) {
    periclkrst.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_rst_en(reset);
    });
}

/// Hold the peripheral (SAR) analog I2C in reset.
// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
pub(crate) fn hold_sar_reset<P: Placement>(
    sar: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P>,
) {
    sar.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_rstb_perif_i2c();
    });
}

/// Release the peripheral (SAR) analog I2C's reset.
// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
pub(crate) fn release_sar_reset<P: Placement>(
    sar: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P>,
) {
    sar.modify_ana_peri_pwr_ctrl(|w| {
        w.set_rstb_perif_i2c();
    });
}

/// Power the peripheral (SAR) analog I2C on.
// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
pub(crate) fn power_on_sar<P: Placement>(
    sar: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P>,
) {
    sar.modify_ana_peri_pwr_ctrl(|w| {
        w.set_xpd_perif_i2c();
    });
}

/// Power the peripheral (SAR) analog I2C off.
// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
pub(crate) fn power_off_sar<P: Placement>(
    sar: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P>,
) {
    sar.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_xpd_perif_i2c();
    });
}
