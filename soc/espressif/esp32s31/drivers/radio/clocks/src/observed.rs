//! The clocks' words as the hardware has them, for a program's record of what it was started with. Nothing is written,
//! and no clock, power or bus is opened to read: a word behind the modem's register bus is read where the bus's own
//! words say that it is open.

use core::marker::PhantomData;

use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{ClockGate, RegModemClkEn, Reset};

use super::ClockParts;
use crate::places::ClockPlaces;

/// The words that a start finds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockWords {
    /// `HP_SYS_CLKRST.MODEM_CONF`: the modem's APB clock, source clocks and reset.
    pub modem_conf: u32,
    /// `MODEM_SYSCON.CLK_CONF1`, the gates of the modem's modules; `None` behind a shut register bus.
    pub modem_gates: Option<u32>,
}

/// The modem's register bus open as its gate words read it: its clock on, the modem's APB clock on and its reset
/// released. It borrows the words, so no gate changes while it is held.
///
/// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, ESP_IDF_4D59230D_S31_MODEM_PLL_GATE.
pub struct ModemBusOpen<'a>(PhantomData<&'a ()>);

impl<P: ClockPlaces> ClockParts<P> {
    /// The words as they stand.
    pub(crate) fn observe(&self) -> ClockWords {
        let conf = self.words.hp_sys_clkrst_radio.read_modem_conf();
        let is_open = self
            .words
            .hp_sys_clkrst_radio
            .read_modem_ctrl0()
            .reg_modem_clk_en()
            == RegModemClkEn::Enabled
            && conf.modem_apb_clk_en() == ClockGate::Enabled
            && conf.modem_rst_en() == Reset::Released;
        let bus = is_open.then_some(ModemBusOpen(PhantomData));
        ClockWords {
            modem_conf: conf.record_word(),
            modem_gates: bus.map(|bus| {
                self.words
                    .modem_syscon_clocks
                    .read(&bus)
                    .read_clk_conf1()
                    .record_word()
            }),
        }
    }
}

#[cfg(test)]
mod tests;
