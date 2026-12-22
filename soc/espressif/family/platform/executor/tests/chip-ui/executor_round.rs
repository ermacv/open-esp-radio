#![no_std]
use oer_soc_espressif_family_platform_executor::{Binding, InterruptExecutor, Round, Tasks, task::Interrupt};
use oer_soc_espressif_family_platform_interrupt_table::{
    Controller, Entry, ExecutorEntry, InterruptSource, Router, Table,
};
use oer_soc_espressif_family_platform_runtime::Hart;

/// An interrupt-mode executor starts only the task set whose round its
/// entry's handler is: the entry of `Polled`'s round starts `Polled`, never
/// another set of the same executor.
pub fn start<B, Polled, Other, W, C, IT>(
    executor: InterruptExecutor<B, 2>,
    hart: &Hart<0>,
    router: &mut Router<C, 0, IT>,
    wake: W,
    part: W::Part,
) where
    B: Binding,
    Polled: Tasks<Binding = B, Mode = Interrupt>,
    Other: Tasks<Binding = B, Mode = Interrupt>,
    W: ExecutorEntry<Handler = Round<Polled>> + Entry<Table = IT>,
    W::Part: InterruptSource,
    C: Controller,
    IT: Table,
{
    #[cfg(not(ui_reject))]
    let _ = executor.start::<Polled, W, C, 0, IT, ()>(hart, router, wake, part, ());
    #[cfg(ui_reject)]
    let _ = executor.start::<Other, W, C, 0, IT, ()>(hart, router, wake, part, ()); // ui-error: E0271
}
