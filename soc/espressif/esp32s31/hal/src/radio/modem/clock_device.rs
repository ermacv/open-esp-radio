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
    /// Front-end APB and 80 MHz clocks; the vendor never disables them.
    ModemAdcCommonFe,
    /// Front-end 160 MHz, DAC, power-detector and ADC clocks; never disabled.
    ModemPrivateFe,
    /// Modem clock source (`HP_SYS_CLKRST.MODEM_CONF` images): the PLL while on.
    PllSourceGate,
    WifiApb,
    WifiBaseband44m,
    WifiMac,
    /// Wi-Fi baseband clock group; enabling first pulses the baseband reset.
    WifiBaseband,
    WifiBaseband80x1,
    Etm,
    BluetoothMac,
    /// Modem security and BLE timer clocks.
    BluetoothPeripheral,
    /// Bluetooth APB and modem security APB clocks.
    BluetoothApb,
    BluetoothIeee802154CommonBaseband,
    /// IEEE 802.15.4 APB and MAC clocks.
    Ieee802154Mac,
}

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::HpSysClkrstRadio,
};

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// Apply one vendor modem clock device's enabling action, in the vendor's
    /// write order.
    #[doc(hidden)]
    pub fn enable_modem_clock_device(&mut self, device: ModemClockDevice) {
        let syscon = &mut self.peripherals.modem_syscon_clocks;
        match device {
            ModemClockDevice::ModemAdcCommonFe => set_common_frontend(syscon, ClockGate::Enabled),
            ModemClockDevice::ModemPrivateFe => set_private_frontend(syscon, ClockGate::Enabled),
            ModemClockDevice::PllSourceGate => {
                open_pll_source_gate(&mut self.peripherals.hp_sys_clkrst_radio);
            }
            ModemClockDevice::WifiBaseband => {
                enable_wifi_baseband(&mut BasebandClock {
                    clocks: syscon,
                    resets: &mut self.peripherals.modem_syscon_resets,
                });
            }
            gated => set_gated_device(syscon, gated, ClockGate::Enabled),
        }
    }

    /// Apply one vendor modem clock device's disabling action, in the vendor's
    /// write order. The front-end devices close their gates at their last
    /// release, which the vendor never does (it never leaves its modem
    /// clocks): a set-up has its take-down.
    #[doc(hidden)]
    pub fn disable_modem_clock_device(&mut self, device: ModemClockDevice) {
        let syscon = &mut self.peripherals.modem_syscon_clocks;
        match device {
            ModemClockDevice::ModemAdcCommonFe => set_common_frontend(syscon, ClockGate::Disabled),
            ModemClockDevice::ModemPrivateFe => set_private_frontend(syscon, ClockGate::Disabled),
            ModemClockDevice::PllSourceGate => {
                close_pll_source_gate(&mut self.peripherals.hp_sys_clkrst_radio);
            }
            ModemClockDevice::WifiBaseband => {
                disable_wifi_baseband(&mut BasebandClock {
                    clocks: syscon,
                    resets: &mut self.peripherals.modem_syscon_resets,
                });
            }
            gated => set_gated_device(syscon, gated, ClockGate::Disabled),
        }
    }
}

/// The common front end's gates: APB and 80 MHz, in the vendor's order.
fn set_common_frontend<P: Placement>(
    syscon: &mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconClocks<P>,
    gate: ClockGate,
) {
    super::ops::set_modem_frontend_apb_clock(syscon, gate);
    super::ops::set_modem_frontend_80m_clock(syscon, gate);
}

/// The private front end's gates: 160 MHz, DAC, PWDET and ADC, in the
/// vendor's order.
fn set_private_frontend<P: Placement>(
    syscon: &mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconClocks<P>,
    gate: ClockGate,
) {
    super::ops::set_modem_frontend_160m_clock(syscon, gate);
    super::ops::set_modem_frontend_dac_clock(syscon, gate);
    super::ops::set_modem_frontend_pwdet_clock(syscon, gate);
    super::ops::set_modem_frontend_adc_clock(syscon, gate);
}

