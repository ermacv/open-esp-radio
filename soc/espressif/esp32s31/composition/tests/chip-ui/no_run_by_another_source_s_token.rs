#![no_std]
use oer_soc_espressif_esp32s31_composition::start::{Alarm0, Hart0, Own, Wake0};
use oer_soc_espressif_esp32s31_hal::{peripherals::{system_timer::SystimerAlarm0, usb_serial_jtag::ConsoleInterrupt}, system::root::Hardware};
use oer_soc_espressif_esp32s31_platform::LineEnable;
use oer_soc_espressif_family_interrupt_table::{Entry, Table};

/// The executor's own line is bound by its own row of the table, and by no other's.
pub fn run<T: Table, A, W, C>(
    hart: Hart0<T>,
    chip: Hardware,
    own: Own<'_, A>,
    wake: W,
    console: C,
) -> !
where
    A: Entry<Table = T, Part = Alarm0<SystimerAlarm0>, Byte = LineEnable<0>>,
    W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
    C: Entry<Table = T, Part = ConsoleInterrupt, Byte = LineEnable<0>>,
{
    let lines = chip.software_interrupts;
    #[cfg(not(ui_reject))]
    let (token, _console) = (wake, console);
    #[cfg(ui_reject)]
    let (token, _wake) = (console, wake);
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        token, // ui-error: E0271
        lines.irq0,
        (),
    )
}
