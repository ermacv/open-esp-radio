//! The PSRAM controller's clock and reset (`PSRAM_CTRL0`): one device,
//! [`PsramControllerClock`], which goes with the controller to its driver.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::HpSysClkrstPsramClock,
};

use crate::Placed;

#[cfg(test)]
mod tests;

/// The PSRAM controller's clock source code of the memory PLL.
///
/// SOURCE: ESP-IDF 4d80c1b2 `psram_ctrlr_ll.h:414-433`: source 1 is MPLL.
const PSRAM_MEMORY_PLL_SOURCE: U32<2> = U32::constant::<1>();

/// The word of the PSRAM controller's clock and reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramControllerClock<P: Placement = Placed> {
    part: HpSysClkrstPsramClock<P>,
}

impl<P: Placement> PsramControllerClock<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstPsramClock<P>) -> Self {
        Self { part }
    }

    /// Open the PSRAM controller's bus clock (`PSRAM_SYS_CLK_EN`).
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:173-187`,
    /// `esp-hal/src/soc/esp32s31/clocks.rs:746-768` (the controller's gates
    /// and reset).
    pub fn open_bus(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_sys_clk_en(ClockGate::Enabled);
        });
    }

    /// Put both of the PSRAM controller's resets (AXI and APB) in `reset`.
    pub fn reset_controller(&mut self, reset: Reset) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_axi_rst_en(reset)
                .set_reg_psram_apb_rst_en(reset);
        });
    }

    /// Feed the PSRAM controller from the memory PLL.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:414-433`.
    pub fn select_memory_pll(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_clk_src_sel(PSRAM_MEMORY_PLL_SOURCE);
        });
    }

    /// Open the PSRAM controller's function clocks (`PSRAM_PLL_CLK_EN`,
    /// `PSRAM_CORE_CLK_EN`).
    pub fn open_function(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_pll_clk_en(ClockGate::Enabled)
                .set_reg_psram_core_clk_en(ClockGate::Enabled);
        });
    }
}
