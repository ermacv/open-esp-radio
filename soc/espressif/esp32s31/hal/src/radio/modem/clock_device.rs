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

use oer_soc_espressif_esp32s31_ip_modem_syscon_block::Gates;
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;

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
                parts.modem_clocks.run_from_pll();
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
                parts.modem_clocks.run_from_crystal();
            }
        }
    }
}
