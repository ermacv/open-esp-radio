#![no_std]
use oer_soc_espressif_family_platform_executor::{Binding, SystemClock, Time, Timer};

/// What a level's task, a handler or another hart requires.
fn elsewhere<T: Send + 'static>(_: T) {}
fn wait<B: Binding>(_: Timer<'_, B>) {}

/// The clock goes anywhere; the timer stays in this hart's executors and ends with the
/// time that lends it.
pub fn startup<B: Binding>(time: Time<B>) {
    let clock: SystemClock<B> = time.clock();
    elsewhere(clock);
    let timer = time.timer();
    wait(timer);
    wait(timer);
    #[cfg(ui_reject)]
    elsewhere::<Timer<'static, B>>(timer); // ui-error: E0277
    #[cfg(ui_reject)]
    let _: Time<B> = (); // ui-error: E0308
}
