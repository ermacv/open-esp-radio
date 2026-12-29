//! The radio's partitions as the root hands them out, in [`RadioHardware`], the protocol-neutral
//! radio root: [`RadioHardware::split`] hands every protocol partition out at once and places the
//! shared partitions in one [`RadioDomain`]; [`RadioHardware::reunite`] takes them all back and
//! cannot refuse.

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::receive::Limits;
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_placement::Occupied;
use oer_soc_espressif_esp32s31_pac::ownership::{
    AnalogBusPeripherals, CoexistencePeripherals, MacLocalTimePeripherals, RadioPhyPeripherals,
    SharedRadioPeripherals, TemperatureSensorPeripherals, WifiInterruptPeripherals,
    WifiMacPeripherals, WifiRxDmaPeripherals,
};

use super::{
    domain::{RadioDomain, Reference},
    ieee80211::{
        client::MacAtRest,
        registers::{RadioAccess, WifiRxDmaRegisters, receive_walker},
    },
    modem::SharedRadioRegisters,
    phy::RadioPhyRegisters,
    places::{RadioAnalogBus, RadioPlaces},
};

/// The radio's partitions as the PAC gives them out: the root's, or a test's over its memories.
pub struct RadioParts<P: RadioPlaces = ChipPlaces> {
    pub wifi_mac: WifiMacPeripherals<P>,
    pub wifi_rx_dma: WifiRxDmaPeripherals<P>,
    pub wifi_interrupts: WifiInterruptPeripherals<P>,
    pub mac_local_time: MacLocalTimePeripherals<P>,
    pub radio_phy: RadioPhyPeripherals<P>,
    pub coexistence: CoexistencePeripherals<P>,
    pub shared_radio: SharedRadioPeripherals<P>,
    pub analog_bus: AnalogBusPeripherals<P>,
    pub temperature_sensor: TemperatureSensorPeripherals<P>,
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, H> RadioParts<oer_portable_machine_mmio::hook::HookedPlaces<'a, H>>
where
    H: oer_portable_machine_mmio::hook::Hook,
{
    /// The radio's partitions over the memories of `hook`.
    pub fn hooked(hook: &'a H) -> Self {
        Self {
            wifi_mac: WifiMacPeripherals::hooked(hook),
            wifi_rx_dma: WifiRxDmaPeripherals::hooked(hook),
            wifi_interrupts: WifiInterruptPeripherals::hooked(hook),
            mac_local_time: MacLocalTimePeripherals::hooked(hook),
            radio_phy: RadioPhyPeripherals::hooked(hook),
            coexistence: CoexistencePeripherals::hooked(hook),
            shared_radio: SharedRadioPeripherals::hooked(hook),
            analog_bus: AnalogBusPeripherals::hooked(hook),
            temperature_sensor: TemperatureSensorPeripherals::hooked(hook),
        }
    }
}

/// The radio's owners: the shared radio owner and the protocol partitions.
struct RadioPartitions<P: RadioPlaces> {
    shared: SharedRadioRegisters<P>,
    wifi: WifiPartition<P>,
    analog: RadioAnalogBus<P>,
    sensor: crate::peripherals::temperature_sensor::ShutSensor<P::Sensor>,
    sensor_supply: crate::peripherals::temperature_sensor::SensorSupply<P>,
}

/// Unique protocol-neutral owner of every ESP32-S31 radio partition.
///
/// It can be consumed by exactly one concurrent split, which cannot
/// manufacture a second owner. The split returns the complete root after
/// every partition and the domain have been reunited. Protocol-specific
/// cached state is deliberately not retained in this neutral owner.
///
/// ```compile_fail,E0382
/// use core::mem::MaybeUninit;
/// use oer_soc_espressif_esp32s31_hal::radio::domain::{RadioDomain, Reference};
/// use oer_soc_espressif_esp32s31_hal::radio::partitions::RadioHardware;
///
/// # fn split_twice(hardware: RadioHardware, one: Reference, other: Reference) {
/// let (mut first, mut second) = (MaybeUninit::<RadioDomain>::uninit(), MaybeUninit::<RadioDomain>::uninit());
/// let _first = hardware.split(&mut first, one);
/// let _second = hardware.split(&mut second, other);
/// # }
/// ```
#[must_use = "dropping the radio root permanently loses the unique hardware capability"]
pub struct RadioHardware<P: RadioPlaces = ChipPlaces> {
    partitions: RadioPartitions<P>,
}

impl<P: RadioPlaces> RadioHardware<P> {
    /// The temperature sensor's SAR power and reset word, before the
    /// split ([`SensorSupply::observe_power_word`]). Writes nothing.
    ///
    /// [`SensorSupply::observe_power_word`]: crate::peripherals::temperature_sensor::SensorSupply::observe_power_word
    pub fn observe_sensor_power_word(&self) -> u32 {
        self.partitions.sensor_supply.observe_power_word()
    }

