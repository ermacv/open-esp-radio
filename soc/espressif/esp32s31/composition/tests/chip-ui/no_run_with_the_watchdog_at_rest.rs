#![no_std]
use oer_soc_espressif_esp32s31_composition::start::{Alarm0, Hart0, Own, Wake0};
use oer_soc_espressif_esp32s31_hal::{peripherals::system_timer::SystimerAlarm0, system::root::Hardware};
use oer_soc_espressif_esp32s31_platform::LineEnable;
use oer_soc_espressif_esp32s31_drivers_watchdog::RtcWatchdog;
use oer_soc_espressif_family_interrupt_table::{Entry, Table};

/// An executor runs under the armed watchdog alone: one at rest ends no hang.
pub fn run<T: Table, A, W>(
    hart: Hart0<T>,
    chip: Hardware,
    own: Own<'_, A>,
    wake: W,
    at_rest: RtcWatchdog,
) -> !
where
    A: Entry<Table = T, Part = Alarm0<SystimerAlarm0>, Byte = LineEnable<0>>,
    W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
{
    let lines = chip.software_interrupts;
    #[cfg(not(ui_reject))]
    drop(at_rest);
    #[cfg(not(ui_reject))]
    let watchdog = chip.watchdogs.rtc;
    #[cfg(ui_reject)]
    let watchdog = at_rest;
    hart.run(
        own,
        watchdog, // ui-error: E0308
        lines.line0,
        wake,
        lines.irq0,
        (),
    )
}
