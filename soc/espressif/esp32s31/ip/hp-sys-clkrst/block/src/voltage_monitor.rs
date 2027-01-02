//! The voltage monitor's clocks (`PVT0_CTRL0`, `PVT0_PERI_CTRL0`): one device,
//! [`VoltageMonitorClock`], opened whole and closed whole.
//!
//! Its two words hold the block's resets too, and no operation here gives one: a reset
//! would clear the enable of monitor 0, and the vendor warns that setting it again can
//! stick the count. A reset of the harts' system or a wider one resets the block itself. A
//! reset of a hart alone, the debugger's, is of a level that reaches no block, so the
//! bootstrap starts with this one running: the loop's start sets it up over that, its timer
//! stopped first.
//!
//! SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`pvt_ctrl_config`).

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, hp_sys_clkrst::HpSysClkrstPvt, instances,
};

#[cfg(test)]
mod tests;

/// The function clock's divider.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`PVT_CLK_DIV`).
const DIVIDER: u8 = 1;

/// Where the voltage monitor lies, which stands behind these clocks.
pub type VoltageMonitorPlaced = At<instances::Pvt>;

/// The voltage monitor's bus clock, its function clock and the clock of the group of
/// monitors that the loop listens to.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct VoltageMonitorClock<P: Placement = At<instances::HpSysClkrst>> {
    part: HpSysClkrstPvt<P>,
}

impl<P: Placement> VoltageMonitorClock<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstPvt<P>) -> Self {
        Self { part }
    }

    /// Open the three: the bus clock, the function clock behind its divider, then the
    /// group's.
    pub fn open(&mut self) {
        self.part.modify_pvt0_ctrl0(|w| {
            w.set_reg_pvt0_sys_clk_en(ClockGate::Enabled);
        });
        self.part.modify_pvt0_ctrl0(|w| {
            w.set_reg_pvt0_clk_div_num(DIVIDER);
        });
        self.part.modify_pvt0_ctrl0(|w| {
            w.set_reg_pvt0_clk_en(ClockGate::Enabled);
        });
        self.part.modify_pvt0_peri_ctrl0(|w| {
            w.set_reg_pvt0_peri_group3_clk_en(ClockGate::Enabled);
        });
    }

    /// Close the three, in the reverse order.
    pub fn close(&mut self) {
        self.part.modify_pvt0_peri_ctrl0(|w| {
            w.set_reg_pvt0_peri_group3_clk_en(ClockGate::Disabled);
        });
        self.part.modify_pvt0_ctrl0(|w| {
            w.set_reg_pvt0_clk_en(ClockGate::Disabled);
        });
        self.part.modify_pvt0_ctrl0(|w| {
            w.set_reg_pvt0_sys_clk_en(ClockGate::Disabled);
        });
    }
}
