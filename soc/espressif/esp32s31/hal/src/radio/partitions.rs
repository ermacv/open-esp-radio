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

impl RadioHardware<ChipPlaces> {
    /// A measure, not merged: `of` 0: `CLK_CONF_POWER_ST` behind the modem's register bus; 1: the analog master's
    /// `I2C0_CTRL1` behind its gate; 2: the first word of its command memory behind the same.
    #[expect(unsafe_code, reason = "a measure, not merged")]
    pub fn measure_gate(&mut self, of: u32, mut step: impl FnMut(u32), mut read: impl FnMut(u32)) {
        use crate::power::clock::Dependency;
        use oer_soc_espressif_family_radio_modem_clock::RegisterPort as _;
        fn load(at: usize) -> u32 {
            let word: *const u32 = core::ptr::with_exposed_provenance(at);
            // SAFETY: a measure: a mapped register of the modem, which nobody else reaches meanwhile.
            let read = unsafe { word.read_volatile() };
            oer_portable_machine_riscv::fence();
            read
        }
        fn store(at: usize, value: u32) {
            let word: *mut u32 = core::ptr::with_exposed_provenance_mut(at);
            // SAFETY: as above.
            unsafe { word.write_volatile(value) };
            oer_portable_machine_riscv::fence();
        }
        let radio = &mut self.partitions.shared.radio_phy;
        let bus = radio.publish_modem_power_state();
        radio.open(Dependency::Pll160AndModemSource, &bus);
        radio.open(Dependency::AnalogI2cMaster, &bus);
        let (at, one, two) = match of {
            0 => (0x2010_9c0c, 0x5555_5500, 0x6666_6600),
            1 | 3 => (0x2010_f824, 0x155, 0x2aa),
            _ => (0x2010_fc00, 0x1234_5678, 0x0abc_def0),
        };
        // `MODEM_LPCON.CLK_CONF_FORCE_ON`, whose bit 2 is `CLK_I2C_MST_FO`.
        let forced = load(0x2010_f01c);
        read(forced);
        if of >= 3 {
            store(0x2010_f01c, forced & !4);
        }
        step(1);
        let found = load(at);
        read(found);
        step(2);
        store(at, one);
        read(load(at));
        if of == 0 {
            radio.peripherals.modem_clocks.close_register_bus();
        } else {
            radio.close(Dependency::AnalogI2cMaster, &bus);
        }
        oer_portable_machine_riscv::fence();
        step(3);
        read(load(at));
        step(4);
        store(at, two);
        step(5);
        read(load(at));
        step(6);
        if of == 0 {
            radio.peripherals.modem_clocks.open_register_bus();
        } else {
            radio.open(Dependency::AnalogI2cMaster, &bus);
        }
        oer_portable_machine_riscv::fence();
        step(7);
        read(load(at));
        store(at, found);
        store(0x2010_f01c, forced);
        radio.close(Dependency::AnalogI2cMaster, &bus);
        radio.close(Dependency::Pll160AndModemSource, &bus);
        radio.withdraw_modem_power_state(bus);
        step(9);
    }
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
