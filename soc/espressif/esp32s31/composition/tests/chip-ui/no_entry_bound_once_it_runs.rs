#![no_std]
use core::pin::pin;
use oer_soc_espressif_esp32s31_composition::start::{Alarm0, Hart0, Own, Wake0};
use oer_soc_espressif_esp32s31_hal::{peripherals::system_timer::SystimerAlarm0, system::root::Hardware};
use oer_soc_espressif_esp32s31_platform::LineEnable;
use oer_soc_espressif_family_interrupt_table::{Entry, Table};
use oer_soc_espressif_family_platform_executor::Root;

/// Every entry is bound before the run, which takes the hart with its router: a task holds
/// neither.
pub fn run<T: Table, A, W>(hart: Hart0<T>, chip: Hardware, own: Own<'_, A>, wake: W) -> !
where
    A: Entry<Table = T, Part = Alarm0<SystimerAlarm0>, Byte = LineEnable<0>>,
    W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
{
    let _router = hart.router();
    let task = pin!(async {
        #[cfg(ui_reject)]
        let _router = hart.router();
        core::future::pending::<()>().await;
    });
    let lines = chip.software_interrupts;
    hart.run( // ui-error: E0505
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(task),
    )
}
