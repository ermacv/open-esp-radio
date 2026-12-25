#![no_std]
#![forbid(unsafe_code)]

//! The temperature sensor with the moment from which it can be read. See the README.

#[cfg(test)]
extern crate std;

use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::{
        BEHIND_A_RANGE, BEHIND_POWER_ON, PoweredTemperature, RangeSince, SarSide,
        SwitchedOffTemperature, TemperatureDevice, TemperatureReader,
    },
    radio::phy::registers::{ChipPlacement, RadioPlacement},
};

#[cfg(test)]
mod tests;

/// The sensor on. Letting it go switches it off.
#[must_use = "letting the powered sensor go switches it off"]
pub struct Powered<'s, P: RadioPlacement = ChipPlacement> {
    sensor: PoweredTemperature<'s, P>,
    /// From when it can be read.
    ready: Instant,
}

/// The sensor switched off and kept for a later power-on.
#[must_use = "letting the sensor go writes its switch-off again"]
pub struct SwitchedOff<'s, P: RadioPlacement = ChipPlacement>(SwitchedOffTemperature<'s, P>);

/// The sensor off, with the analog side it stands on: what a program's one owner of it has.
pub struct TemperatureSensor<'d, P: RadioPlacement = ChipPlacement> {
    device: &'d mut TemperatureDevice<P>,
    side: &'d mut SarSide<P>,
}

impl<'d, P: RadioPlacement> TemperatureSensor<'d, P> {
    /// Take the sensor and switch it off: a program's reset leaves it as the last program had
    /// it, on among others.
    pub fn take(device: &'d mut TemperatureDevice<P>, side: &'d mut SarSide<P>) -> Self {
        device.switch_off(side);
        Self { device, side }
    }

    /// Power it on for a registration, by the HAL's `power_on_for_registration`.
    pub fn power_on_for_registration(
        &mut self,
        settle: impl FnOnce(),
        clock: &impl Clock,
    ) -> Powered<'_, P> {
        Powered::behind(
            self.device.power_on_for_registration(self.side, settle),
            clock,
        )
    }

    /// The analog side's power word while the sensor is off: a diagnostic's reading.
    pub fn observe_power_word(&self) -> u32 {
        self.side.observe_power_word()
    }
}

impl<P: RadioPlacement> SwitchedOff<'_, P> {
    /// The analog side's power word while the sensor is off: a diagnostic's reading.
    pub fn observe_power_word(&self) -> u32 {
        self.0.observe_power_word()
    }
}

impl<'s, P: RadioPlacement> SwitchedOff<'s, P> {
    /// Power the sensor on again.
    pub fn power_on(self, settle: impl FnOnce(), clock: &impl Clock) -> Powered<'s, P> {
        Powered::behind(self.0.power_on(settle), clock)
    }
}

impl<'s, P: RadioPlacement> Powered<'s, P> {
    /// `sensor`, whose power-on has just been written.
    fn behind(sensor: PoweredTemperature<'s, P>, clock: &impl Clock) -> Self {
        Self {
            sensor,
            ready: clock.now().saturating_add(BEHIND_POWER_ON),
        }
    }

    /// Switch the sensor off and keep it for a later power-on.
    pub fn switch_off(self) -> SwitchedOff<'s, P> {
        SwitchedOff(self.sensor.switch_off())
    }

    /// The analog side's power word: a diagnostic's reading.
    pub fn observe_power_word(&self) -> u32 {
        self.sensor.observe_power_word()
    }

    /// The sensor once it can be read. It waits for what is left of its time, by `timer`, and
    /// not at all where that is over.
    pub async fn settled<'a, T: Timer>(&'a mut self, timer: &'a T) -> Settled<'a, 's, P, T> {
        if timer.now() < self.ready {
            timer.wait_until(self.ready).await;
        }
        Settled {
            powered: self,
            clock: timer,
        }
    }
}

/// The sensor behind its wait, held alone: what an operation that reads it takes.
///
/// ```compile_fail,E0499
/// # use oer_portable_time_contracts_clock::Timer;
/// # use oer_soc_espressif_esp32s31_drivers_temperature_sensor::Powered;
/// async fn two(sensor: &mut Powered<'_>, timer: &impl Timer) {
///     let first = sensor.settled(timer).await;
///     let second = sensor.settled(timer).await;
///     drop(first);
/// }
/// ```
///
/// ```compile_fail,E0382
/// # use oer_portable_time_contracts_clock::Clock;
/// # use oer_soc_espressif_esp32s31_drivers_temperature_sensor::Settled;
/// # use oer_soc_espressif_esp32s31_hal::radio::phy::registers::ChipPlacement;
/// # fn operation<C: Clock>(_: Settled<'_, '_, ChipPlacement, C>) {}
/// fn twice<C: Clock>(sensor: Settled<'_, '_, ChipPlacement, C>) {
///     operation(sensor);
///     operation(sensor); // the first may have written the range
/// }
/// ```
#[must_use = "a settled sensor is read, or let go"]
pub struct Settled<'a, 's, P: RadioPlacement, C: Clock> {
    powered: &'a mut Powered<'s, P>,
    clock: &'a C,
}

impl<P: RadioPlacement, C: Clock> Settled<'_, '_, P, C> {
    /// The reader, for the readings of one operation.
    pub fn reader(&mut self) -> TemperatureReader<'_, P> {
        self.powered.sensor.reader()
    }
}

impl<P: RadioPlacement, C: Clock> Drop for Settled<'_, '_, P, C> {
    /// A range that the operation wrote has its wait from here.
    fn drop(&mut self) {
        match self.powered.sensor.range_since() {
            RangeSince::Stands => {}
            RangeSince::Written => {
                self.powered.ready = self.clock.now().saturating_add(BEHIND_A_RANGE);
            }
        }
    }
}
