//! Target executor for the modem clock accounting.
//!
//! The accounting decides which dependency edges a module request needs;
//! this executor performs each edge. None can refuse. Modem gates
//! go to the radio PAC. The upstream 160 MHz source, the analog-I2C master
//! clock and the coexistence clock are the radio domain's platform clocks
//! ([`PlatformClocks`]), each held or free.
//!
//! For the modem PLL-source dependency the executor takes the 160 MHz
//! source before opening the modem gate and gives it back after closing the
//! gate, in the vendor order.

use crate::{
    power::platform::{I2cMasterSource, PlatformClock, PlatformGates},
    radio::modem::ModemClockDevice,
    radio::phy::RadioPhyRegisters,
};

use super::Dependency;
use crate::radio::modem::power_state::ModemPowerFound;

/// Modem clock gates driven by the radio PAC, the modem's power state and
/// the analog-I2C master's source select.
pub(crate) trait ModemClockPort: I2cMasterSource {
    /// What the power state's publication found.
    type PowerState: Copy;
    /// Publish the modem's power state at the first hold of anything:
    /// what it found.
    fn publish_power_state(&mut self) -> Self::PowerState;
    /// Write back what the publication found, at the last release.
    fn withdraw_power_state(&mut self, found: Self::PowerState);
    fn enable_device(&mut self, device: ModemClockDevice);
    fn disable_device(&mut self, device: ModemClockDevice);
}

impl<P: crate::radio::phy::registers::RadioPlacement> ModemClockPort for RadioPhyRegisters<P> {
    type PowerState = ModemPowerFound;
    fn publish_power_state(&mut self) -> ModemPowerFound {
        self.publish_modem_power_state()
    }
    fn withdraw_power_state(&mut self, found: ModemPowerFound) {
        self.withdraw_modem_power_state(found);
    }
    fn enable_device(&mut self, device: ModemClockDevice) {
        self.enable_modem_clock_device(device);
    }
    fn disable_device(&mut self, device: ModemClockDevice) {
        self.disable_modem_clock_device(device);
    }
}

impl<P: crate::radio::phy::registers::RadioPlacement> I2cMasterSource for RadioPhyRegisters<P> {
    fn i2c_master_source(
        &self,
    ) -> oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m {
        self.phy_i2c_master_source()
    }
    fn set_i2c_master_source(
        &mut self,
        source: oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
    ) {
        self.set_phy_i2c_master_source(source);
    }
}

/// Borrowed chip binding; this owner lends no register handle to the family.
pub(crate) struct ModemExecution<'a, H, G> {
    pub(crate) port: &'a mut H,
    pub(crate) platform: &'a mut G,
}

impl<H: ModemClockPort, G: PlatformGates>
    oer_chips_family_radio_modem_clock::execution::RegisterPort<Dependency>
    for ModemExecution<'_, H, G>
{
    type Device = ModemClockDevice;
    type Clock = PlatformClock;
    type PowerState = H::PowerState;

    fn action(
        dependency: Dependency,
    ) -> oer_chips_family_radio_modem_clock::execution::Action<ModemClockDevice, PlatformClock>
    {
        use super::ChipDependency as D;
        use oer_chips_family_radio_modem_clock::execution::Action;
        Action::Device(match dependency.0 {
            D::ModemAdcCommonFe => ModemClockDevice::ModemAdcCommonFe,
            D::ModemPrivateFe => ModemClockDevice::ModemPrivateFe,
            D::WifiApb => ModemClockDevice::WifiApb,
            D::WifiBb44m => ModemClockDevice::WifiBaseband44m,
            D::WifiMac => ModemClockDevice::WifiMac,
            D::WifiBb => ModemClockDevice::WifiBaseband,
            D::WifiBb80x1 => ModemClockDevice::WifiBaseband80x1,
            D::Etm => ModemClockDevice::Etm,
            D::BtMac => ModemClockDevice::BluetoothMac,
            D::BtPeripheral => ModemClockDevice::BluetoothPeripheral,
            D::BtApbAndSecurity => ModemClockDevice::BluetoothApb,
            D::BtIeee802154CommonBaseband => ModemClockDevice::BluetoothIeee802154CommonBaseband,
            D::Ieee802154ApbAndMac => ModemClockDevice::Ieee802154Mac,
            D::Pll160AndModemSource => {
                return Action::Source {
                    clock: PlatformClock::Pll160m,
                    device: ModemClockDevice::PllSourceGate,
                };
            }
            D::AnalogI2cMaster => return Action::Platform(PlatformClock::AnalogI2cMaster),
            D::Coexistence => return Action::Platform(PlatformClock::ModemCoexistence),
        })
    }

    fn publish_power_state(&mut self) -> H::PowerState {
        self.port.publish_power_state()
    }

    fn withdraw_power_state(&mut self, found: H::PowerState) {
        self.port.withdraw_power_state(found);
    }

    fn enable_device(&mut self, device: ModemClockDevice) {
        self.port.enable_device(device);
    }

    fn disable_device(&mut self, device: ModemClockDevice) {
        self.port.disable_device(device);
    }

    fn acquire_clock(&mut self, clock: PlatformClock) {
        self.platform.acquire(clock, self.port);
    }

    fn release_clock(&mut self, clock: PlatformClock) {
        self.platform.release(clock, self.port);
    }
}

#[cfg(test)]
mod tests;
