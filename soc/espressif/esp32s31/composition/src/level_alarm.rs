//! TIMG0 T0 as a level task's alarm ([`LevelAlarm`]): the device, off, with the line of
//! its handler, which pends the task; and the same on, which the task's driver arms.
//! A delay is clamped into the alarm's range by
//! [`AlarmDelay::clamped`], so an arm refuses nothing: a deadline past the
//! longest the alarm holds is asked again by the task's driver when the
//! alarm comes.

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    AlarmDelay, AlarmOn, TimerPlacement, Timg0AlarmInterrupt, Timg0AlarmProgram,
};
use oer_soc_espressif_family_interrupt_table::{Entry, Holds, Line, LineByte, Open};
use oer_soc_espressif_family_platform_executor::LevelAlarm;

/// TIMG0 T0, off, and the right to its handler, entry `E`'s.
pub struct Timg0LevelAlarm<E: Entry> {
    program: Timg0AlarmProgram,
    line: Line<E>,
}

impl<E: Entry<Part: Holds<Timg0AlarmInterrupt>>> Timg0LevelAlarm<E> {
    /// The alarm over `program`, whose interrupt the handler of `line` holds.
    pub const fn new(program: Timg0AlarmProgram, line: Line<E>) -> Self {
        Self { program, line }
    }

    /// Switch the alarm on for as long as the guard lives: the timer, then its line.
    pub fn on<'d, const H: u8>(&'d mut self, hart: &'d OnHart<H>) -> Timg0LevelAlarmOn<'d, E, H>
    where
        E::Byte: LineByte<H>,
    {
        let alarm = self.program.on();
        Timg0LevelAlarmOn {
            _line: self.line.open(hart),
            alarm,
        }
    }
}

/// The alarm, on. Its end closes the line, then switches the timer off, in the order of its
/// fields.
#[must_use = "the alarm is on for as long as its guard lives"]
pub struct Timg0LevelAlarmOn<'d, E: Entry, const H: u8>
where
    E::Byte: LineByte<H>,
{
    _line: Open<'d, E, H>,
    alarm: AlarmOn<'d, TimerPlacement>,
}

impl<E: Entry, const H: u8> LevelAlarm for Timg0LevelAlarmOn<'_, E, H>
where
    E::Byte: LineByte<H>,
{
    fn arm_after(&mut self, delay: Duration) {
        self.alarm.arm_after(AlarmDelay::clamped(delay));
    }
    fn disarm(&mut self) {
        self.alarm.disarm();
    }
}
