#![no_std]
use oer_soc_espressif_family_platform_executor::{Binding, Time, Timer};

fn wait<B: Binding>(_: Timer<'_, B>) {}

/// A timer lives no longer than the time that lends it.
pub fn end<B: Binding>(time: Time<B>) {
    let timer = time.timer();
    #[cfg(not(ui_reject))]
    wait(timer);
    drop(time); // ui-error: E0505
    #[cfg(ui_reject)]
    wait(timer);
}