    /// The radio's power, clock and reset words and the modem bus, as the
    /// domain observes them ([`RadioDomain::observe_power`]), before the
    /// split. Writes nothing.
    pub fn observe_power(
        &self,
    ) -> (
        crate::radio::phy::power_words::RadioPowerWords,
        crate::radio::phy::power_words::ModemBus<'_>,
    ) {
        self.partitions.shared.radio_phy().observe_power()
    }

    /// The Wi-Fi baseband open behind the open modem register bus `bus`,
    /// as the PHY's registers observe it ([`RadioPhyRegisters::observe_baseband`]),
    /// before the split: its proof, or what keeps it closed. Writes nothing.
    ///
    /// [`RadioPhyRegisters::observe_baseband`]: crate::radio::phy::RadioPhyRegisters::observe_baseband
    pub fn observe_baseband<'a>(
        &'a self,
        bus: &crate::radio::phy::power_words::ModemBusOpen<'a>,
    ) -> Result<
        crate::radio::phy::power_words::BasebandOpen<'a>,
        crate::radio::phy::power_words::BasebandClosed,
    > {
        self.partitions.shared.radio_phy().observe_baseband(bus)
    }

    /// The AGC's antenna control word behind the open Wi-Fi baseband
    /// `baseband`, as the PHY's registers observe it, before the split.
    /// Writes nothing.
    pub fn observe_agc_antenna_control(
        &self,
        baseband: &crate::radio::phy::power_words::BasebandOpen<'_>,
    ) -> oer_ip_espressif_wifi_bb_block::registers::agc_antenna_control::R {
        self.partitions
            .shared
            .radio_phy()
            .observe_agc_antenna_control(baseband)
    }

    /// The radio's root of its `parts`, the MAC held to the memory `dma`. This performs no MMIO.
    pub fn compose(parts: RadioParts<P>, dma: core::ops::Range<usize>) -> Self {
        let RadioParts {
            wifi_mac,
            wifi_rx_dma,
            wifi_interrupts,
            mac_local_time,
            radio_phy,
            coexistence,
            shared_radio,
            analog_bus,
            temperature_sensor,
        } = parts;
        let (sensor, sensor_supply) =
            crate::peripherals::temperature_sensor::parts(temperature_sensor);
        let shared =
            SharedRadioRegisters::new(RadioPhyRegisters::new(radio_phy), coexistence, shared_radio);
        Self::new(RadioPartitions {
            shared,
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
        })
    }

