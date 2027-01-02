//! The bus monitor's gate of `HP_SYS_CLKRST`, over the PAC's `HpSysClkrstBusMonitor` part.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, hp_sys_clkrst::HpSysClkrstBusMonitor, instances,
};

/// The bus monitor's clocks, one a hart.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BusMonitorClock<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstBusMonitor<P>,
}

impl<P: Placement> BusMonitorClock<P> {
    /// The device over its part.
    pub const fn new(word: HpSysClkrstBusMonitor<P>) -> Self {
        Self { word }
    }

    /// Open both clocks. They stay open while a program runs: what the monitor keeps is read after a
    /// reset, and the loader opens them at every start.
    ///
    /// SOURCE: the register evidence `ESP_IDF_4D80C1B2_S31_BUS_MONITOR_LOCKUP`.
    pub fn open(&mut self) {
        self.word.modify_busmon_ctrl0(|word| {
            word.set_reg_busmon_core0_clk_en(ClockGate::Enabled)
                .set_reg_busmon_core1_clk_en(ClockGate::Enabled);
        });
    }

    /// Close both. What the monitor kept stays in it, and is read once they are open again.
    /// Nothing else runs from them (HW_S31_REFERENCES_SHUT_ALONE_20261231).
    pub fn close(&mut self) {
        self.word.modify_busmon_ctrl0(|word| {
            word.set_reg_busmon_core0_clk_en(ClockGate::Disabled)
                .set_reg_busmon_core1_clk_en(ClockGate::Disabled);
        });
    }

    /// Whether each hart's clock is open.
    pub fn are_open(&self) -> [bool; 2] {
        let word = self.word.read_busmon_ctrl0();
        [
            word.reg_busmon_core0_clk_en() == ClockGate::Enabled,
            word.reg_busmon_core1_clk_en() == ClockGate::Enabled,
        ]
    }
}
