#![no_std]
#![forbid(unsafe_code)]

//! The automatic voltage: the voltage monitor's loop drives the regulators of the harts'
//! domain and of the LP system, so that a slow die, a warm one and a cold one get the
//! voltage they need, and no more.
//!
//! [`start`] gives the loop the drive and lets it run, and its guard,
//! [`AutomaticVoltage`], is the loop running: its destructor gives the drive back to the
//! PMU's register at its known code and stops the loop. A start that fails half way ends
//! the same way. A program that hands the chip to the next one ends the guard by
//! [`AutomaticVoltage::hand_off`], which leaves the loop running.
//!
//! The loop's clocks come from the BBPLL, which stays on while it runs. The flash, the
//! console and the radio run from it too, so the bootstrap holds it on every chip, whether
//! the loop starts or not ([`hold_baseband_pll`]), and [`start`] asks for the loop's
//! share of it.
//!
//! **While the harts run from a PLL.** The vendor stops the loop when the CPU goes to the
//! crystal, as it does before a sleep, and starts it after. No code here changes the CPU's clock
//! behind the bootstrap; the light sleep does not take the loop down yet, and keeps the
//! PLLs and every domain on.
//!
//! **It holds the count at rest.** Under a load of both harts the count dips below the lower
//! limit, a third of the time and more, and the codes stay: the dips do not pass the loop's
//! filters. The vendor's program dips too.
//!
//! SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP; HW_S31_VOLTAGE_MONITOR_20261224 (what the count
//! and the codes read on three boards); HW_S31_VOLTAGE_LOOP_UNDER_LOAD_20261224.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block as clkrst;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, Share, Shares, Trunk, VoltageMonitorClock, holder, node,
};
use oer_soc_espressif_esp32s31_ip_pmu_block as pmu;
use oer_soc_espressif_esp32s31_ip_pmu_block::{
    ActivePower, BootPower, CoreSupply, Drive, LoopCodes, Plls,
};
use oer_soc_espressif_esp32s31_ip_pvt_block as pvt;
use oer_soc_espressif_esp32s31_ip_pvt_block::VoltageMonitor;
pub use oer_soc_espressif_esp32s31_ip_pvt_block::{DelayCells, LoopDistance};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait, WaitFailure};

#[cfg(test)]
mod tests;

/// Hold the BBPLL on: its ties, its clock's gate, its power in the active state, to
/// which a wake returns, and the gate of its 160 MHz reference. An earlier stage left it running, and the flash's and the console's
/// clocks come from it too, so it is opened and never taken down. From here on it has
/// holders: each has its share, and `clocks` is the tree's trunk.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE; HW_S31_BBPLL_HELD_20261225 (what a chip reads
/// without it).
pub fn hold_baseband_pll<P, Q, R, S>(
    mut clocks: BootClocks<S>,
    power: &mut BootPower<P>,
    gates: &mut PllGates<Q>,
    active: &mut ActivePower<Plls, R>,
) -> (Trunk<S>, Shares)
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
{
    power.tie_baseband_pll();
    gates.open_bbpll_480m();
    active.keep_baseband_pll();
    let last = clocks.open_reference_160m();
    clocks.share_out(last)
}

/// The devices the loop works through, lent as long as it runs.
pub struct Devices<
    'a,
    P: Placement = pmu::Placed,
    Q: Placement = pvt::Placed,
    R: Placement = clkrst::Placed,
> {
    /// The regulators that the loop drives.
    pub supply: &'a mut CoreSupply<P>,
    /// The monitor, its loop and its charge pump.
    pub monitor: &'a mut VoltageMonitor<Q>,
    /// The monitor's clocks.
    pub clock: &'a mut VoltageMonitorClock<R>,
}

/// The settles of the start, each the vendor's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Waits {
    /// Behind the monitor's clock, behind the loop's set-up and behind the pump's.
    pub settle: BootWait,
    /// Behind the loop's start, before its pump.
    pub loop_start: BootWait,
    /// Behind the whole start. The loop still moves its codes then: it comes to rest later.
    pub started: BootWait,
}

