//! The radio's partitions as the root hands them out, in [`RadioHardware`], the protocol-neutral
//! radio root: [`RadioHardware::split`] hands every partition out at once, each to its owner;
//! [`RadioHardware::reunite`] takes them all back and cannot refuse.

use oer_ip_espressif_wifi_mac_block::receive::Limits;
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_pac::ownership::{
    AnalogBusPeripherals, CoexistencePeripherals, MacLocalTimePeripherals, RadioClockPeripherals,
    RadioPhyPeripherals, SharedRadioPeripherals, TemperatureSensorPeripherals,
    WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
};

use super::{
    clocks::{ClockParts, RadioClocks, Reference},
    ieee80211::{
        client::MacAtRest,
        registers::{RadioAccess, WifiRxDmaRegisters, receive_walker},
    },
    phy::{PhyPartition, power_words},
    places::{RadioAnalogBus, RadioPlaces},
};

/// The radio's partitions as the PAC gives them out: the root's, or a test's over its memories.
pub struct RadioParts<P: RadioPlaces = ChipPlaces> {
    pub wifi_mac: WifiMacPeripherals<P>,
    pub wifi_rx_dma: WifiRxDmaPeripherals<P>,
    pub wifi_interrupts: WifiInterruptPeripherals<P>,
    pub mac_local_time: MacLocalTimePeripherals<P>,
    pub radio_clocks: RadioClockPeripherals<P>,
    pub radio_phy: RadioPhyPeripherals<P>,
    pub coexistence: CoexistencePeripherals<P>,
    pub shared_radio: SharedRadioPeripherals<P>,
    pub analog_bus: AnalogBusPeripherals<P>,
    pub temperature_sensor: TemperatureSensorPeripherals<P>,
}

/// Unique protocol-neutral owner of every ESP32-S31 radio partition.
///
/// One split consumes it, so there is no second owner of anything, and the reunion of what the split gave
/// is this again.
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::radio::clocks::Reference;
/// use oer_soc_espressif_esp32s31_hal::radio::partitions::RadioHardware;
///
/// # fn split_twice(hardware: RadioHardware, one: Reference, other: Reference) {
/// let _first = hardware.split(one);
/// let _second = hardware.split(other);
/// # }
/// ```
#[must_use = "dropping the radio root permanently loses the unique hardware capability"]
pub struct RadioHardware<P: RadioPlaces = ChipPlaces> {
    clocks: ClockParts<P>,
    phy: PhyPartition<P>,
    wifi: WifiPartition<P>,
    analog: RadioAnalogBus<P>,
    sensor: crate::peripherals::temperature_sensor::ShutSensor<P::Sensor>,
    sensor_supply: crate::peripherals::temperature_sensor::SensorSupply<P>,
}

impl<P: RadioPlaces> RadioHardware<P> {
    /// The temperature sensor's SAR power and reset word, before the
    /// split ([`SensorSupply::observe_power_word`]). Writes nothing.
    ///
    /// [`SensorSupply::observe_power_word`]: crate::peripherals::temperature_sensor::SensorSupply::observe_power_word
    pub fn observe_sensor_power_word(&self) -> u32 {
        self.sensor_supply.observe_power_word()
    }

    /// The radio's power, clock and reset words and the modem bus, before the
    /// split. Writes nothing.
    pub fn observe_power(&self) -> (power_words::RadioPowerWords, power_words::ModemBus<'_>) {
        power_words::observe_power(&self.clocks, &self.phy.registers)
    }

