//! What the chip says of its system timer: where it lies, how fast its counter steps, and the
//! word of its clocks. The timer is its unit's (`oer_ip_espressif_systimer_block`); when a
//! target is loaded is the executor's.

use oer_ip_espressif_systimer_block as unit;
use oer_ip_espressif_systimer_block::registers::clocks;
use oer_portable_machine_mmio::{At, Placement, StandsForGood, StandsOn};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::HpSysClkrstSystimer,
    instances,
    ownership::SystemTimerPeripherals,
};

pub use unit::Alarm;

/// Where the system timer lies.
pub type SystimerPlacement = At<instances::Systimer>;

/// The counter's steps in a microsecond: it runs at 16 MHz.
///
/// SOURCE: ESP-IDF 4d80c1b2 `esp_hw_support/port/esp32s31/systimer.c`
/// (`systimer_ticks_to_us`: `ticks / 16`).
const STEPS: u64 = 16;

/// The counter latch of unit zero, which every context reads.
pub type SystimerCounter = unit::Counter<SystimerPlacement, STEPS>;
/// The system timer as the root has it.
pub type SystemTimer = unit::SystemTimer<SystimerPlacement, STEPS>;
/// The system timer, started.
pub type Started = unit::Started<SystimerPlacement, STEPS>;
/// The enables of the comparators, as the start wrote them.
pub type Enables = unit::Enables<SystimerPlacement>;
/// Comparator 1's target.
pub type SystimerTarget1 = unit::Target1<SystimerPlacement>;
/// Comparator 0's interrupt.
pub type SystimerAlarm0 = unit::Interrupt0<SystimerPlacement>;
/// Comparator 1's interrupt.
pub type SystimerAlarm1 = unit::Interrupt1<SystimerPlacement>;
/// Comparator 2's interrupt.
pub type SystimerAlarm2 = unit::Interrupt2<SystimerPlacement>;

/// How the program found a gate that its bootstrap opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gate {
    Open,
    /// The bootstrap did not do what the program rests on: its start tells it.
    Shut,
}

/// The word of the system timer's clocks and its reset.
pub(crate) struct SystimerClock<P: Placement = At<instances::HpSysClkrst>>(HpSysClkrstSystimer<P>);

/// The system timer's clocks, open for the image's life: the word is held and has no operation. The timer is every
/// image's time and every context reads its counter, so no proof can be lent there. A sleep that shuts the
/// nodes of the clock tree would end this.
pub(crate) struct SystimerRunning<P: Placement = At<instances::HpSysClkrst>> {
    _word: HpSysClkrstSystimer<P>,
}

impl<P: Placement> StandsOn<clocks::Bus, SystimerRunning<P>> for SystimerPlacement {}
impl<P: Placement> StandsForGood<clocks::Bus, SystimerRunning<P>> for SystimerPlacement {}

impl<P: Placement> SystimerClock<P> {
    pub(crate) const fn new(word: HpSysClkrstSystimer<P>) -> Self {
        Self(word)
    }

    /// Open the system timer's clocks before the first read of its counter: the
    /// bus clock, a reset pulse, then the function clock. The source selector
    /// and the counter's own configuration stay as found (unit zero counts from
    /// reset).
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/mod.rs:77-85` (the
    /// S31 ROM leaves both gates closed) and ESP-IDF 4d80c1b2
    /// `components/esp_hal_systimer/esp32s31/include/hal/systimer_ll.h:24-89`
    /// (`systimer_ll_enable_bus_clock`, `systimer_ll_reset_register`,
    /// `systimer_ll_enable_clock`).
    pub(crate) fn open(mut self) -> SystimerRunning<P> {
        self.0.modify_systimer_ctrl0(|w| {
            w.set_reg_systimer_apb_clk_en(ClockGate::Enabled);
        });
        for reset in [Reset::Asserted, Reset::Released] {
            self.0.modify_systimer_ctrl0(|w| {
                w.set_reg_systimer_rst_en(reset);
            });
        }
        self.0.modify_systimer_ctrl0(|w| {
            w.set_reg_systimer_clk_en(ClockGate::Enabled);
        });
        SystimerRunning { _word: self.0 }
    }

    /// The clocks as the bootstrap handed them over, the timer counting: the word is read once and compared with
    /// what [`Self::open`] leaves. Equal, nothing is written; different, the timer is set up, and its count begins anew.
    pub(crate) fn taken(self) -> (SystimerRunning<P>, Gate) {
        let word = self.0.read_systimer_ctrl0();
        if word.reg_systimer_apb_clk_en() == ClockGate::Enabled
            && word.reg_systimer_clk_en() == ClockGate::Enabled
            && word.reg_systimer_rst_en() == Reset::Released
        {
            (SystimerRunning { _word: self.0 }, Gate::Open)
        } else {
            (self.open(), Gate::Shut)
        }
    }
}

/// The timer over the root's partition, its clocks open. This performs no MMIO.
pub(crate) fn system_timer(parts: SystemTimerPeripherals, clock: &SystimerRunning) -> SystemTimer {
    let SystemTimerPeripherals {
        systimer_group,
        systimer_target0,
        systimer_target1,
        systimer_target2,
        systimer_counter,
        systimer_interrupts,
    } = parts;
    SystemTimer::new(unit::Divisions {
        group: systimer_group.for_good(clock),
        target0: systimer_target0.for_good(clock),
        target1: systimer_target1.for_good(clock),
        target2: systimer_target2.for_good(clock),
        latch: systimer_counter.for_good(clock),
        events: systimer_interrupts,
    })
}

/// The bootstrap's unstarted timer clock and its timer.
#[must_use = "the bootstrap must open the timer before checking its latch"]
pub struct BootstrapTimer {
    clock: SystimerClock,
    timer: SystemTimerPeripherals,
}

impl BootstrapTimer {
    pub(crate) const fn new(clock: SystimerClock, timer: SystemTimerPeripherals) -> Self {
        Self { clock, timer }
    }

    /// Open the sourced timer gates and retire their owner, returning the latch.
    pub fn open_clock(self) -> SystimerCounter {
        system_timer(self.timer, &self.clock.open()).counter
    }
}

#[cfg(test)]
mod tests;
