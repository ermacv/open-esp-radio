//! The modem's clocks as the accounting switches them: what each dependency opens and closes.
//!
//! The accounting ([`crate::accounting`]) keeps which modules are held and says which dependency's
//! edge is due, once on and once off, so nothing here keeps a state. An opening writes the gate, a
//! closing its known value at rest; nothing is read first and kept, none can refuse, and none waits:
//! a gate takes effect with its write.
//!
//! The 160 MHz reference behind the PLL's source is not the radio's: the bootstrap opens it, with
//! the PLL that it comes from, and nobody closes it.
//!
//! SOURCE: reviewed evidence `ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK`
//! (`modem_clock_impl.c` configure actions, `modem_clock_hal.c`,
//! `modem_syscon_ll.h`), `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE` for the
//! PLL gate's sequence, and `S31_MODEM_LPCON_STRUCT` for the coexistence gate.

#![forbid(unsafe_code)]

use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{
    ClkI2cMstSel160m, ClockGate, Gates, ModemGates, ModemResets,
};
use oer_soc_espressif_family_radio_modem_clock::RegisterPort;

use super::{ClockParts, ModemBusHeld};
use crate::accounting::Dependency;
use crate::places::ClockPlaces;

/// What a dependency switches.
enum Device {
    /// Gates of `MODEM_SYSCON` that the vendor switches together. It never disables the front end's;
    /// ours close at their last release: a set-up has its take-down.
    Gates(Gates),
    /// The Wi-Fi baseband's clock group; enabling first pulses the baseband's reset.
    WifiBaseband,
    /// The modem clock's source: the PLL while on, the crystal at rest.
    PllSource,
    /// The analog-I2C master's gate, with its source.
    AnalogMaster,
    Coexistence,
}

impl Device {
    const fn of(dependency: Dependency) -> Self {
        use Dependency as D;
        Self::Gates(match dependency {
            D::ModemAdcCommonFe => Gates::FrontEndCommon,
            D::ModemPrivateFe => Gates::FrontEndPrivate,
            D::WifiApb => Gates::WifiApb,
            D::WifiBb44m => Gates::WifiBaseband44m,
            D::WifiMac => Gates::WifiMac,
            D::WifiBb80x1 => Gates::WifiBaseband80x1,
            D::Etm => Gates::Etm,
            D::BtMac => Gates::BluetoothMac,
            D::BtPeripheral => Gates::BluetoothPeripheral,
            D::BtApbAndSecurity => Gates::BluetoothApb,
            D::BtIeee802154CommonBaseband => Gates::BluetoothBaseband,
            D::Ieee802154ApbAndMac => Gates::Ieee802154Mac,
            D::WifiBb => return Self::WifiBaseband,
            D::Pll160AndModemSource => return Self::PllSource,
            D::AnalogI2cMaster => return Self::AnalogMaster,
            D::Coexistence => return Self::Coexistence,
        })
    }
}

impl<P: ClockPlaces> RegisterPort<Dependency> for ClockParts<P> {
    type Bus = ModemBusHeld;

    fn publish_power_state(&mut self) -> ModemBusHeld {
        self.publish()
    }

    fn withdraw_power_state(&mut self, bus: ModemBusHeld) {
        self.withdraw(bus);
    }

    /// The vendor's enabling action of the dependency's device, in his write order. The
    /// analog-I2C master's gate opens before its 160 MHz source is selected.
    fn open(&mut self, dependency: Dependency, bus: &ModemBusHeld) {
        let parts = self;
        match Device::of(dependency) {
            Device::Gates(gates) => ModemGates::new(parts.words.modem_syscon_clocks.opened(bus))
                .set(gates, ClockGate::Enabled),
            Device::WifiBaseband => ModemGates::new(parts.words.modem_syscon_clocks.opened(bus))
                .open_wifi_baseband(&mut ModemResets::new(
                    parts.words.modem_syscon_resets.opened(bus),
                )),
            Device::PllSource => parts.modem_clocks().run_from_pll(),
            Device::AnalogMaster => {
                LowPowerGates::new(parts.words.modem_lpcon_chip_clocks.opened(bus))
                    .set_analog_master(ClockGate::Enabled);
                ModemGates::new(parts.words.modem_syscon_clocks.opened(bus))
                    .select_analog_master_source(ClkI2cMstSel160m::I2cMst160m);
            }
            Device::Coexistence => {
                LowPowerGates::new(parts.words.modem_lpcon_chip_clocks.opened(bus))
                    .set_coexistence(ClockGate::Enabled)
            }
        }
    }

    /// Its disabling action. The analog-I2C master's source goes to its reset value before its gate
    /// closes.
    fn close(&mut self, dependency: Dependency, bus: &ModemBusHeld) {
        let parts = self;
        match Device::of(dependency) {
            Device::Gates(gates) => ModemGates::new(parts.words.modem_syscon_clocks.opened(bus))
                .set(gates, ClockGate::Disabled),
            Device::WifiBaseband => {
                ModemGates::new(parts.words.modem_syscon_clocks.opened(bus)).close_wifi_baseband()
            }
            Device::PllSource => parts.modem_clocks().run_from_crystal(),
            Device::AnalogMaster => {
                // SOURCE: S31_ESP_PACS_SVD and the IDF header (the select's
                // reset value 0, `ClkI2cMstSel160m::Default`).
                ModemGates::new(parts.words.modem_syscon_clocks.opened(bus))
                    .select_analog_master_source(ClkI2cMstSel160m::Default);
                LowPowerGates::new(parts.words.modem_lpcon_chip_clocks.opened(bus))
                    .set_analog_master(ClockGate::Disabled);
            }
            Device::Coexistence => {
                LowPowerGates::new(parts.words.modem_lpcon_chip_clocks.opened(bus))
                    .set_coexistence(ClockGate::Disabled)
            }
        }
    }
}

#[cfg(test)]
mod tests;
