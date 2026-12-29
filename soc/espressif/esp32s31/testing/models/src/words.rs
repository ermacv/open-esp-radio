//! The words of the chip's blocks that a comparison with the vendor's steps names, each by its
//! block's region and its offset, and the bits that it tests: of the blocks that have no model of
//! their own. A unit's words lie with its model.

use oer_portable_machine_model::{Region, offset};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac as pac;

use crate::regions;

/// A word of a block on the journal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Word {
    /// Its block's region.
    pub region: Region,
    /// Its byte offset in the block.
    pub offset: Offset,
}

/// `PMU.IMM_HP_CK_POWER_0`: the baseband I2C tie's trigger word.
pub const BB_I2C_TIE: Word = Word {
    region: regions::pmu::REGION,
    offset: offset!(pac::pmu::imm_hp_ck_power_0::OFFSET),
};

/// `PMU.ANA_PERI_PWR_CTRL`: the SAR's analog I2C power and reset.
pub const SAR_POWER_WORD: Word = Word {
    region: regions::pmu::REGION,
    offset: offset!(pac::pmu::ana_peri_pwr_ctrl::OFFSET),
};
/// The SAR's analog I2C powered (`XPD_PERIF_I2C`).
pub const SAR_POWERED: u32 = pac::pmu::ana_peri_pwr_ctrl::XPD_PERIF_I2C_MASK;
/// The SAR's analog I2C out of reset (`RSTB_PERIF_I2C`).
pub const SAR_RESET_RELEASED: u32 = pac::pmu::ana_peri_pwr_ctrl::RSTB_PERIF_I2C_MASK;

/// `LP_AON_CLKRST.RTC_SAR2_PWDET_CCT`: the SAR2's mode as the power detector.
pub const POWER_DETECTOR_MODE: Word = Word {
    region: regions::lp_aon_clkrst::REGION,
    offset: offset!(pac::lp_aonclkrst::rtc_sar2_pwdet_cct::OFFSET),
};

/// `LP_PERI_CLKRST.TSENS_CTRL`: the temperature sensor's clock and reset.
pub const SENSOR_CLOCK_RESET: Word = Word {
    region: regions::lp_periclkrst::REGION,
    offset: offset!(pac::lp_peri_clkrst::tsens_ctrl::OFFSET),
};
/// The sensor's clock enabled (`LP_TSENS_CLK_EN`).
pub const SENSOR_CLOCK: u32 = pac::lp_peri_clkrst::tsens_ctrl::LP_TSENS_CLK_EN_MASK;
/// The sensor's reset asserted (`LP_TSENS_RST_EN`).
pub const SENSOR_RESET: u32 = pac::lp_peri_clkrst::tsens_ctrl::LP_TSENS_RST_EN_MASK;
