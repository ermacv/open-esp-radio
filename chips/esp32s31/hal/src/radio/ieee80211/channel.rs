//! Narrow register capability for one PHY channel transaction.

use crate::{radio::phy::restore::PhyRouteState, system::owner::SharedPhyAccess};

use crate::{radio::ieee80211::registers::WifiRadioRegisters, radio::phy::RadioPhyRegisters};

/// Temporary channel-programming borrow: the Wi-Fi client's MAC with the
/// shared PHY and route restore state borrowed from the radio domain.
///
/// Dropping this value ends every borrow; no PAC owner or generic register
/// accessor is exposed.
struct ChannelRegisters<'radio> {
    mac: &'radio mut WifiRadioRegisters,
    phy: &'radio mut RadioPhyRegisters,
    restore: &'radio mut PhyRouteState,
    bus: &'radio mut crate::radio::phy::registers::AnalogBus,
    sensor: crate::peripherals::temperature_sensor::TemperatureReader<'radio>,
}

impl ChannelRegisters<'_> {
    fn mac_mut(&mut self) -> &mut WifiRadioRegisters {
        self.mac
    }

    fn radio_phy(&self) -> &RadioPhyRegisters {
        self.phy
    }

    fn route_state(&self) -> &PhyRouteState {
        self.restore
    }

    fn phy_parts_mut(&mut self) -> (&mut RadioPhyRegisters, &mut PhyRouteState) {
        (self.phy, self.restore)
    }
}

/// One channel operation's registers: the Wi-Fi client's MAC with the
/// shared PHY and its route state borrowed from the radio domain, and the
/// platform. Letting it go ends every borrow.
pub struct RadioChannelHal<'radio, P> {
    pub(crate) platform: &'radio mut P,
    registers: ChannelRegisters<'radio>,
}

impl<'radio, P> RadioChannelHal<'radio, P> {
    pub(crate) fn from_leased(
        platform: &'radio mut P,
        mac: &'radio mut WifiRadioRegisters,
        phy: &'radio mut RadioPhyRegisters,
        restore: &'radio mut PhyRouteState,
        bus: &'radio mut crate::radio::phy::registers::AnalogBus,
        sensor: crate::peripherals::temperature_sensor::TemperatureReader<'radio>,
    ) -> Self {
        Self {
            platform,
            registers: ChannelRegisters {
                mac,
                phy,
                restore,
                bus,
                sensor,
            },
        }
    }
}

impl<P> crate::sealed::SharedPhyAccess for RadioChannelHal<'_, P> {
    type Placement = crate::radio::phy::registers::ChipPlacement;

    fn pac(&self) -> &RadioPhyRegisters {
        self.registers.radio_phy()
    }

    fn route_state(&self) -> &PhyRouteState {
        self.registers.route_state()
    }

    fn parts_mut(&mut self) -> (&mut RadioPhyRegisters, &mut PhyRouteState) {
        self.registers.phy_parts_mut()
    }

    fn restore_and_bus_mut(
        &mut self,
    ) -> (
        &mut PhyRouteState,
        &mut crate::radio::phy::registers::AnalogBus,
    ) {
        (self.registers.restore, self.registers.bus)
    }

    fn bus(&self) -> &crate::radio::phy::registers::AnalogBus {
        self.registers.bus
    }

    fn bus_mut(&mut self) -> &mut crate::radio::phy::registers::AnalogBus {
        self.registers.bus
    }
}

impl<P> SharedPhyAccess for RadioChannelHal<'_, P> {}

impl<P> crate::system::owner::SensorAccess for RadioChannelHal<'_, P> {
    fn temperature_code(&self) -> u8 {
        self.registers.sensor.code()
    }

    fn read_temperature_dac<W: crate::wait::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, crate::peripherals::analog_bus::Fault<W::Exhausted>> {
        self.registers.sensor.read_dac(
            crate::peripherals::analog_bus::Master::new(&mut self.registers.bus.master),
            wait,
        )
    }

    fn write_temperature_dac<W: crate::wait::Wait>(
        &mut self,
        dac: crate::peripherals::temperature_sensor::SensorDac,
        wait: W,
    ) -> Result<(), crate::peripherals::analog_bus::Fault<W::Exhausted>> {
        self.registers.sensor.write_dac(
            crate::peripherals::analog_bus::Master::new(&mut self.registers.bus.master),
            dac,
            wait,
        )
    }
}

impl<P> RadioChannelHal<'_, P> {
    /// Borrow the platform through the channel transaction.
    ///
    /// Callers remain constrained by their generic platform traits; this does
    /// not expose the radio PAC owner.
    #[doc(hidden)]
    pub fn platform_mut(&mut self) -> &mut P {
        self.platform
    }

    pub fn request_mac_stop(&mut self) {
        crate::radio::ieee80211::mac::WifiMacHal::from_mac(self.registers.mac_mut())
            .request_channel_stop();
    }

    pub fn mac_active_state(&mut self) -> u8 {
        crate::radio::ieee80211::mac::WifiMacHal::from_mac(self.registers.mac_mut())
            .channel_active_state()
    }

    pub fn restart_mac(&mut self) -> u8 {
        crate::radio::ieee80211::mac::WifiMacHal::from_mac(self.registers.mac_mut())
            .restart_after_channel_switch()
    }
}
