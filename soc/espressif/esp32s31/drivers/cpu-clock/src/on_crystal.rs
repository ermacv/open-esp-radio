//! The harts on the crystal for as long as a guard lives.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_family_boot::wait::{BootDeadline, Tries};

use crate::{
    BusDividers, CpllDividers, CpuClockDevices, CpuClockFailure, CpuRoot, WAITS, bring_up,
    take_down,
};

/// How the harts come back from the crystal.
#[derive(Clone, Copy)]
pub struct Back {
    pub root: CpuRoot,
    pub dividers: BusDividers,
    pub pll: Option<CpllDividers>,
    pub tries: Tries,
}

/// The harts on the crystal, their PLL off; its end calibrates the PLL and puts them on it, by the bootstrap's own set-up.
#[must_use = "the harts are on the crystal for as long as its guard lives"]
pub struct OnCrystal<'a, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    /// What the level is made of, which a level inside it stands on too.
    pub devices: CpuClockDevices<'a, P, Q, R, S, T, U>,
    back: Back,
    clock: &'a K,
    stands: Stands,
}

/// The harts did not get to the crystal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotOn {
    pub why: CpuClockFailure,
    /// The way back, as [`OnCrystal::end`] answers it.
    pub back: Result<(), CpuClockFailure>,
}

/// Whether a level's end is still to be made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    Up,
    /// Its end was made, and answered.
    Ended,
}

impl<'a, K, P, Q, R, S, T, U> OnCrystal<'a, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    /// # Errors
    /// The harts did not get there, and were brought back, or were not.
    pub fn of(
        devices: CpuClockDevices<'a, P, Q, R, S, T, U>,
        back: Back,
        clock: &'a K,
    ) -> Result<Self, NotOn> {
        let mut level = Self {
            devices,
            back,
            clock,
            stands: Stands::Up,
        };
        let deadline = BootDeadline::start(clock, level.back.tries.each);
        match take_down(lent(&mut level.devices), WAITS, &deadline) {
            Ok(()) => Ok(level),
            Err(why) => Err(NotOn {
                why,
                back: level.end(),
            }),
        }
    }

    /// The PLL calibrated, and the harts on it.
    ///
    /// # Errors
    /// It did not come in any of the tries: the harts run from the crystal.
    pub fn end(mut self) -> Result<(), CpuClockFailure> {
        self.stands = Stands::Ended;
        self.up()
    }

    fn up(&mut self) -> Result<(), CpuClockFailure> {
        let Back {
            root,
            dividers,
            pll,
            tries,
        } = self.back;
        let devices = &mut self.devices;
        tries.until(self.clock, |deadline| {
            bring_up(lent(devices), root, dividers, pll, WAITS, deadline).map(|_| ())
        })
    }
}

/// `devices` for one call.
const fn lent<'b, P, Q, R, S, T, U>(
    devices: &'b mut CpuClockDevices<'_, P, Q, R, S, T, U>,
) -> CpuClockDevices<'b, P, Q, R, S, T, U>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    CpuClockDevices {
        clocks: devices.clocks,
        divider: devices.divider,
        gates: devices.gates,
        power: devices.power,
        active: devices.active,
        supply: devices.supply,
    }
}

impl<K, P, Q, R, S, T, U> Drop for OnCrystal<'_, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    /// The last resort, for a scope left without [`OnCrystal::end`]: the same, and nobody hears of it.
    fn drop(&mut self) {
        if self.stands == Stands::Up && self.up().is_ok() {
            self.stands = Stands::Ended;
        }
    }
}
