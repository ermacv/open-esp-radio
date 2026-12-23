//! TIMG0 T0 as a level task's alarm ([`LevelAlarm`]): the program part, T0's interrupt
//! bound to its handler, which pends the
//! task. A delay is clamped into the alarm's range by
//! [`AlarmDelay::clamped`], so an arm refuses nothing: a deadline past the
//! longest the alarm holds is asked again by the task's driver when the
//! alarm comes.

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    AlarmDelay, Timg0AlarmInterrupt, Timg0AlarmProgram,
};
use oer_soc_espressif_family_interrupt_table::{Entry, Holds, Line, LineByte};
use oer_soc_espressif_family_platform_executor::LevelAlarm;

/// TIMG0 T0's program part, its line open.
pub struct Timg0LevelAlarm(Timg0AlarmProgram);

impl Timg0LevelAlarm {
    /// The alarm over `program`, whose interrupt the handler of `line` holds: it opens
    /// the line for the program's life.
    pub fn new<E: Entry, const H: u8>(
        program: Timg0AlarmProgram,
        line: Line<E>,
        hart: &OnHart<H>,
    ) -> Self
    where
        E::Part: Holds<Timg0AlarmInterrupt>,
        E::Byte: LineByte<H>,
    {
        line.open_for_good(hart);
        Self(program)
    }
}

impl LevelAlarm for Timg0LevelAlarm {
    fn arm_after(&mut self, delay: Duration) {
        self.0.arm_after(AlarmDelay::clamped(delay));
    }
    fn disarm(&mut self) {
        self.0.disarm();
    }
}
