//! TIMG0 T0 as a level task's alarm ([`LevelAlarm`]): the device, off, with the line of
//! its handler, which pends the task; and the same on, which the task's driver arms.
//! A delay is clamped into the alarm's range by
//! [`Target::after_start`], so an arm refuses nothing: a deadline past the
//! longest the alarm holds is asked again by the task's driver when the
//! alarm comes.

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{
    Alarm, AlarmInterrupt, AlarmOn, Group0, Target,
};
use oer_soc_espressif_family_interrupt_table::{Entry, Holds, Line, LineByte, Open};
use oer_soc_espressif_family_platform_executor::LevelAlarm;

/// TIMG0 T0, off, and the right to its handler, entry `E`'s.
pub struct Timg0LevelAlarm<E: Entry> {
    alarm: Alarm<Group0>,
    line: Line<E>,
}

impl<E: Entry<Part: Holds<AlarmInterrupt<Group0>>>> Timg0LevelAlarm<E> {
    /// The alarm over `alarm`, whose interrupt the handler of `line` holds.
    pub const fn new(alarm: Alarm<Group0>, line: Line<E>) -> Self {
        Self { alarm, line }
    }

    /// Switch the alarm on for as long as the guard lives: the timer, then its line.
    pub fn on<'d, const H: u8>(&'d mut self, hart: &'d OnHart<H>) -> Timg0LevelAlarmOn<'d, E, H>
    where
        E::Byte: LineByte<H>,
    {
        let alarm = self.alarm.on();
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
    alarm: AlarmOn<'d, Group0>,
}

impl<E: Entry, const H: u8> LevelAlarm for Timg0LevelAlarmOn<'_, E, H>
where
    E::Byte: LineByte<H>,
{
    fn arm_after(&mut self, delay: Duration) {
        self.alarm.start(Target::after_start(delay));
    }
    fn disarm(&mut self) {
        self.alarm.disarm();
    }
}
