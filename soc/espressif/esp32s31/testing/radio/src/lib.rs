//! The ESP32-S31's radio over a journal of register accesses: the HAL's own values, put together by
//! its own constructors of the parts that the PAC gives out over the journal's memories, and lent to
//! a test. What a test needs of the blocks alone lies in `testing/models`.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_portable_machine_model::{Answers, InJournal, JournalLog, JournalPlaces};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    self, Reader, Sensor, SensorSupply, ShutSensor,
};
use oer_soc_espressif_esp32s31_hal::radio::{
    clocks::{RadioClocks, Reference, WifiBusHeld, WithCalibration},
    owner::SensedHardware,
    partitions::{RadioHardware, RadioPartitions, RadioParts},
    phy::{PhyChannelWidth, PhyHardware, PhyModule, PhyPartition, RadioPhyRegisters},
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{
        AnalogBusPeripherals, BootPeripherals, CoexistencePeripherals, MacLocalTimePeripherals,
        RadioClockPeripherals, RadioPhyPeripherals, SharedRadioPeripherals,
        TemperatureSensorPeripherals, WifiInterruptPeripherals, WifiMacPeripherals,
        WifiRxDmaPeripherals,
    },
};

use oer_ip_espressif_tsens_block::RangeSince;
use oer_ip_espressif_wifi_mac_block::{AtReset, Mac, Open, receive::Limits};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::{LendsRadio, OpenMac, ResetMac, WifiOff},
    registers::{MacInterruptEventRegisters, RadioAccess, WifiRxDmaRegisters},
};
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;

/// Lend `run` the PHY's registers over `log`, every clock of theirs taken as open: whether a gate stood open in
/// a run is the journal's model to say.
pub fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlaces<'_, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |mut hardware, _sensor, _supply| run(&mut hardware))
}

/// [`with_hardware`], with the temperature sensor's reader beside the
/// registers, the sensor taken as powered: its
/// power is its owner's, not the procedure's under test.
pub fn with_sensed_hardware<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut SensedHardware<'_, JournalPlaces<'l, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |hardware, sensor, _supply| {
        let mut range = RangeSince::Stands;
        run(&mut SensedHardware::new(
            hardware,
            Reader::new(Sensor::new(sensor.opened(&())), &mut range),
        ))
    })
}

/// The PHY's registers, the temperature sensor and what it stands on, over
/// `log`, lent to `run`: what a run over a sensor that its driver powers has.
pub fn with_hardware_and_sensor<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl for<'h> FnOnce(
        PhyHardware<'h, JournalPlaces<'l, A, M>, WithCalibration>,
        &'h mut ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
        &'h mut SensorSupply<JournalPlaces<'l, A, M>>,
    ) -> R,
) -> R {
    let AnalogBusPeripherals {
        i2c_ana_mst,
        phy_i2c_command_ram,
    } = AnalogBusPeripherals::hooked(log);
    let mut bus = AnalogBus::new(i2c_ana_mst, phy_i2c_command_ram);
    let mut registers = RadioPhyRegisters::new(RadioPhyPeripherals::hooked(log));
    let (mut sensor, mut supply) =
        temperature_sensor::parts(TemperatureSensorPeripherals::hooked(log));
    run(
        PhyHardware::opened(&mut registers, &mut bus, &()),
        &mut sensor,
        &mut supply,
    )
}

/// The PHY's module, the temperature sensor and what it stands on, given to `run`: of a radio that is
/// split over `log`, its modem clocks free. What a test of the module's frames, and of the operations of the
/// PHY's owner over them, runs on.
pub fn with_phy_module<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(
        PhyModule<'_, JournalPlaces<'l, A, M>>,
        (
            ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
            SensorSupply<JournalPlaces<'l, A, M>>,
        ),
    ) -> R,
) -> R {
    let RadioPartitions {
        mut clocks,
        mut phy,
        mut analog,
        sensor,
        sensor_supply,
        ..
    } = RadioHardware::compose(parts(log), 0..0).split(reference(log));
    run(
        PhyModule::over(&mut clocks, &mut phy, &mut analog),
        (sensor, sensor_supply),
    )
}

/// The DMA memory of the image that a journal's run stands for.
pub const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The radio's partitions over the memories of `log`, a journal or what stands before one.
fn parts<H: Hook>(log: &H) -> RadioParts<HookedPlaces<'_, H>> {
    RadioParts {
        wifi_mac: WifiMacPeripherals::hooked(log),
        wifi_rx_dma: WifiRxDmaPeripherals::hooked(log),
        wifi_interrupts: WifiInterruptPeripherals::hooked(log),
        mac_local_time: MacLocalTimePeripherals::hooked(log),
        radio_clocks: RadioClockPeripherals::hooked(log),
        radio_phy: RadioPhyPeripherals::hooked(log),
        coexistence: CoexistencePeripherals::hooked(log),
        shared_radio: SharedRadioPeripherals::hooked(log),
        analog_bus: AnalogBusPeripherals::hooked(log),
        temperature_sensor: TemperatureSensorPeripherals::hooked(log),
    }
}

