#![no_std]
#![forbid(unsafe_code)]

//! Espressif's temperature sensor as a device, off and on, with the moment from which it can be
//! read. It names no chip: what the sensor stands on is given as one
//! [`Supply`]. See the README.
//!
//! SOURCE(esp32s31): pinned IDF `phy_override.c::phy_set_tsens_power`,
//! `sar_tsens_ctrl.c`, `sar_periph_ctrl_common.c` and S31
//! `regi2c_ctrl_ll.h` (the power and reset edges), complete
//! `phy_tsens_read_init` (the readout path).

#[cfg(test)]
extern crate std;

use oer_ip_espressif_tsens_block::{
    BEHIND_A_RANGE, BEHIND_POWER_ON, PowerUp, RangeSince, Reader, Sensor, Supply,
};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Deadlines, DomainDuration, DomainInstant, Duration, Monotonic};

#[cfg(test)]
mod tests;

/// `length` on the clock of `D`: a microsecond is one everywhere.
const fn on_its_clock<D>(length: Duration) -> DomainDuration<D> {
    DomainDuration::from_micros(length.as_micros())
}

/// The sensor and what it stands on, which a power-on borrowed: the core of the two guards, whose
/// destructor is the switch-off.
struct Core<'s, S: Supply> {
    sensor: &'s mut Sensor<S::Place>,
    supply: &'s mut S,
}

impl<S: Supply> Core<'_, S> {
    /// The power-on's writes, the override's first acquire: the analog side on, its
    /// `settle` inside; then the sensor's clock, its reset pulsed, its power.
    fn power_on(&mut self, settle: impl FnOnce()) {
        self.supply.power_side_on(settle);
        self.supply.open_clock();
        self.supply.pulse_reset();
        self.sensor.power(PowerUp::Enabled);
    }

    /// The switch-off's writes: the sensor's power, its clock, the analog side's
    /// power, its reset held. The override's last release writes the
    /// first three; the reset held leaves the word as the power-on's first
    /// write begins from. Known values whatever the sensor's state: a
    /// second switch-off writes what the first did.
    fn switch_off(&mut self) {
        self.sensor.power(PowerUp::Disabled);
        self.supply.close_clock();
        self.supply.power_side_off();
    }
}

impl<S: Supply> Drop for Core<'_, S> {
    fn drop(&mut self) {
        self.switch_off();
    }
}

/// The sensor off, with what it stands on: what a program's one owner of it has.
pub struct TemperatureSensor<'d, S: Supply> {
    sensor: &'d mut Sensor<S::Place>,
    supply: &'d mut S,
}

impl<'d, S: Supply> TemperatureSensor<'d, S> {
    /// Take the sensor and switch it off: a program's reset leaves it as the last program had
    /// it, on among others, since its words lie in a domain which keeps them.
    ///
    /// Its clock is opened for that, and the switch-off shuts it: the sensor's own power is a word of
    /// its block, and a store there is lost behind a shut clock. So one state follows whatever was
    /// left, the sensor's power off among it.
    pub fn take(sensor: &'d mut Sensor<S::Place>, supply: &'d mut S) -> Self {
        supply.open_clock();
        drop(Core {
            sensor: &mut *sensor,
            supply: &mut *supply,
        });
        Self { sensor, supply }
    }

    /// The sensor and what it stands on for a power-on: the guard, before its first write.
    fn core(&mut self) -> Core<'_, S> {
        Core {
            sensor: self.sensor,
            supply: self.supply,
        }
    }

    /// Power it on, for a reading of its own. `settle` spends the chip's settle between the
    /// analog side's reset and its power.
    pub fn power_on<D: Deadlines>(
        &mut self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'_, S, D> {
        let mut core = self.core();
        core.power_on(settle);
        Powered::behind(core, clock)
    }

    /// Power it on for a registration of the PHY: the readout path first
    /// (complete `phy_tsens_read_init`'s four read-modify-writes: the
    /// register bank, the clock, the readout and the conversion), then the
    /// power-on of [`Self::power_on`].
    pub fn power_on_for_registration<D: Deadlines>(
        &mut self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'_, S, D> {
        let mut core = self.core();
        // REDUNDANT: the register bank's enable, and with it the readout's and
        // the conversion's below: three bits of LP_TSENS.CLK_CONF, which the
        // power-on's reset of the sensor clears. The word read 0 after six of
        // six registrations of ours and two of two of the vendor's, whose order
        // is this one, and the sensor was read in each
        // (esp32s31: HW_S31_TSENS_CLK_CONF_LOST_20261218). Not known: whether the reset
        // needs one of them set before it; they stay until a stand run.
        core.sensor.enable_register_bank();
        core.supply.open_clock();
        core.sensor.enable_readout();
        core.sensor.enable_conversion();
        core.power_on(settle);
        Powered::behind(core, clock)
    }

    /// What it stands on, for a diagnostic's reading.
    pub const fn supply(&self) -> &S {
        self.supply
    }
}

