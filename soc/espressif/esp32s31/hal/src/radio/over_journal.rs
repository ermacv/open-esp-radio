//! The radio over a journal of register accesses, for the tests of this crate: `testing/radio` lends the same
//! to those above it, and is built over another copy of this one.

use core::mem::MaybeUninit;

use crate::peripherals::temperature_sensor::{self, SensorSupply, ShutSensor};
use crate::radio::{
    domain::{PhyHardware, PhyModule, WithCalibration},
    partitions::{ProtocolPartitions, RadioHardware, RadioParts, reference_over},
    phy::RadioPhyRegisters,
};
use oer_portable_machine_model::{Answers, InJournal, JournalLog, JournalPlaces};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{AnalogBusPeripherals, RadioPhyPeripherals, TemperatureSensorPeripherals},
};

use crate::radio::domain::RadioDomain;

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
    let (mut radio, partitions) = RadioHardware::compose(RadioParts::hooked(log), 0..0)
        .split(&mut place, reference_over(log));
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
    run(crate::radio::partitions::domain_over(log))
}

/// A journal of a test's length and after, for what is not read by its accesses.
pub(crate) fn kept_log()
-> &'static JournalLog<oer_soc_espressif_esp32s31_testing_models::facts::FromFacts> {
    std::boxed::Box::leak(std::boxed::Box::new(JournalLog::new(
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    )))
}
