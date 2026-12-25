use oer_soc_espressif_family_interrupt_table::signal::{FromOwnTask, IrqSignal, host::{Deferred, Fact}};
include!("support/table.rs");

#[cfg(ui_reject)]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromOwnTask<oer_soc_espressif_family_interrupt_table::signal::host::Foreign, WakeToken>, ExecutorToken>(); // ui-error@outside: E0080: evaluation panicked: an own-task raiser must be a task of its receiving executor
#[cfg(not(ui_reject))]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromOwnTask<Deferred, ExecutorToken>, ExecutorToken>();
