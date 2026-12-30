//! The PHY over a hook, for the tests of this package and of those above it: the root's partitions over the same
//! ([`oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked`]), and of it the PHY's own values, put together by their constructors.
//! This is their one maker.

use oer_ip_espressif_tsens_block::RangeSince;
use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{
    WithCalibration, every_clock_of_the_phy, hooked::clocks,
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::{self, Reader, Sensor, SensorSupply, ShutSensor},
    system::radio_parts::hooked::parts,
};

use crate::registers::{PhyHardware, PhyModule, PhyPartition, PhyRegisters, SensedHardware};

/// Where the sensor lies over a hook.
type SensorPlace<'l, H> = <HookedPlaces<'l, H> as oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorPlaces>::Sensor;

/// The PHY's registers over `log`.
pub fn registers<H: Hook>(log: &H) -> PhyRegisters<HookedPlaces<'_, H>> {
    let parts = parts(log);
    PhyRegisters::new(PhyPartition {
        registers: parts.radio_phy,
        analog_bus: parts.analog_bus,
        coexistence: parts.coexistence,
        shared_radio: parts.shared_radio,
    })
}

/// Lend `run` the PHY's registers over `log`, every clock of theirs taken as open: whether a gate stood open in
/// a run is the journal's model to say.
pub fn with_hardware<H: Hook, R>(
    log: &H,
    run: impl FnOnce(&mut PhyHardware<'_, HookedPlaces<'_, H>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |mut hardware, _sensor, _supply| run(&mut hardware))
}

/// [`with_hardware`], with the temperature sensor's reader beside the
/// registers, the sensor taken as powered: its
/// power is its owner's, not the procedure's under test.
pub fn with_sensed_hardware<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(&mut SensedHardware<'_, HookedPlaces<'l, H>, WithCalibration>) -> R,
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
pub fn with_hardware_and_sensor<'l, H: Hook, R>(
    log: &'l H,
    run: impl for<'h> FnOnce(
        PhyHardware<'h, HookedPlaces<'l, H>, WithCalibration>,
        &'h mut ShutSensor<SensorPlace<'l, H>>,
        &'h mut SensorSupply<HookedPlaces<'l, H>>,
    ) -> R,
) -> R {
    let (mut sensor, mut sensor_supply) = temperature_sensor::parts(parts(log).temperature_sensor);
    let mut registers = registers(log);
    let (registers, bus) = registers.lent();
    let (phy, calibration) = every_clock_of_the_phy::<HookedPlaces<'_, H>, _>(&());
    run(
        PhyHardware::new(registers, bus, phy, calibration),
        &mut sensor,
        &mut sensor_supply,
    )
}

/// The PHY's module, the temperature sensor and what it stands on, given to `run`: of a radio that is
/// split over `log`, its modem clocks free. What a test of the module's frames, and of the operations of the
/// PHY's owner over them, runs on.
pub fn with_phy_module<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(
        PhyModule<'_, HookedPlaces<'l, H>>,
        (
            ShutSensor<SensorPlace<'l, H>>,
            SensorSupply<HookedPlaces<'l, H>>,
        ),
    ) -> R,
) -> R {
    run(
        PhyModule::over(&mut clocks(log), &mut registers(log)),
        temperature_sensor::parts(parts(log).temperature_sensor),
    )
}
