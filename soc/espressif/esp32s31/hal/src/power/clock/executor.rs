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
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::Gates;

/// Modem clock gates driven by the radio PAC, the modem's power state and
/// the analog-I2C master's source select.
pub(crate) trait ModemClockPort: I2cMasterSource {
    /// Publish the modem's power state at the first hold of anything.
    fn publish_power_state(&mut self);
    /// Withdraw it to its idle values at the last release.
    fn withdraw_power_state(&mut self);
    fn enable_device(&mut self, device: ModemClockDevice);
    fn disable_device(&mut self, device: ModemClockDevice);
}

impl<P: crate::radio::phy::registers::RadioPlacement> ModemClockPort for RadioPhyRegisters<P> {
    fn publish_power_state(&mut self) {
        self.publish_modem_power_state();
    }
    fn withdraw_power_state(&mut self) {
        self.withdraw_modem_power_state();
    }
    fn enable_device(&mut self, device: ModemClockDevice) {
        self.enable_modem_clock_device(device);
    }
    fn disable_device(&mut self, device: ModemClockDevice) {
        self.disable_modem_clock_device(device);
    }
}

impl<P: crate::radio::phy::registers::RadioPlacement> I2cMasterSource for RadioPhyRegisters<P> {
    fn set_i2c_master_source(
        &mut self,
        source: oer_soc_espressif_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
    ) {
        self.peripherals
            .modem_syscon_clocks
            .select_analog_master_source(source);
    }
}

/// Borrowed chip binding; this owner lends no register handle to the family.
pub(crate) struct ModemExecution<'a, H, G> {
    pub(crate) port: &'a mut H,
    pub(crate) platform: &'a mut G,
}

impl<H: ModemClockPort, G: PlatformGates>
    oer_soc_espressif_family_radio_modem_clock::execution::RegisterPort<Dependency>
    for ModemExecution<'_, H, G>
{
    type Device = ModemClockDevice;
    type Clock = PlatformClock;

    fn action(
        dependency: Dependency,
    ) -> oer_soc_espressif_family_radio_modem_clock::execution::Action<
        ModemClockDevice,
        PlatformClock,
    > {
        use super::Dependency as D;
        use oer_soc_espressif_family_radio_modem_clock::execution::Action;
        Action::Device(match dependency {
            D::ModemAdcCommonFe => ModemClockDevice::Gates(Gates::FrontEndCommon),
            D::ModemPrivateFe => ModemClockDevice::Gates(Gates::FrontEndPrivate),
            D::WifiApb => ModemClockDevice::Gates(Gates::WifiApb),
            D::WifiBb44m => ModemClockDevice::Gates(Gates::WifiBaseband44m),
            D::WifiMac => ModemClockDevice::Gates(Gates::WifiMac),
            D::WifiBb => ModemClockDevice::WifiBaseband,
            D::WifiBb80x1 => ModemClockDevice::Gates(Gates::WifiBaseband80x1),
            D::Etm => ModemClockDevice::Gates(Gates::Etm),
            D::BtMac => ModemClockDevice::Gates(Gates::BluetoothMac),
            D::BtPeripheral => ModemClockDevice::Gates(Gates::BluetoothPeripheral),
            D::BtApbAndSecurity => ModemClockDevice::Gates(Gates::BluetoothApb),
            D::BtIeee802154CommonBaseband => ModemClockDevice::Gates(Gates::BluetoothBaseband),
            D::Ieee802154ApbAndMac => ModemClockDevice::Gates(Gates::Ieee802154Mac),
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

    fn publish_power_state(&mut self) {
        self.port.publish_power_state();
    }

    fn withdraw_power_state(&mut self) {
        self.port.withdraw_power_state();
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
