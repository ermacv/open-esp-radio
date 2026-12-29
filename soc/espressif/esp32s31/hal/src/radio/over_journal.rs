//! The radio over a journal of register accesses, for the tests of this crate: `testing/radio` lends the same
//! to those above it, and is built over another copy of this one.

use core::mem::MaybeUninit;

use crate::peripherals::temperature_sensor::{self, SensorSupply, ShutSensor};
use crate::radio::{
    domain::{PhyHardware, PhyModule, WithCalibration},
    partitions::{ProtocolPartitions, RadioHardware, RadioParts},
    phy::RadioPhyRegisters,
};
use oer_portable_machine_model::{Answers, InJournal, JournalLog, JournalPlaces};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{
        AnalogBusPeripherals, BootPeripherals, CoexistencePeripherals, MacLocalTimePeripherals,
        RadioPhyPeripherals, SharedRadioPeripherals, TemperatureSensorPeripherals,
        WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
    },
};

use crate::radio::domain::{RadioDomain, Reference};
use crate::radio::ieee80211::{
    client::{OpenMac, ResetMac, WifiOff},
    registers::{RadioAccess, WifiRxDmaRegisters},
};
use crate::radio::modem::SharedRadioRegisters;
use crate::radio::places::RadioPlaces;
use oer_ip_espressif_wifi_mac_block::{AtReset, Mac, Open, receive::Limits};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;

/// Lend `run` the PHY's registers over `log`, every clock of theirs taken as open: whether a gate stood open in
/// a run is the journal's model to say.
pub(crate) fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlaces<'_, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |mut hardware, _sensor, _supply| run(&mut hardware))
}

/// The PHY's registers, the temperature sensor and what it stands on, over
/// `log`, lent to `run`: what a run over a sensor that its driver powers has.
pub(crate) fn with_hardware_and_sensor<'l, A: Answers, M: Copy, R>(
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
pub(crate) fn with_phy_module<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(
        PhyModule<'_, JournalPlaces<'l, A, M>>,
        (
            ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
            SensorSupply<JournalPlaces<'l, A, M>>,
        ),
    ) -> R,
) -> R {
    let mut place = MaybeUninit::uninit();
    let (mut radio, partitions) =
        RadioHardware::compose(parts(log), 0..0).split(&mut place, reference(log));
    let ProtocolPartitions {
        phy: mut right,
        mut analog,
        sensor,
        sensor_supply,
        ..
    } = partitions;
    run(
        radio.phy_module(&mut right, &mut analog),
        (sensor, sensor_supply),
    )
}

/// The radio's domain over `log`, its modem clocks free: what a
/// test of its operations on another part of the same journal runs on.
pub(crate) fn with_domain<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(RadioDomain<JournalPlaces<'l, A, M>>) -> R,
) -> R {
    run(domain(log))
}

/// A journal of a test's length and after, for what is not read by its accesses.
pub(crate) fn kept_log()
-> &'static JournalLog<oer_soc_espressif_esp32s31_testing_models::facts::FromFacts> {
    std::boxed::Box::leak(std::boxed::Box::new(JournalLog::new(
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    )))
}

/// The DMA memory of the image that a journal's run stands for.
pub(crate) const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The radio's partitions over the memories of `log`.
pub(crate) fn parts<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> RadioParts<JournalPlaces<'_, A, M>> {
    RadioParts {
        wifi_mac: WifiMacPeripherals::hooked(log),
        wifi_rx_dma: WifiRxDmaPeripherals::hooked(log),
        wifi_interrupts: WifiInterruptPeripherals::hooked(log),
        mac_local_time: MacLocalTimePeripherals::hooked(log),
        radio_phy: RadioPhyPeripherals::hooked(log),
        coexistence: CoexistencePeripherals::hooked(log),
        shared_radio: SharedRadioPeripherals::hooked(log),
        analog_bus: AnalogBusPeripherals::hooked(log),
        temperature_sensor: TemperatureSensorPeripherals::hooked(log),
    }
}

/// The radio's share of a clock tree over the memories of `log`. No access.
pub(crate) fn reference<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> Reference {
    let boot = BootPeripherals::hooked(log);
    let (_trunk, shares) = BootClocks::new(boot.hp_sys_clkrst_boot_clock).share_out();
    shares.radio
}

/// The radio's domain over `log`, its modem clocks free.
pub(crate) fn domain<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> RadioDomain<JournalPlaces<'_, A, M>> {
    let RadioParts {
        radio_phy,
        coexistence,
        shared_radio,
        ..
    } = parts(log);
    let phy = RadioPhyRegisters::new(radio_phy);
    RadioDomain::new(
        SharedRadioRegisters::new(phy, coexistence, shared_radio),
        reference(log),
    )
}

/// The Wi-Fi MAC's registers over `log`, the MAC taken as open.
fn mac<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> OpenMac<JournalPlaces<'_, A, M>> {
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
pub(crate) fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut OpenMac<JournalPlaces<'l, A, M>>) -> R,
) -> R {
    run(&mut mac(log))
}

/// What a run of the MAC holds and its stop needs, all over one journal: the
/// radio's domain, the MAC's registers taken as clocked and the
/// receive walker's registers.
pub(crate) struct MacParts<'l, A: Answers, M: Copy> {
    /// The radio's domain, which resets the MAC's block.
    pub(crate) radio: RadioDomain<JournalPlaces<'l, A, M>>,
    /// The MAC's registers.
    pub(crate) access: OpenMac<JournalPlaces<'l, A, M>>,
    /// The walker's registers.
    pub(crate) walker: WifiRxDmaRegisters<JournalPlaces<'l, A, M>>,
}

/// Give `run` a run's [`MacParts`] over `log`.
pub(crate) fn with_mac_parts<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(MacParts<'l, A, M>) -> R,
) -> R {
    run(MacParts {
        radio: domain(log),
        access: mac(log),
        walker: WifiRxDmaRegisters::<JournalPlaces<'l, A, M>>::hooked(
            log,
            Limits::round(DMA_MEMORY),
        ),
    })
}

/// `access` taken as the MAC of a run, whose timers may run too: nothing is written for it.
pub(crate) fn running<P: RadioPlaces>(access: OpenMac<P>) -> OpenMac<P> {
    access.modelled_run()
}

/// `access` taken as a MAC at its reset, which no block went through: nothing is written for it.
pub(crate) fn at_reset<P: RadioPlaces>(access: OpenMac<P>) -> ResetMac<P> {
    access.modelled(|mac| AtReset::of_modelled(mac.into_modelled()))
}

/// Wi-Fi off, its MAC's registers over `log`.
pub(crate) fn wifi_off<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> WifiOff<JournalPlaces<'_, A, M>> {
    let mut place = MaybeUninit::uninit();
    let (_domain, partitions) =
        RadioHardware::compose(parts(log), DMA_MEMORY).split(&mut place, reference(log));
    let (wifi, _walker) = WifiOff::from_partition(partitions.wifi);
    wifi
}
