//! The analog side of the converters: `ANA_PERI_PWR_CTRL`, the power and the reset of the
//! peripheral (SAR) analog I2C.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_settle::SettleLimit;
use oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c;

use crate::Placed;

/// Named minimum settle between asserting SAR-I2C reset and enabling power.
pub const SAR_I2C_RESET_SETTLE: SettleLimit = SettleLimit::constant::<1>();

/// The analog side that the temperature sensor stands on: the power and the reset of the
/// peripheral (SAR) analog I2C, whose SAR block holds the sensor's range.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SarSide<P: Placement = Placed> {
    word: PmuSarI2c<P>,
}

impl<P: Placement> SarSide<P> {
    /// The device over its part.
    pub const fn new(word: PmuSarI2c<P>) -> Self {
        Self { word }
    }

    /// Its part again.
    pub fn into_part(self) -> PmuSarI2c<P> {
        self.word
    }

    /// Its reset held, `settle` ([`SAR_I2C_RESET_SETTLE`]), its power, its reset released. Its
    /// bytes have their reset's values behind it (HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225).
    pub fn power_on(&mut self, settle: impl FnOnce()) {
        self.hold_reset();
        settle();
        // SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
        self.word.modify_ana_peri_pwr_ctrl(|w| {
            w.set_xpd_perif_i2c();
        });
        // SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
        self.word.modify_ana_peri_pwr_ctrl(|w| {
            w.set_rstb_perif_i2c();
        });
    }

    /// Its power off, its reset held.
    pub fn switch_off(&mut self) {
        // SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
        self.word.modify_ana_peri_pwr_ctrl(|w| {
            w.clear_xpd_perif_i2c();
        });
        self.hold_reset();
    }

    /// Hold the peripheral (SAR) analog I2C in reset.
    // SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS.
    fn hold_reset(&mut self) {
        self.word.modify_ana_peri_pwr_ctrl(|w| {
            w.clear_rstb_perif_i2c();
        });
    }

    /// Its power and reset word as the record keeps it: a diagnostic's
    /// reading. Writes nothing.
    pub fn observe_power_word(&self) -> u32 {
        self.word.read_ana_peri_pwr_ctrl().record_word()
    }
}
