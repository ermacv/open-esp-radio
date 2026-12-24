//! The sequences over recording fakes of the register traits, timed on
//! virtual time: each test checks which operations run in which order and
//! how a wait ends, never a word's address.

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;

mod flash;
mod mmu;
mod slow_clock;
mod soc_drivers;
mod wait;

/// Virtual time that moves `step` at every read, as a busy-polling boot
/// sees the hardware's clock move.
pub(crate) struct Ticking<'a> {
    pub(crate) clock: &'a VirtualClock,
    pub(crate) step: Duration,
}

impl<'a> Ticking<'a> {
    pub(crate) fn new(clock: &'a VirtualClock) -> Self {
        Self {
            clock,
            step: Duration::from_micros(1),
        }
    }
}

impl Clock<crate::wait::Boot> for Ticking<'_> {
    fn now(&self) -> crate::wait::BootInstant {
        let now = self
            .clock
            .advance(self.step)
            .expect("the test's virtual time does not overflow");
        crate::wait::BootInstant::from_micros(now.as_micros())
    }
}
