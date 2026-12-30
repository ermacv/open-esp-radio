//! The radio's partitions, as the chip's root gives them, put together into what each of its drivers owns, and taken
//! apart again. No register is written.

use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, Reference};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiPartition;
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::{PhyPartition, PhyRegisters};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::{self, SensorPlaces, SensorSupply, ShutSensor},
    system::radio_parts::RadioParts,
};

use crate::places::RadioPlaces;

/// What each of the radio's drivers owns, everything off.
pub struct RadioPartitions<P: RadioPlaces = ChipPlaces> {
    /// The words by which the modem is clocked, for the PHY and for each protocol.
    pub clocks: RadioClocks<P>,
    /// The PHY's registers, the analog bus among them.
    pub phy: PhyRegisters<P>,
    /// Wi-Fi's, which its level takes.
    pub wifi: WifiPartition<P>,
    /// The temperature sensor: its owner powers it by the unit's driver and lends the
    /// powered sensor to what reads it.
    pub sensor: ShutSensor<<P as SensorPlaces>::Sensor>,
    /// What the sensor stands on, lent to its power-on.
    pub sensor_supply: SensorSupply<P>,
}

/// Put the radio's `parts` together for its drivers. It cannot refuse, and there is no second owner of anything:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::Reference;
/// use oer_soc_espressif_esp32s31_drivers_radio_session::parts::split;
/// use oer_soc_espressif_esp32s31_hal::system::radio_parts::RadioParts;
///
/// fn split_twice(parts: RadioParts, one: Reference, other: Reference) {
///     let _first = split(parts, one);
///     let _second = split(parts, other);
/// }
/// ```
///
/// `reference` is the radio's share of the 160 MHz reference: the source of the modem's PLL
/// clock is behind that gate, so the radio runs for as long as its clocks have it.
pub fn split<P: RadioPlaces>(parts: RadioParts<P>, reference: Reference) -> RadioPartitions<P> {
    let (sensor, sensor_supply) = temperature_sensor::parts(parts.temperature_sensor);
    RadioPartitions {
        clocks: RadioClocks::new(parts.radio_clocks, reference),
        phy: PhyRegisters::new(PhyPartition {
            registers: parts.radio_phy,
            analog_bus: parts.analog_bus,
            coexistence: parts.coexistence,
            shared_radio: parts.shared_radio,
        }),
        wifi: WifiPartition {
            mac: parts.wifi_mac,
            rx_dma: parts.wifi_rx_dma,
            interrupts: parts.wifi_interrupts,
            local_time: parts.mac_local_time,
            dma: parts.dma,
        },
        sensor,
        sensor_supply,
    }
}

/// Take them apart into what the root gave, with the share of the reference. It cannot refuse: whatever holds a
/// clock or the PHY borrows what is given back here, so nothing does.
pub fn reunite<P: RadioPlaces>(partitions: RadioPartitions<P>) -> (RadioParts<P>, Reference) {
    let RadioPartitions {
        clocks,
        phy,
        wifi,
        sensor,
        sensor_supply,
    } = partitions;
    let (radio_clocks, reference) = clocks.into_parts();
    let phy = phy.into_partition();
    let parts = RadioParts {
        wifi_mac: wifi.mac,
        wifi_rx_dma: wifi.rx_dma,
        wifi_interrupts: wifi.interrupts,
        mac_local_time: wifi.local_time,
        radio_clocks,
        radio_phy: phy.registers,
        coexistence: phy.coexistence,
        shared_radio: phy.shared_radio,
        analog_bus: phy.analog_bus,
        temperature_sensor: temperature_sensor::whole(sensor, sensor_supply),
        dma: wifi.dma,
    };
    (parts, reference)
}

#[cfg(test)]
mod tests;
