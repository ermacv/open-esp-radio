#![no_std]
#![forbid(unsafe_code)]

//! The BBPLL, 480 MHz, and the gate of its 160 MHz reference. The flash behind its tuning, the
//! USB console, the radio, the voltage's loop and the crypto blocks run from it, each by its share
//! ([`Shares`](oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Shares)).
//!
//! - [`take_down`]: it goes off. The tree's words are nobody's trunk by then, which every share is given
//!   back for ([`Trunk::rejoin`](oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Trunk::rejoin)).
//! - [`bring_up`]: it comes on, calibrated, at every start and behind a [`take_down`].

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Reference160Open};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, Plls};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait, Tries, WaitFailure};

#[cfg(test)]
mod tests;

/// The devices that switch the PLL.
pub struct Devices<'a, P: Placement, Q: Placement, R: Placement, S: Placement> {
    /// The keeper's words: the PLL's calibration and its reference's gate.
    pub clocks: &'a mut BootClocks<P>,
    /// The PLL's 480 MHz gate.
    pub gates: &'a mut PllGates<Q>,
    /// The PLL's immediate ties.
    pub power: &'a mut BootPower<R>,
    /// The PLL's power in the active state.
    pub active: &'a mut ActivePower<Plls, S>,
}

impl<P: Placement, Q: Placement, R: Placement, S: Placement> Devices<'_, P, Q, R, S> {
    /// The PLL's ties, its clock's gate and its power in the active state, to which a wake returns.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE.
    fn power_on(&mut self) {
        self.power.tie_baseband_pll();
        self.gates.open_bbpll_480m();
        self.active.keep_baseband_pll();
    }
}

/// The wait for the calibration's end. The vendor waits for it without a limit; the bound is that of the CPU
/// PLL's, which ends within 12 us (HW_S31_CPU_PLL_CALIBRATION_20261230). This one's came 11 us behind the
/// first tie, once (HW_S31_BBPLL_OFF_AND_BACK_20270101).
pub const CALIBRATION: BootWait = const {
    match BootWait::new("bbpll-calibration", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// Switch the PLL off: its ties low, its 480 MHz gate shut, its power out of the active state, so that a wake
/// leaves it off. Nobody runs from it: its shares came back for `clocks`, and with them the
/// 160 MHz reference's gate was shut.
///
/// SOURCE: ESP-IDF 4d59230d
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:169-175` (`clk_ll_bbpll_disable`).
pub fn take_down<P: Placement, Q: Placement, R: Placement, S: Placement>(
    devices: Devices<'_, P, Q, R, S>,
) {
    let Devices {
        clocks: _,
        gates,
        power,
        active,
    } = devices;
    power.untie_baseband_pll();
    gates.close_bbpll_480m();
    active.release_baseband_pll();
}

/// Bring the PLL on: its ties, its gate and its power in the active state, its calibration let run, awaited and
/// stopped, and last the gate of the 160 MHz reference, the proof by which the tree's shares are given out.
///
/// A start runs it, whatever it finds, and a program behind [`take_down`]. What a PLL was before is not asked:
///
/// - one that an earlier stage left running has ended its calibration, and the wait ends at its first look;
/// - one that is off, as a narrow reset in the middle of a take-down leaves it, calibrates
///   (HW_S31_BBPLL_FOUND_OFF_AT_A_START_20270101);
/// - one whose calibration was held stopped calibrates anew.
///
/// The vendor's clock tree switches it on without a calibration and notes that one is due; what restores
/// it behind a sleep runs one, and this is that order. The clock of the LP system's analog-I2C master,
/// which that code opens too, stands open from the reset on and nobody shuts it.
/// The PLL's analog block comes back from an off at the chip's own values: what a radio wrote there is not kept
/// (HW_S31_BBPLL_OWN_WORDS_20270101).
///
/// SOURCE: ESP_IDF_4D59230D_S31_BBPLL_CALIBRATION; HW_S31_BBPLL_OFF_AND_BACK_20270101;
/// HW_S31_BBPLL_AT_EVERY_START_20270101 (a start's, the PLL running);
/// HW_S31_BBPLL_HELD_20261225 (what a chip reads where no start holds it).
///
/// # Errors
/// The calibration did not end within [`CALIBRATION`] or `deadline`: the PLL is on and not calibrated, the
/// reference's gate shut, and nobody has a share.
pub fn bring_up<P, Q, R, S, C, D>(
    mut devices: Devices<'_, P, Q, R, S>,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<Reference160Open, WaitFailure>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    C: Clock<D> + ?Sized,
    D: Deadlines,
{
    devices.power_on();
    let clocks = devices.clocks;
    clocks.start_baseband_pll_calibration();
    deadline.poll(CALIBRATION, || {
        clocks.baseband_pll_calibrated().then_some(())
    })?;
    clocks.stop_baseband_pll_calibration();
    Ok(clocks.open_reference_160m())
}

/// [`bring_up`] as often as `tries` says, for a PLL that has to come back behind a sleep.
///
/// # Errors
/// As [`bring_up`], in none of them.
pub fn bring_back<P, Q, R, S, C>(
    devices: Devices<'_, P, Q, R, S>,
    tries: Tries,
    clock: &C,
) -> Result<Reference160Open, WaitFailure>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    C: Clock + ?Sized,
{
    let Devices {
        clocks,
        gates,
        power,
        active,
    } = devices;
    tries.until(clock, |deadline| {
        let devices = Devices {
            clocks: &mut *clocks,
            gates: &mut *gates,
            power: &mut *power,
            active: &mut *active,
        };
        bring_up(devices, deadline)
    })
}