    const fn new(partitions: RadioPartitions<P>) -> Self {
        Self { partitions }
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

/// Protocol partitions of a split radio root.
///
/// Each field can move to its own protocol driver; the shared radio stays in
/// the [`RadioDomain`] returned beside it.
pub struct ProtocolPartitions<P: RadioPlaces = ChipPlaces> {
    pub wifi: WifiPartition<P>,
    /// The right to the PHY's one state place, and to hold the PHY's
    /// modem clocks.
    pub phy: crate::radio::domain::PhyStateRight<crate::radio::domain::ChipPhy>,
    /// The analog bus: a PHY's registration is lent it for its life.
    pub analog: RadioAnalogBus<P>,
    /// The temperature sensor: its owner powers it by the unit's driver and lends the
    /// powered sensor to what reads it.
    pub sensor: crate::peripherals::temperature_sensor::ShutSensor<P::Sensor>,
    /// What the sensor stands on, lent to its power-on.
    pub sensor_supply: crate::peripherals::temperature_sensor::SensorSupply<P>,
}

/// The radio's share of a clock tree over the memories of `hook`. No access.
#[cfg(any(test, feature = "test-support"))]
pub fn reference_over<H: oer_portable_machine_mmio::hook::Hook>(hook: &H) -> Reference {
    let boot = oer_soc_espressif_esp32s31_pac::ownership::BootPeripherals::hooked(hook);
    let clocks = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks::new(
        boot.hp_sys_clkrst_boot_clock,
    );
    let (_trunk, shares) = clocks.share_out();
    shares.radio
}

/// The radio's domain over the memories of `hook`, by value.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn domain_over<H: oer_portable_machine_mmio::hook::Hook>(
    hook: &H,
) -> RadioDomain<oer_portable_machine_mmio::hook::HookedPlaces<'_, H>> {
    let RadioPartitions { shared, .. } =
        RadioHardware::compose(RadioParts::hooked(hook), 0..0).partitions;
    RadioDomain::new(shared, reference_over(hook))
}

impl<P: RadioPlaces> RadioHardware<P> {
    /// Split the root for concurrently running protocols into `place`. This
    /// performs no MMIO.
    ///
    /// The shared radio partitions are built in the place its owner gives, as the [`RadioDomain`] the returned
    /// handle reaches, and every protocol partition goes to
    /// [`ProtocolPartitions`]. The two are separate owners, so a protocol
    /// driver takes its partition while the radio system owns the domain.
    ///
    /// `reference` is the radio's share of the 160 MHz reference: the source of the modem's PLL
    /// clock is behind that gate, so the radio runs for as long as the domain has it.
    ///
    /// It cannot refuse.
    pub fn split<'d>(
        self,
        place: &'d mut MaybeUninit<RadioDomain<P>>,
        reference: Reference,
    ) -> (Occupied<'d, RadioDomain<P>>, ProtocolPartitions<P>) {
        let RadioPartitions {
            shared,
            wifi,
            analog,
            sensor,
            sensor_supply,
        } = self.partitions;
        (
            Occupied::fill(place, RadioDomain::new(shared, reference)),
            ProtocolPartitions {
                wifi,
                phy: crate::radio::domain::PhyStateRight::issued(),
                analog,
                sensor,
                sensor_supply,
            },
        )
    }

    /// Reunite a split into the neutral root, emptying the domain's place.
    /// This performs no MMIO and cannot refuse: the PHY's right comes back
    /// only from the PHY's take-down.
    ///
    /// The share of the
    /// reference comes back beside the root: a split takes it again, or the tree's owner.
    pub fn reunite(
        shared: Occupied<'_, RadioDomain<P>>,
        partitions: ProtocolPartitions<P>,
    ) -> (Self, Reference) {
        // The domain leaves its place by value once, at the reunion: what
        // it held becomes the root's again.
        let (domain, _place) = shared.vacate();
        let (registers, reference) = domain.into_parts();
        let ProtocolPartitions {
            wifi,
            phy: right,
            analog,
            sensor,
            sensor_supply,
        } = partitions;
        right.returned();
        let hardware = Self::new(RadioPartitions {
            shared: registers,
            wifi,
            analog,
            sensor,
            sensor_supply,
        });
        (hardware, reference)
    }
}

#[cfg(test)]
mod tests;
