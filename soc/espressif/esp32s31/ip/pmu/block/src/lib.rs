#![no_std]
#![forbid(unsafe_code)]

//! The PMU's clock power: one device a PAC partition.
//!
//! - [`BootPower`] (`PmuBootClock`): the PLLs' immediate ties and the PSRAM
//!   PHY's supply, the bootstrap's;
//! - [`ActivePower`] (`PmuActiveCkPower`): the active state's clock power, its
//!   system clock, control and bias, in the bootstrap's stage ([`Plls`]) or the
//!   radio's ([`Radio`]);
//! - [`CoreSupply`] (`PmuCoreSupply`): the regulators of the harts' domain and of the
//!   LP system in the active state;
//! - [`RadioSupply`] (`PmuRadio`): the RF circuits' power and the baseband's analog bus's tie, the
//!   bootstrap's to put at rest and the PHY's from then on;
//! - [`ModemGating`] (`PmuModemGating`): the code that gates the modem's clocks, the bootstrap's to put
//!   at rest and the radio's clocks' from then on;
//! - [`SarSide`] (`PmuSarI2c`): the analog side that the temperature sensor stands on;
//! - [`SleepState`] (`PmuSleepState`) and [`SleepControl`] (`PmuSleepControl`): what the unit applies in a sleep, and the
//!   request of one;
//! - [`LpCore`] (`PmuLpCore`): the third core's sleep, by which the bootstrap
//!   holds it.
//!
//! Each field has one writer: the CPU clock's lane and the memory PLL's
//! lane of the ties are two atoms, each with its own order.

#[cfg(test)]
extern crate std;

mod active;
mod gating;
mod lp_core;
mod radio;
mod sar;
mod sleep;
mod supply;

pub use active::{ActivePower, Plls, Radio};
pub use gating::ModemGating;
pub use lp_core::LpCore;
pub use radio::RadioSupply;
pub use sar::{SAR_I2C_RESET_SETTLE, SarSide};
pub use sleep::{
    Depth, RawOutcome, RejectCauses, SleepClocks, SleepControl, SleepState, SleepWaits, WakeBy,
    WakeCauses,
};
pub use supply::{ACTIVE_OUTPUT, CoreSupply, Drive, LoopCodes};

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_voltage::Microvolts;
use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuBootClock};

/// The PMU's place in the chip: its instance's base.
pub type Placed = At<instances::Pmu>;

/// Whether the PSRAM supply's current is limited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CurrentLimit {
    Limited,
    Unlimited,
}

/// A level of the PSRAM PHY's external LDO: its reference and multiplier
/// codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsramSupplyLevel {
    pub dref: U32<4>,
    pub mul: U32<3>,
}

impl PsramSupplyLevel {
    /// The voltage this level names by the vendor's formula, which a regulator without an
    /// error of its own gives: a reference of 0.5 V and a twentieth more for each code up to
    /// 8, then a tenth for each, times one, and a quarter more for each step of the
    /// multiplier. What a chip's regulator gives differs from it: its maker burns the pair
    /// that gave 1.8 V on it.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h:61-94`
    /// (`ldo_ll_voltage_to_dref_mul`: `vref × (4 + mul) / 4`, `vref` in twentieths of a volt
    /// 10 + dref below 9, else 20 + 2 × (dref − 9)).
    pub const fn voltage(self) -> Microvolts {
        // A twentieth of a volt over four is 12 500 µV. At most 32 × 11 of them: no wrap.
        const QUARTER: u32 = 12_500;
        let code = self.dref.get();
        let twentieths = if code < 9 {
            code.wrapping_add(10)
        } else {
            code.wrapping_mul(2).wrapping_add(2)
        };
        let quarters = self.mul.get().wrapping_add(4);
        Microvolts::new(twentieths.wrapping_mul(quarters).wrapping_mul(QUARTER))
    }
}

/// The PMU's boot clock power: the PLLs' immediate ties
/// (`IMM_HP_CK_POWER_1`, write-trigger fields) and the PSRAM PHY's supply
/// (`EXT_LDO_CTRL`, `PSRAM_CFG`).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BootPower<P: Placement = Placed> {
    part: PmuBootClock<P>,
}

