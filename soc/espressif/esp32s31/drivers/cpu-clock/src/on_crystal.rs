//! The harts on the crystal for as long as a guard lives.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};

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
    /// The bound of one try, either way.
    pub budget: BootBudget,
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
    /// The harts did not get there; they are on their PLL.
    pub fn of(
        devices: CpuClockDevices<'a, P, Q, R, S, T, U>,
        back: Back,
        clock: &'a K,
    ) -> Result<Self, CpuClockFailure> {
        let mut level = Self {
            devices,
            back,
            clock,
        };
        let deadline = BootDeadline::start(clock, level.back.budget);
        take_down(lent(&mut level.devices), WAITS, &deadline)?;
        Ok(level)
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
    fn drop(&mut self) {
        let back = self.back;
        // Without its PLL the program is nothing that could go on: the watchdog, which nobody feeds, ends the wait.
        loop {
            let deadline = BootDeadline::start(self.clock, back.budget);
            let there = bring_up(
                lent(&mut self.devices),
                back.root,
                back.dividers,
                back.pll,
                WAITS,
                &deadline,
            );
            if there.is_ok() {
                return;
            }
        }
    }
}