/// The radio's share of a clock tree over the memories of `log`. No access.
fn reference<H: Hook>(log: &H) -> Reference {
    let boot = BootPeripherals::hooked(log);
    let (_trunk, shares) = BootClocks::new(boot.hp_sys_clkrst_boot_clock).share_out();
    shares.radio
}

/// The radio's clocks with nothing held and the PHY's words, for a test of Wi-Fi's level without a PHY.
pub struct ClocksAndPhy<P: RadioPlaces> {
    pub clocks: RadioClocks<P>,
    pub phy: PhyPartition<P>,
}

impl<P: RadioPlaces> LendsRadio for ClocksAndPhy<P> {
    type Placement = P;
    fn clocks(&mut self) -> &mut RadioClocks<P> {
        &mut self.clocks
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.phy.write_back_in_the_mac(width, wifi);
    }
}

/// Both over `log`.
fn clocks_and_phy<H: Hook>(log: &H) -> ClocksAndPhy<HookedPlaces<'_, H>> {
    let RadioParts {
        radio_clocks,
        radio_phy,
        coexistence,
        shared_radio,
        ..
    } = parts(log);
    ClocksAndPhy {
        clocks: RadioClocks::new(radio_clocks, reference(log)),
        phy: PhyPartition::new(radio_phy, coexistence, shared_radio),
    }
}

/// The Wi-Fi MAC's registers over `log`, the MAC taken as open.
fn mac<H: Hook>(log: &H) -> OpenMac<HookedPlaces<'_, H>> {
    let RadioParts {
        wifi_mac,
        wifi_interrupts,
        mac_local_time,
        ..
    } = parts(log);
    RadioAccess::new(wifi_mac, wifi_interrupts, mac_local_time)
        .modelled(|_off| Open::of_modelled(Mac::hooked(log)))
}

/// Lend `run` the Wi-Fi MAC's registers over `log`.
pub fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut OpenMac<JournalPlaces<'l, A, M>>) -> R,
) -> R {
    run(&mut mac(log))
}

/// What a run of the MAC holds and its stop needs, all over one journal or what stands before it: the
/// radio's clocks and the PHY's words, the MAC's registers taken as clocked and the
/// receive walker's registers.
pub struct MacParts<'l, H: Hook> {
    /// What resets the MAC's block and writes the PHY's words back in it.
    pub radio: ClocksAndPhy<HookedPlaces<'l, H>>,
    /// The MAC's registers.
    pub access: OpenMac<HookedPlaces<'l, H>>,
    /// The walker's registers.
    pub walker: WifiRxDmaRegisters<HookedPlaces<'l, H>>,
    /// The first interrupt bank's words that the handler has.
    pub events: MacInterruptEventRegisters<HookedPlaces<'l, H>>,
}

/// Give `run` a run's [`MacParts`] over `log`.
pub fn with_mac_parts<'l, H: Hook, R>(log: &'l H, run: impl FnOnce(MacParts<'l, H>) -> R) -> R {
    run(MacParts {
        radio: clocks_and_phy(log),
        access: mac(log),
        walker: WifiRxDmaRegisters::<HookedPlaces<'l, H>>::hooked(log, Limits::round(DMA_MEMORY)),
        events: MacInterruptEventRegisters::<HookedPlaces<'l, H>>::hooked(log),
    })
}

/// `access` taken as the MAC of a run, whose timers may run too: nothing is written for it.
pub fn running<P: RadioPlaces>(access: OpenMac<P>) -> OpenMac<P> {
    access.modelled_run()
}

/// `access` taken as a MAC at its reset, which no block went through: nothing is written for it.
pub fn at_reset<P: RadioPlaces>(access: OpenMac<P>) -> ResetMac<P> {
    access.modelled(|mac| AtReset::of_modelled(mac.into_modelled()))
}

/// Wi-Fi off, its MAC's registers over `log`.
pub fn wifi_off<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> WifiOff<JournalPlaces<'_, A, M>> {
    let partitions = RadioHardware::compose(parts(log), DMA_MEMORY).split(reference(log));
    let (wifi, _walker) = WifiOff::from_partition(partitions.wifi);
    wifi
}
