//! What this crate's own tests make of the radio's root over a journal: `testing/radio` lends the same
//! to those above it, and is built over another copy of this one.

use crate::peripherals::temperature_sensor::{self, SensorSupply, ShutSensor};
use crate::radio::{
    clocks::{RadioClocks, WithCalibration, every_clock_of_the_phy},
    hooked::{parts, reference},
    partitions::{RadioHardware, RadioPartitions},
    phy::{PhyHardware, PhyModule, RadioPhyRegisters},
};
use oer_portable_machine_model::{Answers, InJournal, JournalLog, JournalPlaces};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{AnalogBusPeripherals, RadioPhyPeripherals, TemperatureSensorPeripherals},
};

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
    let (phy, calibration) = every_clock_of_the_phy::<JournalPlaces<'_, A, M>, _>(&());
    run(
        PhyHardware::new(&mut registers, &mut bus, phy, calibration),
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

/// A journal of a test's length and after, for what is not read by its accesses.
pub(crate) fn kept_log()
-> &'static JournalLog<oer_soc_espressif_esp32s31_testing_models::facts::FromFacts> {
    std::boxed::Box::leak(std::boxed::Box::new(JournalLog::new(
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    )))
}

/// The radio's clocks over `log`, nothing held.
pub(crate) fn clocks<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> RadioClocks<JournalPlaces<'_, A, M>> {
    RadioClocks::new(parts(log).radio_clocks, reference(log))
}