/// The settles of the loop's start.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP: 10 µs behind the clocks, the loop's set-up and the
/// pump's, 30 µs behind the loop's timer, and 1 ms behind all of it.
pub const WAITS: Waits = Waits {
    settle: const {
        match BootWait::new("voltage-settle", Duration::from_micros(10)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    loop_start: const {
        match BootWait::new("voltage-loop", Duration::from_micros(30)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    started: const {
        match BootWait::new("voltage-started", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

/// What the loop has now, for a diagnostic record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    /// The codes that drive the two regulators.
    pub codes: LoopCodes,
    /// The delay cells that the monitor counted last.
    pub count: DelayCells,
}

/// The loop running, and the two regulators following it.
///
/// Its destructor is the stop, in this order: the register drives the regulators again, at
/// its known code; the charge pump and the loop stop; the clocks close. It leaves one bit,
/// the enable of monitor 0 ([`VoltageMonitor::open`]). It has no wait.
///
/// **A departure.** The vendor's stop leaves the regulators at the loop's last code. Ours
/// gives them back before the loop stops, so that nothing runs at a code that no one moves.
///
/// [`Self::hand_off`] is the other end: the loop runs on for the next program.
#[must_use = "letting it go stops the loop"]
pub struct AutomaticVoltage<
    'a,
    P: Placement = pmu::Placed,
    Q: Placement = pvt::Placed,
    R: Placement = clkrst::Placed,
> {
    devices: Devices<'a, P, Q, R>,
    end: End,
}

/// What the guard's end does with the loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    /// Stops it.
    Stops,
    /// Leaves it to the next program.
    LeavesItRunning,
}

impl<P: Placement, Q: Placement, R: Placement> AutomaticVoltage<'_, P, Q, R> {
    /// Hand the loop to the next program: it runs on, and the regulators follow it. Writes
    /// nothing. The last step of a program that jumps to another and never comes back.
    pub fn hand_off(mut self) {
        self.end = End::LeavesItRunning;
    }

    /// The loop that another image of this start left running for this one, and `runs_from`, the
    /// share that it runs from: its guard, whose end is the stop. Writes nothing.
    ///
    /// None where the register drives, on a chip without the loop's calibration.
    pub fn handed_over<'a>(
        devices: Devices<'a, P, Q, R>,
        _runs_from: &'a mut Share<node::Reference160, holder::Voltage>,
    ) -> Option<AutomaticVoltage<'a, P, Q, R>> {
        match devices.supply.driven_by() {
            Drive::Register => None,
            Drive::Loop => Some(AutomaticVoltage {
                devices,
                end: End::Stops,
            }),
        }
    }

    /// The codes and the count now. Writes nothing.
    pub fn read(&self) -> Reading {
        Reading {
            codes: self.devices.supply.loop_codes(),
            count: self.devices.monitor.count(),
        }
    }
}

impl<P: Placement, Q: Placement, R: Placement> Drop for AutomaticVoltage<'_, P, Q, R> {
    fn drop(&mut self) {
        match self.end {
            End::Stops => {}
            End::LeavesItRunning => return,
        }
        let Devices {
            supply,
            monitor,
            clock,
        } = &mut self.devices;
        supply.supply_harts();
        monitor.stop_pump();
        monitor.stop_loop();
        monitor.close();
        clock.close();
    }
}

/// Give the regulators to the loop and let it run, the LP system's code kept at `distance`
/// from the harts'. The register drives them at its known code before the call
/// ([`CoreSupply::supply_harts`]), and the loop starts from that code.
///
/// # Errors
///
/// [`WaitFailure`] where a settle would end past the boot's deadline: the loop is stopped
/// and the register drives again.
pub fn start<'a, P, Q, R, C, D>(
    devices: Devices<'a, P, Q, R>,
    _runs_from: &'a mut Share<node::Reference160, holder::Voltage>,
    distance: LoopDistance,
    waits: Waits,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<AutomaticVoltage<'a, P, Q, R>, WaitFailure>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    C: Clock<D> + ?Sized,
    D: Deadlines,
{
    // The guard first: every way out below is its stop.
    let mut running = AutomaticVoltage {
        devices,
        end: End::Stops,
    };
    let Devices {
        supply,
        monitor,
        clock,
    } = &mut running.devices;
    supply.hand_to_loop();
    clock.open();
    monitor.open();
    deadline.hold(waits.settle)?;
    monitor.set_up_loop(distance);
    deadline.hold(waits.settle)?;
    monitor.start_loop();
    deadline.hold(waits.loop_start)?;
    monitor.set_up_pump();
    deadline.hold(waits.settle)?;
    monitor.start_pump();
    deadline.hold(waits.started)?;
    Ok(running)
}
