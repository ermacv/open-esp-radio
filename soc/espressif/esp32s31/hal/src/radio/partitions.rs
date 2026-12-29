//! The radio's partitions as the root hands them out, in [`RadioHardware`], the protocol-neutral
//! radio root: [`RadioHardware::split`] hands every protocol partition out at once and places the
//! shared partitions in one [`RadioDomain`]; [`RadioHardware::reunite`] takes them all back and
//! cannot refuse.

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::receive::Limits;
use oer_portable_memory_placement::Occupied;
use oer_soc_espressif_esp32s31_pac::ownership::MacLocalTimePeripherals;
#[cfg(any(test, feature = "test-support"))]
use oer_soc_espressif_esp32s31_pac::ownership::Partitions;

use super::{
    domain::{RadioDomain, Reference},
    ieee80211::{
        client::MacAtRest,
        registers::{RadioAccess, WifiRxDmaRegisters, receive_walker},
    },
    modem::SharedRadioRegisters,
    phy::RadioPhyRegisters,
};

/// The radio's partitions of the root, as `take()` hands them out.
pub(crate) struct RadioParts {
    pub(crate) wifi_mac: oer_soc_espressif_esp32s31_pac::ownership::WifiMacPeripherals,
    pub(crate) wifi_rx_dma: oer_soc_espressif_esp32s31_pac::ownership::WifiRxDmaPeripherals,
    pub(crate) wifi_interrupts: oer_soc_espressif_esp32s31_pac::ownership::WifiInterruptPeripherals,
    pub(crate) mac_local_time: MacLocalTimePeripherals,
    pub(crate) radio_phy: oer_soc_espressif_esp32s31_pac::ownership::RadioPhyPeripherals,
    pub(crate) coexistence: oer_soc_espressif_esp32s31_pac::ownership::CoexistencePeripherals,
    pub(crate) shared_radio: oer_soc_espressif_esp32s31_pac::ownership::SharedRadioPeripherals,
    pub(crate) analog_bus: oer_soc_espressif_esp32s31_pac::ownership::AnalogBusPeripherals,
    pub(crate) temperature_sensor:
        oer_soc_espressif_esp32s31_pac::ownership::TemperatureSensorPeripherals,
}

/// The radio's owners: the shared radio owner and the protocol partitions.
pub(crate) struct RadioPartitions {
    pub(crate) shared: SharedRadioRegisters,
    pub(crate) wifi: WifiPartition,
    pub(crate) analog: oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus,
    pub(crate) sensor: crate::peripherals::temperature_sensor::ShutSensor<
        crate::peripherals::temperature_sensor::SensorPlacement,
    >,
    pub(crate) sensor_supply: crate::peripherals::temperature_sensor::SensorSupply,
}

impl RadioPartitions {
    /// The radio's owners of a fictitious host-test root
    /// ([`RadioHardware::for_host_test`]): no test reaches a register
    /// through them.
    #[cfg(test)]
    pub(crate) fn for_host_test() -> Self {
        RadioHardware::for_host_test().partitions
    }

    /// Compose the radio's owners from the root's partitions. This performs
    /// no MMIO.
    ///
    /// The shared baseband's RSSI word moves to the IEEE
    /// 802.15.4 partition; the modem ETM channels go to their protocols. `dma` is what the MAC is
    /// held to.
    pub(crate) fn compose(parts: RadioParts, dma: core::ops::Range<usize>) -> Self {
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
        Self {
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
        }
    }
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
pub struct RadioHardware {
    partitions: RadioPartitions,
}

impl RadioHardware {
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

    pub(crate) fn new(partitions: RadioPartitions) -> Self {
        Self { partitions }
    }

    /// A fictitious complete radio root for one host test: no MMIO exists
    /// behind it, and no test reaches a register through it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn for_host_test() -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "a host-test root claims the typed blocks of its fictitious chip"
        )]
        // SAFETY: only host tests build this root. It is fictitious: no
        // device registers exist behind the claimed addresses on the host
        // and no test accesses one through it, so the claim need not be
        // unique.
        let claims = unsafe {
            oer_portable_machine_mmio::assume_owned::<
                oer_soc_espressif_esp32s31_pac::ownership::Claims,
            >()
        };
        Self::of_partitions(oer_soc_espressif_esp32s31_pac::ownership::partition(claims))
    }

    /// The radio root of `partitions`, the rest dropped.
    #[cfg(any(test, feature = "test-support"))]
    fn of_partitions(partitions: Partitions) -> Self {
        let Partitions {
            wifi_mac,
            wifi_rx_dma,
            wifi_interrupts,
            mac_local_time,
            radio_phy,
            coexistence,
            shared_radio,
            analog_bus,
            temperature_sensor,
            ..
        } = partitions;
        Self::new(RadioPartitions::compose(
            RadioParts {
                wifi_mac,
                wifi_rx_dma,
                wifi_interrupts,
                mac_local_time,
                radio_phy,
                coexistence,
                shared_radio,
                analog_bus,
                temperature_sensor,
            },
            0..0,
        ))
    }
}

/// The Wi-Fi MAC's partitions, taken from a concurrent split.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiPartition {
    mac: MacAtRest,
    rx_dma: WifiRxDmaRegisters,
}

impl WifiPartition {
    pub(crate) fn into_parts(self) -> (MacAtRest, WifiRxDmaRegisters) {
        (self.mac, self.rx_dma)
    }

    pub(crate) const fn from_parts(mac: MacAtRest, rx_dma: WifiRxDmaRegisters) -> Self {
        Self { mac, rx_dma }
    }
}

/// Protocol partitions of a split radio root.
///
/// Each field can move to its own protocol driver; the shared radio stays in
/// the [`RadioDomain`] returned beside it.
pub struct ProtocolPartitions {
    pub wifi: WifiPartition,
    /// The right to the PHY's one state place, and to hold the PHY's
    /// modem clocks.
    pub phy: crate::radio::domain::PhyStateRight<crate::radio::domain::ChipPhy>,
    /// The analog bus: a PHY's registration is lent it for its life.
    pub analog: oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus,
    /// The temperature sensor: its owner powers it by the unit's driver and lends the
    /// powered sensor to what reads it.
    pub sensor: crate::peripherals::temperature_sensor::ShutSensor<
        crate::peripherals::temperature_sensor::SensorPlacement,
    >,
    /// What the sensor stands on, lent to its power-on.
    pub sensor_supply: crate::peripherals::temperature_sensor::SensorSupply,
}

/// The radio's share of a test's own clock tree.
#[cfg(test)]
pub(crate) fn host_reference() -> Reference {
    let mut words =
        std::vec![0; oer_soc_espressif_esp32s31_pac::instances::hp_sys_clkrst::SIZE / 4];
    let part =
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstBootClock::host(&mut words)
            .expect("the words hold the part");
    let clocks = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks::new(part);
    let (_trunk, shares) = clocks.share_out();
    shares.radio
}

/// A test's place for a split's domain, its own memory for the test's
/// length and after.
#[cfg(test)]
pub(crate) fn host_place<T>() -> &'static mut MaybeUninit<T> {
    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()))
}

impl RadioHardware {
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
        place: &'d mut MaybeUninit<RadioDomain>,
        reference: Reference,
    ) -> (Occupied<'d, RadioDomain>, ProtocolPartitions) {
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
        shared: Occupied<'_, RadioDomain>,
        partitions: ProtocolPartitions,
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