/// The devices that are gates alone, written with `gate`: each field is one
/// `ClockGate` the vendor sets on enable and clears on disable.
fn set_gated_device<P: Placement>(
    syscon: &mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconClocks<P>,
    device: ModemClockDevice,
    gate: ClockGate,
) {
    match device {
        ModemClockDevice::WifiApb => super::ops::set_modem_wifi_apb_clock(syscon, gate),
        ModemClockDevice::WifiBaseband44m => {
            super::ops::set_modem_wifi_baseband_44m_clock(syscon, gate);
        }
        ModemClockDevice::WifiMac => super::ops::set_modem_wifi_mac_clock(syscon, gate),
        ModemClockDevice::WifiBaseband80x1 => {
            super::ops::set_bluetooth_wifi_baseband_80x1_clock(syscon, gate);
        }
        ModemClockDevice::Etm => super::ops::set_bluetooth_etm_clock(syscon, gate),
        ModemClockDevice::BluetoothMac => super::ops::set_bluetooth_mac_clock(syscon, gate),
        ModemClockDevice::BluetoothPeripheral => {
            super::ops::set_bluetooth_peripheral_clocks(syscon, gate);
        }
        ModemClockDevice::BluetoothApb => {
            super::ops::set_bluetooth_apb_clock(syscon, gate);
            super::ops::set_bluetooth_modem_security_apb_clock(syscon, gate);
        }
        ModemClockDevice::BluetoothIeee802154CommonBaseband => {
            super::ops::set_bluetooth_baseband_clock(syscon, gate);
        }
        ModemClockDevice::Ieee802154Mac => {
            super::ops::set_modem_ieee802154_apb_clock(syscon, gate);
            super::ops::set_modem_ieee802154_mac_clock(syscon, gate);
        }
        ModemClockDevice::ModemAdcCommonFe
        | ModemClockDevice::ModemPrivateFe
        | ModemClockDevice::PllSourceGate
        | ModemClockDevice::WifiBaseband => {}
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

trait BasebandClockPort {
    fn reset(&mut self, reset: Reset);
    fn clock(&mut self, gate: ClockGate);
}
struct BasebandClock<'a, P: oer_portable_machine_mmio::Placement> {
    clocks: &'a mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconClocks<P>,
    resets: &'a mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconResets<P>,
}
impl<P: Placement> BasebandClockPort for BasebandClock<'_, P> {
    fn reset(&mut self, reset: Reset) {
        super::ops::set_wifi_baseband_reset(self.resets, reset);
    }
    fn clock(&mut self, gate: ClockGate) {
        super::ops::set_modem_wifi_baseband_clocks(self.clocks, gate);
    }
}
// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK. Reset precedes the enabling gate
// edge; the disabling edge does not reset.
//
// The first hold is a registration's, before its writes, and each start of
// Wi-Fi's, under a registered PHY: the vendor starts Wi-Fi before it registers.
// Ours stays so by decision, and the PHY's words keep their values
// (HW_S31_BASEBAND_RESET_AFTER_REGISTRATION_20261218).
fn enable_wifi_baseband(port: &mut impl BasebandClockPort) {
    port.reset(Reset::Asserted);
    port.reset(Reset::Released);
    port.clock(ClockGate::Enabled);
}
fn disable_wifi_baseband(port: &mut impl BasebandClockPort) {
    port.clock(ClockGate::Disabled);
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

    #[derive(Default)]
    struct Port(std::vec::Vec<&'static str>);
    impl BasebandClockPort for Port {
        fn reset(&mut self, reset: Reset) {
            self.0.push(match reset {
                Reset::Asserted => "assert reset",
                Reset::Released => "release reset",
            });
        }
        fn clock(&mut self, gate: ClockGate) {
            self.0.push(match gate {
                ClockGate::Enabled => "enable clock",
                ClockGate::Disabled => "disable clock",
            });
        }
    }
    #[test]
    fn wifi_baseband_pulses_reset_before_enabling_clocks_and_never_resets_on_disable() {
        let mut port = Port::default();
        enable_wifi_baseband(&mut port);
        disable_wifi_baseband(&mut port);
        assert_eq!(
            port.0,
            [
                "assert reset",
                "release reset",
                "enable clock",
                "disable clock"
            ]
        );
    }
}
