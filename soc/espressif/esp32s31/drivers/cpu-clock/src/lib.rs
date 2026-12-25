#![no_std]
#![forbid(unsafe_code)]

//! The CPU clock, brought once by the bootstrap to what its caller wants:
//! a root, the divider of every branch it feeds, and the CPU PLL's divider
//! pair when the root is that PLL. The caller gives each wanted value in
//! its block's own type; this driver looks none up.
//!
//! The PMU's active state comes first, whatever is found, as the vendor sets it before
//! it raises the clock: its system clock, control and bias (`ActivePower::set_state`),
//! then the output of the harts' regulator and of the LP system's
//! (`CoreSupply::supply_harts`, `CoreSupply::supply_lp_system`). At the reset's code
//! no vendor's program runs its harts at our rates.
//!
//! The clock's owner takes the clock as an earlier stage left it running
//! (the ROM, or the vendor's loader), and compares every word it owns with
//! what is wanted: the root, the dividers with no fractional part, and the
//! PLL's pair.
//!
//! - Equal: nothing of the clock is written ([`ClockStart::Kept`]).
//! - Different: the one set-up runs from its start, whatever was found
//!   ([`ClockStart::SetUp`]):
//!   1. the CPU to the chip's reset clock ([`RESET_ROOT`],
//!      [`RESET_DIVIDERS`]: the crystal undivided), applied with one
//!      update, so that no PLL feeds the CPU while it is set up;
//!   2. the PLL's pair written, the PLL powered (the PMU's immediate ties,
//!      its 300-MHz clock gate, then the PMU's active state), calibrated (a
//!      boot wait for its calibration's end, then the fixed settle its
//!      source states) and its calibration stopped;
//!   3. the wanted root and every divider staged and applied with one
//!      update (started once no update runs), waited for to complete, so
//!      no branch runs over its limit between two partial updates;
//!   4. the root and the dividers read back.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:93-99,175-195,422-478,599-605`
//! (CPLL enable, power, dividers, calibration and the bus update);
//! `components/esp_hw_support/port/esp32s31/rtc_clk.c:133-148,404-432`
//! (calibration start, completion, 10 µs settle, stop; prepare the PLL
//! when the CPU source changes, then switch the CPU configuration).

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, BusDividers, CpuRoot, RESET_DIVIDERS, RESET_ROOT,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CpllDivider, CpllDividers};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, Plls};
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline, BootWait, WaitFailure};

#[cfg(test)]
mod tests;

/// The devices the CPU clock's set-up writes, lent by the bootstrap.
pub struct CpuClockDevices<'a, P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement>
{
    /// The keeper's boot clock words: the root, the dividers, the update
    /// and the CPU PLL's calibration.
    pub clocks: &'a mut BootClocks<P>,
    /// The CPU PLL's divider pair.
    pub divider: &'a mut CpllDivider<Q>,
    /// The CPU PLL's 300-MHz clock gate.
    pub gates: &'a mut PllGates<R>,
    /// The CPU PLL's immediate power ties.
    pub power: &'a mut BootPower<S>,
    /// The PMU's active state: its three words and the CPU PLL's power.
    pub active: &'a mut ActivePower<Plls, T>,
    /// The regulators of the harts' domain and of the LP system.
    pub supply: &'a mut CoreSupply<T>,
}

/// The named waits of the set-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockWaits {
    /// The PLL calibration's end.
    pub calibration: BootWait,
    /// The fixed settle after the calibration ended, before it is stopped.
    pub calibration_settle: BootWait,
    /// The clock update's completion.
    pub update: BootWait,
}

/// What the clock's owner found and did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockStart {
    /// Every word was the wanted one: nothing of the clock was written.
    Kept,
    /// A word differed: the one set-up ran from the reset clock.
    SetUp,
}

impl ClockStart {
    /// The word of the boot line.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::SetUp => "set-up",
        }
    }
}

/// Why the CPU clock did not reach what was wanted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuClockFailure {
    /// A named wait of the set-up passed its bound or the boot deadline.
    Wait(WaitFailure),
    /// The root or the dividers read back otherwise after the update.
    Readback,
}

impl From<WaitFailure> for CpuClockFailure {
    fn from(failure: WaitFailure) -> Self {
        Self::Wait(failure)
    }
}

/// Bring the CPU clock to `root` and `dividers`, with the CPU PLL at `pll`
/// when the root needs it, under `deadline`, the PMU's active state first: nothing of
/// the clock written when every word is the wanted one, else the one set-up from
/// the reset clock.
///
/// # Errors
/// [`CpuClockFailure::Wait`] when an update or the calibration does not end
/// within its wait; [`CpuClockFailure::Readback`] when the root or the
/// dividers read back otherwise after the last update.
pub fn bring_up<P, Q, R, S, T, C>(
    devices: CpuClockDevices<'_, P, Q, R, S, T>,
    root: CpuRoot,
    dividers: BusDividers,
    pll: Option<CpllDividers>,
    waits: ClockWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<ClockStart, CpuClockFailure>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    C: Clock<Boot> + ?Sized,
{
    let CpuClockDevices {
        clocks,
        divider,
        gates,
        power,
        active,
        supply,
    } = devices;
    active.set_state();
    supply.supply_harts();
    supply.supply_lp_system();
    let wanted = clocks.root() == root
        && clocks.dividers() == Some(dividers)
        && pll.is_none_or(|pair| divider.dividers() == pair);
    if wanted {
        return Ok(ClockStart::Kept);
    }
    apply(clocks, RESET_ROOT, RESET_DIVIDERS, waits, deadline)?;
    if let Some(pair) = pll {
        divider.set_dividers(pair);
        power.tie_cpu_pll();
        gates.open_cpll_300m();
        active.keep_cpu_pll();
        clocks.start_cpll_calibration();
        deadline.poll(waits.calibration, || clocks.cpll_calibrated().then_some(()))?;
        deadline.hold(waits.calibration_settle)?;
        clocks.stop_cpll_calibration();
    }
    apply(clocks, root, dividers, waits, deadline)?;
    if clocks.root() != root || clocks.dividers() != Some(dividers) {
        return Err(CpuClockFailure::Readback);
    }
    Ok(ClockStart::SetUp)
}

/// Stage `root` and `dividers` and apply them with one update, waited for.
fn apply<P: Placement, C: Clock<Boot> + ?Sized>(
    clocks: &mut BootClocks<P>,
    root: CpuRoot,
    dividers: BusDividers,
    waits: ClockWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), WaitFailure> {
    clocks.stage(root, dividers);
    deadline.poll(waits.update, || clocks.start_update().ok())?;
    deadline.poll(waits.update, || (!clocks.update_pending()).then_some(()))?;
    Ok(())
}
