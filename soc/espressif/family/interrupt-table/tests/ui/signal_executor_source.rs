use oer_soc_espressif_family_interrupt_table::signal::{FromHandler, IrqSignal, host::{Deferred, Fact}};
include!("support/table.rs");

#[cfg(ui_reject)]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromHandler<IrqToken>, WakeToken>(); // ui-error@outside: E0080: evaluation panicked: an executor's entry must name its software interrupt
#[cfg(not(ui_reject))]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromHandler<IrqToken>, ExecutorToken>();