impl<P: Placement> BootPower<P> {
    /// The device over its partition.
    pub const fn new(part: PmuBootClock<P>) -> Self {
        Self { part }
    }

    /// Tie the CPU PLL high: its power, its analog-I²C power, then
    /// its clock gate.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:93-99`
    /// (`clk_ll_cpll_enable`).
    pub fn tie_cpu_pll(&mut self) {
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_cpll();
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_cpll_i2c();
        self.part
            .trigger_imm_hp_ck_power_1_tie_high_global_cpll_icg();
    }

    /// Tie the CPU PLL low: its clock gate, then its power and its analog-I²C power. Nothing runs
    /// from it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:104-110`
    /// (`clk_ll_cpll_disable`).
    pub fn untie_cpu_pll(&mut self) {
        self.part
            .trigger_imm_hp_ck_power_1_tie_low_global_cpll_icg();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_cpll();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_cpll_i2c();
    }

    /// Tie the BBPLL high: its power and its analog-I²C power, then its clock
    /// gate.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE;
    /// HW_S31_VOLTAGE_MONITOR_20261224 (it runs at our program's start).
    pub fn tie_baseband_pll(&mut self) {
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll();
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll_i2c();
        self.part
            .trigger_imm_hp_ck_power_1_tie_high_global_bbpll_icg();
    }

    /// Tie the BBPLL low: its clock gate, then its power and its analog-I²C power. Nothing runs
    /// from it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:169-175`
    /// (`clk_ll_bbpll_disable`).
    pub fn untie_baseband_pll(&mut self) {
        self.part
            .trigger_imm_hp_ck_power_1_tie_low_global_bbpll_icg();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_bbpll();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_bbpll_i2c();
    }

    /// Tie the memory PLL high: its clock gate, its power, then its
    /// analog-I²C power.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:200-208`
    /// (`clk_ll_mpll_enable`: the gate tie, then the power ties).
    pub fn tie_memory_pll(&mut self) {
        self.part
            .trigger_imm_hp_ck_power_1_tie_high_global_mpll_icg();
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_mpll();
        self.part.trigger_imm_hp_ck_power_1_tie_high_xpd_mpll_i2c();
    }

    /// Tie the memory PLL low: its clock gate, then its power and its analog-I²C power. Nothing runs
    /// from it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:213-219`
    /// (`clk_ll_mpll_disable`).
    pub fn untie_memory_pll(&mut self) {
        self.part
            .trigger_imm_hp_ck_power_1_tie_low_global_mpll_icg();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_mpll();
        self.part.trigger_imm_hp_ck_power_1_tie_low_xpd_mpll_i2c();
    }

    /// Limit the PSRAM supply's current (`EXT_CUR_LIM`), or lift the limit.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`
    /// (the LDO's fields).
    pub fn limit_psram_supply_current(&mut self, limit: CurrentLimit) {
        self.part.modify_ext_ldo_ctrl(|w| {
            w.assign_ext_cur_lim(limit == CurrentLimit::Limited);
        });
    }

    /// Set the PSRAM supply's level and release its tie high.
    pub fn set_psram_supply_level(&mut self, level: PsramSupplyLevel) {
        self.part.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_mul(level.mul)
                .set_ext_ldo_dref(level.dref)
                .clear_ext_ldo_tie_high();
        });
    }

    /// Suppress the ripple of the PSRAM's supply (`EXT_LDO_EN_VDET`, which is no detector).
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_PSRAM_LDO.
    pub fn suppress_psram_supply_ripple(&mut self) {
        self.part.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_en_vdet();
        });
    }

    /// Switch the PSRAM's supply on (`PSRAM_XPD`), which is the memory PLL's too: that PLL comes on
    /// behind the supply's settle.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_PSRAM_LDO.
    pub fn power_psram_supply(&mut self) {
        self.part.modify_psram_cfg(|w| {
            w.set_psram_xpd();
        });
    }

    /// Switch the PSRAM's supply off: the PSRAM loses what it holds. The memory PLL, which has the
    /// same supply, is off before.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_PSRAM_LDO (off by the enable alone).
    pub fn cut_psram_supply(&mut self) {
        self.part.modify_psram_cfg(|w| {
            w.clear_psram_xpd();
        });
    }
}

#[cfg(test)]
mod tests;
