#![no_std]
use oer_soc_espressif_family_interrupt_table::Entry;
use oer_soc_espressif_family_platform_executor::{Binding, HartAlarm, RowAlarm, Timer, Waits};

fn wait<B: Binding>(_: Timer<'_, B, 0>) {}

/// A timer lives no longer than the place of its deadlines.
pub fn end<B: Binding, A: Entry<Part: RowAlarm<B, 0>>>(alarm: HartAlarm<B, 0, A>) {
    let waits = Waits::new();
    let timer = alarm.waits(&waits).timer();
    #[cfg(not(ui_reject))]
    wait(timer);
    drop(waits); // ui-error: E0505
    #[cfg(ui_reject)]
    wait(timer);
}
