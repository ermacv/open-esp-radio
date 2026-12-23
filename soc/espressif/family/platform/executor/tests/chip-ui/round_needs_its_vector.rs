#![no_std]
use oer_soc_espressif_family_interrupt_table::{Entry, ExecutorHandler, Here, InterruptSource, SourceNumber};
use oer_soc_espressif_family_platform_executor::{Binding, Round, Tasks, task::Interrupt};

/// A part of the caller's own.
pub struct Mine;
impl InterruptSource for Mine {
    const SOURCE: SourceNumber = SourceNumber::new(1);
}

/// A round of an executor runs under the witness its entry's vector makes:
/// no code runs one from where it stands, on whatever hart that is.
pub fn round_here<T, E>(here: Here<'_, E>)
where
    T: Tasks<Mode = Interrupt>,
    T::Binding: Binding,
    E: Entry<Part: InterruptSource>,
{
    #[cfg(not(ui_reject))]
    <Round<T> as ExecutorHandler<E>>::enter(here);
    #[cfg(ui_reject)]
    <Round<T> as ExecutorHandler<E>>::enter(&mut Mine); // ui-error: E0308
}
