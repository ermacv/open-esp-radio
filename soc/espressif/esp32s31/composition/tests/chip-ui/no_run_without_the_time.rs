#![no_std]
use oer_soc_espressif_esp32s31_composition::start::{Alarm0, Hart0, StartFault, Time, Wake0};
use oer_soc_espressif_esp32s31_hal::{peripherals::system_timer::SystimerAlarm0, system::root::Hardware};
use oer_soc_espressif_esp32s31_platform::LineEnable;
use oer_soc_espressif_family_interrupt_table::{Entry, Table};
use oer_soc_espressif_family_platform_executor::{NoWaits, Waits};

/// What an executor waits by is made of the started time alone: it runs on no other.
pub fn run<T: Table, A, W>(
    hart: Hart0<T>,
    chip: Hardware,
    alarm: A,
    wake: W,
) -> Result<core::convert::Infallible, StartFault>
where
    A: Entry<Table = T, Part = Alarm0<SystimerAlarm0>, Byte = LineEnable<0>>,
    W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
{
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let _none = NoWaits;
    #[cfg(ui_reject)]
    let own = _none;
    let lines = chip.software_interrupts;
    hart.run(
        own, // ui-error: E0308
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (),
    )
}