/// The sensor on, its time that of a clock of `D`. Letting it go switches it off.
#[must_use = "letting the powered sensor go switches it off"]
pub struct Powered<'s, S: Supply, D: Deadlines = Monotonic> {
    core: Core<'s, S>,
    range: RangeSince,
    /// From when it can be read.
    ready: DomainInstant<D>,
}

impl<S: Supply, D: Deadlines> Powered<'_, S, D> {
    /// The measurement's: the sensor's own word now, ready or not.
    pub fn measured_now(&self) -> u32 {
        self.core.sensor.measured()
    }

    /// The measurement's: left on, its clock shut or not.
    pub fn left(self, shut: bool) {
        let mut left = core::mem::ManuallyDrop::new(self);
        if shut {
            left.core.supply.close_clock();
        }
    }
}

/// The sensor switched off and kept for a later power-on: RF closed between a close and a wake.
#[must_use = "letting the sensor go writes its switch-off again"]
pub struct SwitchedOff<'s, S: Supply>(Core<'s, S>);

impl<'s, S: Supply> SwitchedOff<'s, S> {
    /// What it stands on, for a diagnostic's reading.
    pub const fn supply(&self) -> &S {
        self.0.supply
    }

    /// Power the sensor on again: [`TemperatureSensor::power_on`]'s writes.
    pub fn power_on<D: Deadlines>(
        self,
        settle: impl FnOnce(),
        clock: &(impl Clock<D> + ?Sized),
    ) -> Powered<'s, S, D> {
        let Self(mut core) = self;
        core.power_on(settle);
        Powered::behind(core, clock)
    }
}

impl<'s, S: Supply, D: Deadlines> Powered<'s, S, D> {
    /// The sensor of `core`, whose power-on has just been written.
    fn behind(core: Core<'s, S>, clock: &(impl Clock<D> + ?Sized)) -> Self {
        Self {
            core,
            range: RangeSince::Stands,
            ready: clock.now().saturating_add(on_its_clock(BEHIND_POWER_ON)),
        }
    }

    /// Switch the sensor off and keep it for a later power-on.
    pub fn switch_off(self) -> SwitchedOff<'s, S> {
        let Self { mut core, .. } = self;
        core.switch_off();
        SwitchedOff(core)
    }

    /// What it stands on, for a diagnostic's reading.
    pub const fn supply(&self) -> &S {
        self.core.supply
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
    ) -> Result<Settled<'a, 's, S, C, D>, E> {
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

impl<'s, S: Supply> Powered<'s, S> {
    /// The sensor once it can be read. It waits for what is left of its time, by `timer`, and
    /// not at all where that is over.
    pub async fn settled<'a, T: Timer>(&'a mut self, timer: &'a T) -> Settled<'a, 's, S, T> {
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
/// # use oer_ip_espressif_tsens_block::Supply;
/// # use oer_ip_espressif_tsens_driver::Powered;
/// # use oer_portable_time_contracts_clock::Timer;
/// async fn two<S: Supply>(sensor: &mut Powered<'_, S>, timer: &impl Timer) {
///     let first = sensor.settled(timer).await;
///     let second = sensor.settled(timer).await;
///     drop(first);
/// }
/// ```
///
/// ```compile_fail,E0382
/// # use oer_ip_espressif_tsens_block::Supply;
/// # use oer_ip_espressif_tsens_driver::Settled;
/// # use oer_portable_time_contracts_clock::Clock;
/// # fn operation<S: Supply, C: Clock>(_: Settled<'_, '_, S, C>) {}
/// fn twice<S: Supply, C: Clock>(sensor: Settled<'_, '_, S, C>) {
///     operation(sensor);
///     operation(sensor); // the first may have written the range
/// }
/// ```
#[must_use = "a settled sensor is read, or let go"]
pub struct Settled<'a, 's, S: Supply, C: Clock<D> + ?Sized, D: Deadlines = Monotonic> {
    powered: &'a mut Powered<'s, S, D>,
    clock: &'a C,
}

impl<S: Supply, C: Clock<D> + ?Sized, D: Deadlines> Settled<'_, '_, S, C, D> {
    /// The reader, for the readings of one operation.
    pub const fn reader(&mut self) -> Reader<'_, S::Place> {
        Reader::new(self.powered.core.sensor, &mut self.powered.range)
    }
}

impl<S: Supply, C: Clock<D> + ?Sized, D: Deadlines> Drop for Settled<'_, '_, S, C, D> {
    /// A range that the operation wrote has its wait from here.
    fn drop(&mut self) {
        match core::mem::replace(&mut self.powered.range, RangeSince::Stands) {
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