    /// The Wi-Fi baseband open behind the open modem register bus `bus`,
    /// before the split: its proof, or what keeps it closed. Writes nothing.
    pub fn observe_baseband<'a>(
        &'a self,
        bus: &power_words::ModemBusOpen<'a>,
    ) -> Result<power_words::BasebandOpen<'a>, power_words::BasebandClosed> {
        self.clocks.observe_baseband(bus)
    }

    /// The AGC's antenna control word behind the open Wi-Fi baseband
    /// `baseband`, before the split. Writes nothing.
    pub fn observe_agc_antenna_control(
        &self,
        baseband: &power_words::BasebandOpen<'_>,
    ) -> oer_ip_espressif_wifi_bb_block::registers::agc_antenna_control::R {
        self.phy.registers.observe_agc_antenna_control(baseband)
    }

    /// The radio's root of its `parts`, the MAC held to the memory `dma`. This performs no MMIO.
    pub fn compose(parts: RadioParts<P>, dma: core::ops::Range<usize>) -> Self {
        let RadioParts {
            wifi_mac,
            wifi_rx_dma,
            wifi_interrupts,
            mac_local_time,
            radio_clocks,
            radio_phy,
            coexistence,
            shared_radio,
            analog_bus,
            temperature_sensor,
        } = parts;
        let (sensor, sensor_supply) =
            crate::peripherals::temperature_sensor::parts(temperature_sensor);
        Self {
            clocks: ClockParts::new(radio_clocks),
            phy: PhyPartition::new(radio_phy, coexistence, shared_radio),
            wifi: WifiPartition {
                mac: RadioAccess::new(wifi_mac, wifi_interrupts, mac_local_time),
                rx_dma: receive_walker(wifi_rx_dma, Limits::round(dma)),
            },
            analog: oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus::new(
                analog_bus.i2c_ana_mst,
                analog_bus.phy_i2c_command_ram,
            ),
            sensor,
            sensor_supply,
        }
    }
}

/// The Wi-Fi MAC's partitions, taken from a concurrent split.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiPartition<P: RadioPlaces = ChipPlaces> {
    mac: MacAtRest<P>,
    rx_dma: WifiRxDmaRegisters<P>,
}

impl<P: RadioPlaces> WifiPartition<P> {
    pub(crate) fn into_parts(self) -> (MacAtRest<P>, WifiRxDmaRegisters<P>) {
        (self.mac, self.rx_dma)
    }

    pub(crate) const fn from_parts(mac: MacAtRest<P>, rx_dma: WifiRxDmaRegisters<P>) -> Self {
        Self { mac, rx_dma }
    }
}

/// What a split gives, each to its owner, which passes it by itself. On the chip the clocks alone are more than
/// a right to registers.
pub struct RadioPartitions<P: RadioPlaces = ChipPlaces> {
    /// The words by which the modem is clocked, for the PHY and for each protocol.
    pub clocks: RadioClocks<P>,
    pub phy: PhyPartition<P>,
    pub wifi: WifiPartition<P>,
    /// The analog bus: a PHY's registration is lent it for its life.
    pub analog: RadioAnalogBus<P>,
    /// The temperature sensor: its owner powers it by the unit's driver and lends the
    /// powered sensor to what reads it.
    pub sensor: crate::peripherals::temperature_sensor::ShutSensor<P::Sensor>,
    /// What the sensor stands on, lent to its power-on.
    pub sensor_supply: crate::peripherals::temperature_sensor::SensorSupply<P>,
}

impl<P: RadioPlaces> RadioHardware<P> {
    /// Split the root. This performs no MMIO and cannot refuse.
    ///
    /// `reference` is the radio's share of the 160 MHz reference: the source of the modem's PLL
    /// clock is behind that gate, so the radio runs for as long as its clocks have it.
    pub fn split(self, reference: Reference) -> RadioPartitions<P> {
        let Self {
            clocks,
            phy,
            wifi,
            analog,
            sensor,
            sensor_supply,
        } = self;
        RadioPartitions {
            clocks: RadioClocks::of(clocks, reference),
            phy,
            wifi,
            analog,
            sensor,
            sensor_supply,
        }
    }

    /// Reunite a split into the neutral root. This performs no MMIO and cannot refuse: whatever holds a
    /// clock or the PHY borrows what is given back here, so nothing does.
    ///
    /// The share of the
    /// reference comes back beside the root: a split takes it again, or the tree's owner.
    pub fn reunite(partitions: RadioPartitions<P>) -> (Self, Reference) {
        let RadioPartitions {
            clocks,
            phy,
            wifi,
            analog,
            sensor,
            sensor_supply,
        } = partitions;
        let (clocks, reference) = clocks.into_parts();
        let hardware = Self {
            clocks,
            phy,
            wifi,
            analog,
            sensor,
            sensor_supply,
        };
        (hardware, reference)
    }
}

#[cfg(test)]
mod tests;
