#![no_std]
#![forbid(unsafe_code)]

//! The temperature sensor with the moment from which it can be read. See the README.

#[cfg(test)]
extern crate std;

use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Deadlines, DomainDuration, DomainInstant, Duration, Monotonic};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::{
        BEHIND_A_RANGE, BEHIND_POWER_ON, PoweredTemperature, RangeSince, SarSide,
        SwitchedOffTemperature, TemperatureDevice, TemperatureReader,
    },
    radio::phy::registers::{ChipPlacement, RadioPlacement},
};

#[cfg(test)]
mod tests;

/// The sensor on, its time that of a clock of `D`. Letting it go switches it off.
#[must_use = "letting the powered sensor go switches it off"]
pub struct Powered<'s, P: RadioPlacement = ChipPlacement, D: Deadlines = Monotonic> {
    sensor: PoweredTemperature<'s, P>,
    /// From when it can be read.
    ready: DomainInstant<D>,
}

/// The sensor switched off and kept for a later power-on.
#[must_use = "letting the sensor go writes its switch-off again"]
pub struct SwitchedOff<'s, P: RadioPlacement = ChipPlacement>(SwitchedOffTemperature<'s, P>);

/// `length` on the clock of `D`: a microsecond is one everywhere.
const fn on_its_clock<D>(length: Duration) -> DomainDuration<D> {
    DomainDuration::from_micros(length.as_micros())
}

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

    /// Power it on, by the HAL's `power_on`: for a reading of its own.
    pub fn power_on<D: Deadlines>(
        &mut self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'_, P, D> {
        Powered::behind(self.device.power_on(self.side, settle), clock)
    }

    /// Power it on for a registration, by the HAL's `power_on_for_registration`.
    pub fn power_on_for_registration<D: Deadlines>(
        &mut self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'_, P, D> {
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
    pub fn power_on<D: Deadlines>(
        self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'s, P, D> {
        Powered::behind(self.0.power_on(settle), clock)
    }
}

impl<'s, P: RadioPlacement, D: Deadlines> Powered<'s, P, D> {
    /// `sensor`, whose power-on has just been written.
    fn behind(sensor: PoweredTemperature<'s, P>, clock: &(impl Clock<D> + ?Sized)) -> Self {
        Self {
            sensor,
            ready: clock.now().saturating_add(on_its_clock(BEHIND_POWER_ON)),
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

    /// The sensor once it can be read, where no executor runs: `hold` spends what is
    /// left of its time, and is not called where that is over.
    ///
    /// # Errors
    ///
    /// `hold`'s: the time was not spent, and the sensor stays as it was.
    pub fn settled_by<'a, C: Clock<D> + ?Sized, E>(
        &'a mut self,
        clock: &'a C,
        hold: impl FnOnce(Duration) -> Result<(), E>,
    ) -> Result<Settled<'a, 's, P, C, D>, E> {
        let left = self.ready.saturating_duration_since(clock.now());
        if !left.is_zero() {
            hold(Duration::from_micros(left.as_micros()))?;
        }
        Ok(Settled {
            powered: self,
            clock,
        })
    }
}

impl<'s, P: RadioPlacement> Powered<'s, P> {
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
pub struct Settled<'a, 's, P: RadioPlacement, C: Clock<D> + ?Sized, D: Deadlines = Monotonic> {
    powered: &'a mut Powered<'s, P, D>,
    clock: &'a C,
}

impl<P: RadioPlacement, C: Clock<D> + ?Sized, D: Deadlines> Settled<'_, '_, P, C, D> {
    /// The reader, for the readings of one operation.
    pub fn reader(&mut self) -> TemperatureReader<'_, P> {
        self.powered.sensor.reader()
    }
}

impl<P: RadioPlacement, C: Clock<D> + ?Sized, D: Deadlines> Drop for Settled<'_, '_, P, C, D> {
    /// A range that the operation wrote has its wait from here.
    fn drop(&mut self) {
        match self.powered.sensor.range_since() {
            RangeSince::Stands => {}
            RangeSince::Written => {
                self.powered.ready = self
                    .clock
                    .now()
                    .saturating_add(on_its_clock(BEHIND_A_RANGE));
            }
        }
    }
}
