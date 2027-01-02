//! The modem's clock from the tree (`MODEM_CTRL0`, `MODEM_CONF`): one device, [`ModemClocks`]. The
//! blocks of the modem have their own gates in `MODEM_SYSCON` and `MODEM_LPCON`, which answer only
//! behind the register bus that this one opens.
//!
//! Bits 0 to 2 of `MODEM_CONF` are written by nobody: the clock of the modem's APB, the reset of the
//! whole modem and its source clock. The chip's reset gives them, on, released and on (`0x25` with
//! the crystal's gate), and the word has this one owner, whose operations change the source's three
//! bits and keep the rest as read. So no code of ours has to set them, and none can find them
//! otherwise.
//!
//! The reset of the whole modem has no operation, for it stops nothing that needs a stop: it clears
//! none of the words read of the modem's blocks, the PHY's among them, and a MAC that runs under it
//! ceases to receive in about half of the pulses, until its next start. The console lives through it.
//! SOURCE: HW_S31_MODEM_RST_EN_20261229.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    hp_sys_clkrst::{HpSysClkrstRadio, modem_conf, modem_ctrl0, modem_ctrl0::RegModemClkEn},
    instances,
};

#[cfg(test)]
mod tests;

/// The clock of the modem's registers and the source of the modem's clock.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ModemClocks<P: Placement = At<instances::HpSysClkrst>> {
    part: HpSysClkrstRadio<P>,
}

impl<P: Placement> ModemClocks<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstRadio<P>) -> Self {
        Self { part }
    }

    /// Open the clock of the modem's register bus.
    ///
    /// SOURCE: S31_ESP_PACS_SVD.
    pub fn open_register_bus(&mut self) {
        self.part.modify_modem_ctrl0(|w| {
            w.set_reg_modem_clk_en(RegModemClkEn::Enabled);
        });
    }

    /// Close it: from here a write of any word of the modem's is lost.
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_ESP_PACS_SVD.
    pub fn close_register_bus(&mut self) {
        self.part.modify_modem_ctrl0(|w| {
            w.set_reg_modem_clk_en(RegModemClkEn::Disabled);
        });
    }

    /// The modem's clock from the crystal to the PLL, in the vendor's two steps: both sources off with
    /// the selector as it stands, then the selector on the PLL with its gate alone open, in one
    /// store. The clock stops between the two and never has two sources.
    ///
    /// Each step keeps the word's other fields and its reserved bits as it reads them. The vendor
    /// reads the word once for both; ours reads it at each, and nobody else writes it between.
    ///
    /// SOURCE: `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`.
    pub fn run_from_pll(&mut self) {
        self.stop_sources();
        self.part.modify_modem_conf(|w| {
            w.set_modem_clk_source_sel()
                .set_modem_pll_clk_en(ClockGate::Enabled);
        });
    }

    /// The modem's clock from the PLL back to the crystal, as
    /// [`run_from_pll`](Self::run_from_pll) in the other direction.
    pub fn run_from_crystal(&mut self) {
        self.stop_sources();
        self.part.modify_modem_conf(|w| {
            w.clear_modem_clk_source_sel()
                .set_modem_xtal_clk_en(ClockGate::Enabled);
        });
    }

    fn stop_sources(&mut self) {
        self.part.modify_modem_conf(|w| {
            w.set_modem_pll_clk_en(ClockGate::Disabled)
                .set_modem_xtal_clk_en(ClockGate::Disabled);
        });
    }

    /// The register bus's word as it stands: an observation. No operation here reads it to decide.
    pub fn register_bus(&self) -> modem_ctrl0::R {
        self.part.read_modem_ctrl0()
    }

    /// The source's word as it stands, as [`register_bus`](Self::register_bus).
    pub fn source(&self) -> modem_conf::R {
        self.part.read_modem_conf()
    }
}
