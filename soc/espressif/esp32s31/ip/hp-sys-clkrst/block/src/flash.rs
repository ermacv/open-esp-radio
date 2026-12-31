//! The flash controllers' clock and reset (`FLASH_CTRL0`): one device,
//! [`FlashControllerClock`], which goes with the controllers to their driver.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::HpSysClkrstFlashClock,
};

pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::flash_ctrl0::RegFlashClkSrcSel as FlashClockSource;

use crate::{Divider, Placed};

#[cfg(test)]
mod tests;

/// The flash clock word's fields (`FLASH_CTRL0`): its three gates, its
/// source and its divider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashClock {
    /// `FLASH_SYS_CLK_EN`.
    pub system: ClockGate,
    /// `FLASH_PLL_CLK_EN`.
    pub pll: ClockGate,
    /// `FLASH_CORE_CLK_EN`.
    pub core: ClockGate,
    /// `FLASH_CLK_SRC_SEL`.
    pub source: FlashClockSource,
    /// `FLASH_CORE_CLK_DIV_NUM`.
    pub divider: Divider,
}

/// The flash controller's two resets (`FLASH_CTRL0`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashControllerResets {
    pub axi: ResetLine,
    pub apb: ResetLine,
}

/// One reset: its state, and whether it is held out of reset
/// (`FORCE_NORST`), which a reset then does not reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetLine {
    pub state: Reset,
    pub held_out: bool,
}

/// The word of the flash controllers' clock and reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashControllerClock<P: Placement = Placed> {
    part: HpSysClkrstFlashClock<P>,
}

impl<P: Placement> FlashControllerClock<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstFlashClock<P>) -> Self {
        Self { part }
    }

    /// The flash clock word's fields, one read; none where the source's code is no source.
    pub fn read(&self) -> Option<FlashClock> {
        let word = self.part.read_flash_ctrl0();
        Some(FlashClock {
            system: word.reg_flash_sys_clk_en(),
            pll: word.reg_flash_pll_clk_en(),
            core: word.reg_flash_core_clk_en(),
            source: word.reg_flash_clk_src_sel_variant()?,
            divider: Divider::from_code(word.reg_flash_core_clk_div_num()),
        })
    }

    /// Write the flash clock word's fields in one read-modify-write; every
    /// other bit keeps the value read.
    pub fn set(&mut self, clock: FlashClock) {
        self.part.modify_flash_ctrl0(|w| {
            w.set_reg_flash_sys_clk_en(clock.system)
                .set_reg_flash_pll_clk_en(clock.pll)
                .set_reg_flash_core_clk_en(clock.core)
                .set_reg_flash_clk_src_sel(clock.source.into())
                .set_reg_flash_core_clk_div_num(clock.divider.code());
        });
    }

    /// The flash controller's resets as they read now.
    pub fn resets(&self) -> FlashControllerResets {
        let word = self.part.read_flash_ctrl0();
        FlashControllerResets {
            axi: ResetLine {
                state: word.reg_flash_axi_rst_en(),
                held_out: word.reg_flash_axi_force_norst(),
            },
            apb: ResetLine {
                state: word.reg_flash_apb_rst_en(),
                held_out: word.reg_flash_apb_force_norst(),
            },
        }
    }

    /// Put both of the flash controller's resets (AXI and APB) in `reset`,
    /// as the PSRAM's pair. The vendor never resets the flash's controller
    /// after the ROM; the pair's use is a stand run's
    /// (HW_S31_FLASH_RESET_WORDS_20261221).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/hp_sys_clkrst_reg.h:981-1005`
    /// (`FLASH_CTRL0`'s `REG_FLASH_AXI_RST_EN`, `REG_FLASH_APB_RST_EN`);
    /// the PSRAM's pair in
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:393-399`.
    pub fn reset_controller(&mut self, reset: Reset) {
        self.part.modify_flash_ctrl0(|w| {
            w.set_reg_flash_axi_rst_en(reset)
                .set_reg_flash_apb_rst_en(reset);
        });
    }
}
