//! Target executor for the modem clock accounting.
//!
//! The accounting decides which dependency edges a module request needs;
//! this executor performs each edge. None can refuse. Modem gates
//! go to the radio PAC. The upstream 160 MHz source, the analog-I2C master
//! clock and the coexistence clock are the radio domain's platform clocks
//! ([`PlatformClocks`]), which count their holders.
//!
//! For the modem PLL-source dependency the executor takes the 160 MHz
//! source before opening the modem gate and gives it back after closing the
//! gate, in the vendor order. Each platform hold lives in
//! [`ModemPlatformClocks`] while its dependency is enabled.

use crate::{
    power::platform::{PlatformClock, PlatformGates, PlatformHold},
    radio::modem::ModemClockDevice,
    radio::phy::RadioPhyRegisters,
};

use super::{ChipDependency, Dependency};

/// The platform holds the modem clock accounting's dependency edges keep,
/// one a platform clock while a dependency that needs it is enabled.
#[derive(Debug, Default)]
pub(crate) struct ModemPlatformClocks {
    pll_f160m: Option<PlatformHold>,
    analog_i2c: Option<PlatformHold>,
    coexistence: Option<PlatformHold>,
}

impl ModemPlatformClocks {
    fn slot(&mut self, clock: PlatformClock) -> &mut Option<PlatformHold> {
        match clock {
            PlatformClock::Pll160m => &mut self.pll_f160m,
            PlatformClock::AnalogI2cMaster => &mut self.analog_i2c,
            PlatformClock::ModemCoexistence => &mut self.coexistence,
        }
    }

    /// Take `clock` for its dependency's acquire edge.
    fn acquire(&mut self, clock: PlatformClock, platform: &mut impl PlatformGates) {
        let slot = self.slot(clock);
        if slot.is_none() {
            *slot = Some(platform.acquire(clock));
        }
    }

    /// Give back the hold `clock`'s dependency keeps.
    fn release(&mut self, clock: PlatformClock, platform: &mut impl PlatformGates) {
        if let Some(hold) = self.slot(clock).take() {
            platform.release(hold);
        }
    }
}

/// Modem clock gates driven by the radio PAC.
pub(crate) trait ModemClockPort {
    /// Publish the active modem state and its clock maps before any module
    /// gate is opened, including the PHY's pre-client registration clocks.
    fn prepare_power_state(&mut self);
    fn enable_device(&mut self, device: ModemClockDevice);
    fn disable_device(&mut self, device: ModemClockDevice);
}

impl<P: crate::radio::phy::registers::RadioPlacement> ModemClockPort for RadioPhyRegisters<P> {
    fn prepare_power_state(&mut self) {
        self.prepare_modem_syscon_clock_map();
        self.prepare_shared_modem_clock_map();
        self.publish_modem_power_state();
    }

    fn enable_device(&mut self, device: ModemClockDevice) {
        self.enable_modem_clock_device(device);
    }

    fn disable_device(&mut self, device: ModemClockDevice) {
        self.disable_modem_clock_device(device);
    }
}

/// Borrowed chip binding; this owner lends no register handle to the family.
pub(crate) struct ModemExecution<'a, H, G> {
    pub(crate) port: &'a mut H,
    pub(crate) held: &'a mut ModemPlatformClocks,
    pub(crate) platform: &'a mut G,
}

/// The platform clock a dependency's edge takes before its modem gate, or
/// alone: the 160 MHz reference for the modem PLL source, and the analog-I2C
/// master's and coexistence's own clocks.
pub(crate) const fn platform_clock_of(dependency: ChipDependency) -> Option<PlatformClock> {
    match dependency {
        ChipDependency::Pll160AndModemSource => Some(PlatformClock::Pll160m),
        ChipDependency::AnalogI2cMaster => Some(PlatformClock::AnalogI2cMaster),
        ChipDependency::Coexistence => Some(PlatformClock::ModemCoexistence),
        ChipDependency::ModemAdcCommonFe
        | ChipDependency::ModemPrivateFe
        | ChipDependency::WifiApb
        | ChipDependency::WifiBb44m
        | ChipDependency::WifiMac
        | ChipDependency::WifiBb
        | ChipDependency::WifiBb80x1
        | ChipDependency::Etm
        | ChipDependency::BtMac
        | ChipDependency::BtPeripheral
        | ChipDependency::BtApbAndSecurity
        | ChipDependency::BtIeee802154CommonBaseband
        | ChipDependency::Ieee802154ApbAndMac => None,
    }
}

impl<H: ModemClockPort, G: PlatformGates>
    oer_chips_family_radio_modem_clock::execution::RegisterPort<Dependency>
    for ModemExecution<'_, H, G>
{
    type Device = ModemClockDevice;
    type Clock = PlatformClock;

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

    fn prepare_power_state(&mut self) {
        self.port.prepare_power_state();
    }

    fn enable_device(&mut self, device: ModemClockDevice) {
        self.port.enable_device(device);
    }

    fn disable_device(&mut self, device: ModemClockDevice) {
        self.port.disable_device(device);
    }

    fn acquire_clock(&mut self, clock: PlatformClock) {
        self.held.acquire(clock, self.platform);
    }

    fn release_clock(&mut self, clock: PlatformClock) {
        self.held.release(clock, self.platform);
    }
}

#[cfg(test)]
mod tests;
