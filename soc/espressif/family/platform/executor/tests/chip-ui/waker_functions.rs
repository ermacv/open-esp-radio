#![no_std]
use oer_portable_machine_riscv::{OnHart, OtherHart};
use oer_soc_espressif_family_platform_executor::SoftwareInterrupt;
use oer_soc_espressif_family_platform_executor::task::{WakerVtable, Wakes};

/// A binding's wakers carry the binding's own functions: another waker's
/// would read a task's word as what they made.
pub struct Mine<W>(core::marker::PhantomData<W>);
impl<W: Wakes> Wakes for Mine<W> {
    type LevelPend = W::LevelPend;
    #[cfg(not(ui_reject))]
    fn vtable() -> &'static WakerVtable<Self> {
        const { &WakerVtable::new() }
    }
    #[cfg(ui_reject)]
    fn vtable() -> &'static WakerVtable<Self> {
        core::task::Waker::noop().vtable() // ui-error: E0308
    }
    fn level_hart() -> Result<OnHart<0>, OtherHart> {
        W::level_hart()
    }
    fn refuse_crossed_level_wake(current: OtherHart) {
        W::refuse_crossed_level_wake(current);
    }
    fn pend_task(executor: SoftwareInterrupt) {
        W::pend_task(executor);
    }
}
