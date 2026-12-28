//! Vendor modem clock devices driven on one reference-count edge.
//!
//! Each variant is one ESP-IDF `modem_clock_*_configure(enable)` action for
//! ESP32-S31, applied only at a zero-to-one or one-to-zero dependency edge by
//! the HAL clock executor. The platform-owned halves of two devices stay
//! outside the PAC: the upstream 160 MHz source acquired around the PLL-source
//! gate, and the analog-I2C master clock.
//!
//! SOURCE: reviewed evidence `ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK`
//! (`modem_clock_impl.c` configure actions, `modem_clock_hal.c`,
//! `modem_syscon_ll.h`), `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE` for the
//! PLL gate's sequence, and `S31_MODEM_LPCON_STRUCT` for the coexistence gate.

#![forbid(unsafe_code)]

use crate::radio::phy::RadioPhyRegisters;

/// One modem clock device whose gate the PAC drives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModemClockDevice {
    /// Gates of `MODEM_SYSCON` that the vendor switches together. It never disables the front end's;
    /// ours close at their last release: a set-up has its take-down.
    Gates(Gates),
    /// The Wi-Fi baseband's clock group; enabling first pulses the baseband's reset.
    WifiBaseband,
    /// Modem clock source (`HP_SYS_CLKRST.MODEM_CONF` images): the PLL while on.
    PllSourceGate,
}

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::Gates;
use oer_soc_espressif_esp32s31_pac::{dictionaries::ClockGate, hp_sys_clkrst::HpSysClkrstRadio};

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// Apply one vendor modem clock device's enabling action, in the vendor's
    /// write order.
    #[doc(hidden)]
    pub fn enable_modem_clock_device(&mut self, device: ModemClockDevice) {
        let parts = &mut self.peripherals;
        match device {
            ModemClockDevice::Gates(gates) => {
                parts.modem_syscon_clocks.set(gates, ClockGate::Enabled);
            }
            ModemClockDevice::WifiBaseband => parts
                .modem_syscon_clocks
                .open_wifi_baseband(&mut parts.modem_syscon_resets),
            ModemClockDevice::PllSourceGate => {
                open_pll_source_gate(&mut parts.hp_sys_clkrst_radio);
            }
        }
    }

    /// Apply one vendor modem clock device's disabling action, in the vendor's
    /// write order.
    #[doc(hidden)]
    pub fn disable_modem_clock_device(&mut self, device: ModemClockDevice) {
        let parts = &mut self.peripherals;
        match device {
            ModemClockDevice::Gates(gates) => {
                parts.modem_syscon_clocks.set(gates, ClockGate::Disabled);
            }
            ModemClockDevice::WifiBaseband => parts.modem_syscon_clocks.close_wifi_baseband(),
            ModemClockDevice::PllSourceGate => {
                close_pll_source_gate(&mut parts.hp_sys_clkrst_radio);
            }
        }
    }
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
/// program that keeps the reset the loader arms; a debugger) with the radio up: the word is `0x1d`
/// then, and the first store moves the selector while the PLL's gate shuts.
///
/// SOURCE: `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`.
fn open_pll_source_gate<P: Placement>(clkrst: &mut HpSysClkrstRadio<P>) {
    clkrst.prepare_open_modem_pll_source_gate();
    clkrst.open_modem_pll_source_gate();
}

/// The modem's clock from the PLL back to the crystal, as
/// [`open_pll_source_gate`] in the other direction.
fn close_pll_source_gate<P: Placement>(clkrst: &mut HpSysClkrstRadio<P>) {
    clkrst.prepare_close_modem_pll_source_gate();
    clkrst.close_modem_pll_source_gate();
}

#[cfg(test)]
mod tests {
    use oer_portable_machine_mmio::Block;
    use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
    use oer_soc_espressif_esp32s31_pac::instances;
    use oer_soc_espressif_esp32s31_testing_models::regions::hp_sys_clkrst::REGION;

    use super::*;

    /// What one store of the modem's clock word says.
    #[derive(Debug, Eq, PartialEq)]
    struct Stored {
        /// The selector names the PLL, not the crystal.
        on_pll: bool,
        pll_gate: bool,
        crystal_gate: bool,
    }

    /// The source a change goes to.
    #[derive(Clone, Copy)]
    enum To {
        Pll,
        Crystal,
    }

    /// Every store of the change to `to` over a word of `fill`, in its order. The modem's
    /// bus stays clocked and out of its reset through each.
    fn stores(fill: u32, to: To) -> std::vec::Vec<Stored> {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(REGION, fill);
        let mut clkrst =
            HpSysClkrstRadio::new(Block::hooked(&log, memory).expect("the memory holds the part"));
        match to {
            To::Pll => open_pll_source_gate(&mut clkrst),
            To::Crystal => close_pll_source_gate(&mut clkrst),
        }
        log.accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .map(|access| {
                let mut words = std::vec![0; instances::hp_sys_clkrst::SIZE / 4];
                words[access.offset.get() as usize / 4] = access.value;
                let word = HpSysClkrstRadio::host(&mut words)
                    .expect("the words hold the part")
                    .read_modem_conf();
                assert!(word.modem_apb_clk_en() && word.modem_clk_en() && !word.modem_rst_en());
                Stored {
                    on_pll: word.modem_clk_source_sel(),
                    pll_gate: word.modem_pll_clk_en(),
                    crystal_gate: word.modem_xtal_clk_en(),
                }
            })
            .collect()
    }

    const fn stored(on_pll: bool, pll_gate: bool, crystal_gate: bool) -> Stored {
        Stored {
            on_pll,
            pll_gate,
            crystal_gate,
        }
    }

    #[test]
    fn the_modem_s_clock_has_no_source_before_its_selector_moves() {
        for fill in [0, u32::MAX] {
            assert_eq!(
                stores(fill, To::Pll),
                [stored(false, false, false), stored(true, true, false)],
                "to the PLL, over {fill:#x}"
            );
            assert_eq!(
                stores(fill, To::Crystal),
                [stored(true, false, false), stored(false, false, true)],
                "to the crystal, over {fill:#x}"
            );
        }
    }
}
