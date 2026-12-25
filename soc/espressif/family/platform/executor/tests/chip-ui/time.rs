#![no_std]
use oer_portable_time_contracts_clock::Timer as WaitsFor;
use oer_soc_espressif_family_interrupt_table::{Entry, LineByte};
use oer_soc_espressif_family_platform_executor::{
    Binding, HartAlarm, NoWaits, Own, RowAlarm, SystemClock, Timer, Waits, WaitsBy,
};

/// What a level's task, a handler or another hart requires.
fn elsewhere<T: Send + 'static>(_: T) {}
/// What hart 0's executor waits by.
fn runs<B: Binding, D: WaitsBy<B, 0>>(_: D) {}

/// The clock goes anywhere, and an alarm at rest crosses to its hart. A timer and what the
/// executor waits by stay on it, and an executor takes no other executor's.
pub fn startup<B, A, C>(clock: SystemClock<B>, alarm: HartAlarm<B, 0, A>, other: HartAlarm<B, 1, C>)
where
    B: Binding,
    A: Entry<Part: RowAlarm<B, 0, Target: Send>, Byte: LineByte<0>>,
    C: Entry<Part: RowAlarm<B, 1, Target: Send>, Byte: LineByte<1>>,
{
    elsewhere(clock);
    #[cfg(not(ui_reject))]
    elsewhere(other);
    let waits = Waits::new();
    let own: Own<'_, B, 0, A> = alarm.waits(&waits);
    let timer: Timer<'_, B, 0> = own.timer();
    #[cfg(ui_reject)]
    elsewhere::<Timer<'static, B, 0>>(timer); // ui-error: E0277
    #[cfg(ui_reject)]
    runs::<B, _>(other.waits(&waits)); // ui-error: E0277
    let _wait = timer.wait_until(oer_portable_time_values::Instant::EPOCH);
    runs::<B, _>(NoWaits);
    runs::<B, _>(own);
}
