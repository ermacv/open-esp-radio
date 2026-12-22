//! TIMG0 T0 as a level task's alarm ([`LevelAlarm`]): the program part and
//! the proof that T0's interrupt is bound to its handler, which pends the
//! task. A delay is clamped into the alarm's range by
//! [`AlarmDelay::clamped`], so an arm refuses nothing: a deadline past the
//! longest the alarm holds is asked again by the task's driver when the
//! alarm comes.

use oer_portable_values_time::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    AlarmDelay, Timg0AlarmInterrupt, Timg0AlarmProgram,
};
use oer_soc_espressif_family_platform_executor::LevelAlarm;
use oer_soc_espressif_family_platform_interrupt_table::{Bound, Entry, Holds};

/// TIMG0 T0's program part with the proof that entry `E`, whose part holds
/// T0's interrupt, is bound.
pub struct Timg0LevelAlarm<E: Entry> {
    program: Timg0AlarmProgram,
    bound: Bound<E>,
}

impl<E: Entry> Timg0LevelAlarm<E>
where
    E::Part: Holds<Timg0AlarmInterrupt>,
{
    /// The alarm over `program`, its interrupt bound to `E`'s handler.
    pub const fn new(program: Timg0AlarmProgram, bound: Bound<E>) -> Self {
        Self { program, bound }
    }
}

impl<E: Entry> LevelAlarm for Timg0LevelAlarm<E>
where
    E::Part: Holds<Timg0AlarmInterrupt>,
{
    fn arm_after(&mut self, delay: Duration) {
        self.program
            .arm_after(AlarmDelay::clamped(delay), &self.bound);
    }
    fn disarm(&mut self) {
        self.program.disarm();
    }
}
