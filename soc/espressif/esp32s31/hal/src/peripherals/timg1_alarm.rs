//! TIMG1 T0 as a one-shot alarm, off and on ([`AlarmOn`]): the same operations as
//! [`timg0_alarm`](super::timg0_alarm) on timer group one's words. No product
//! timer uses it; a HIL image's PC sampler does. Nobody has T1.
//!
//! Runtime startup selects/enables XTAL for T0 through the watchdog's retained
//! clock/reset word (group one's watchdog is the system deadline's), and closes
//! T1's clock. Adopting these parts performs no hardware writes.
//!
//! SOURCE: ESP_IDF_4D59230D_S31_TIMER0_LL in the register model: the
//! ESP-IDF timer interface takes the group as a parameter, so the T0
//! sequences and fixed configurations are the same for both groups.

use super::timg0_alarm::{AlarmOn, InterruptRegisters, Observation, Program, acknowledge};
use oer_ip_espressif_timg_block::registers::{InterruptEvents, Outputs};
use oer_portable_machine_mmio::{At, InterruptSource, Placement};
use oer_soc_espressif_esp32s31_pac::{instances, ownership::TimerGroup1Peripherals};

/// Where timer group one lies.
pub type TimerPlacement = At<instances::Timg1>;

/// The alarm, off, and its interrupt's part, which is bound to the handler.
pub struct Timg1AlarmParts {
    pub program: Timg1AlarmProgram,
    pub interrupt: Timg1AlarmInterrupt,
}

impl Timg1AlarmParts {
    /// Adopt the root's parts without enabling, arming or acknowledging the timer.
    pub(crate) const fn new(parts: TimerGroup1Peripherals) -> Self {
        Self {
            program: Timg1AlarmProgram(Program {
                timer: parts.timg1_timer0,
                enable: parts.timg1_interrupt_enable,
                events: parts.timg1_interrupt_events,
            }),
            interrupt: Timg1AlarmInterrupt(parts.timg1_interrupt_events),
        }
    }
}

/// TIMG1 T0, off: its configuration, alarm and load words and the group's
/// whole interrupt-enable word.
#[must_use = "dropping the program part permanently loses its register authority"]
pub struct Timg1AlarmProgram<P: Placement = TimerPlacement>(Program<P>);

impl<P: Placement> Timg1AlarmProgram<P> {
    /// Switch the alarm on for as long as the guard lives, disarmed.
    pub fn on(&mut self) -> AlarmOn<'_, P> {
        AlarmOn::of(&mut self.0)
    }
}

/// The group's RAW, ST and CLR words, of which it strobes T0's CLR alone.
/// This affine owner stays in the handler for the image's lifetime; it cannot
/// program or enable.
#[must_use = "the interrupt table retains this owner for the image's lifetime"]
pub struct Timg1AlarmInterrupt<P: Placement = TimerPlacement>(InterruptEvents<P>);

impl InterruptSource for Timg1AlarmInterrupt {
    // SOURCE: generated TIMERGRP1_T0/source28 and ESP-IDF 4d80c1b2
    // interrupt facts in the register model.
    const SOURCE: oer_portable_machine_mmio::SourceNumber = <instances::Timg1 as Outputs>::T0;
}

impl<P: Placement> Timg1AlarmInterrupt<P> {
    /// Observe RAW, then ST, and acknowledge a sampled pending T0 through CLR.
    /// Neither ENA nor counter/alarm programming changes; this never rearms.
    /// A spurious entry with RAW zero issues no clear.
    pub fn acknowledge(&mut self) -> Observation {
        acknowledge(&mut self.0)
    }

    /// Read T0 RAW/ST, including pending hidden by masking.
    pub fn observe(&self) -> Observation {
        InterruptRegisters::observe(&self.0)
    }
}
