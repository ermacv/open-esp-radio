//! The modem's clock from the tree (`MODEM_CTRL0`, `MODEM_CONF`): one device, [`ModemClocks`]. The
//! blocks of the modem have their own gates in `MODEM_SYSCON` and `MODEM_LPCON`, which answer only
//! behind the register bus that this one opens.
//!
//! `MODEM_CONF.MODEM_RST_EN` resets the whole modem, and no operation here writes it: what it clears
//! no run has shown.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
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

    /// The modem's clock from the crystal to the PLL: both sources off, then the
    /// selector on the PLL with its gate alone open, in one store. The clock stops
    /// between the two stores and never has two sources.
    ///
    /// The stores are whole words, where the vendor's keep what they read. The word
    /// holds the crystal's image at an opening: the chip's reset gives it, and a
    /// closing leaves it. So the first store moves no selector.
    ///
    /// The exception is a start after a reset of one hart alone (a lock-up of a
    /// program that keeps the reset the loader arms; a debugger) with the radio up: the word is
    /// `0x1d` then, and the first store moves the selector while the PLL's gate shuts.
    ///
    /// SOURCE: `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`.
    pub fn run_from_pll(&mut self) {
        self.part.prepare_open_modem_pll_source_gate();
        self.part.open_modem_pll_source_gate();
    }

    /// The modem's clock from the PLL back to the crystal, as
    /// [`run_from_pll`](Self::run_from_pll) in the other direction.
    pub fn run_from_crystal(&mut self) {
        self.part.prepare_close_modem_pll_source_gate();
        self.part.close_modem_pll_source_gate();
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
