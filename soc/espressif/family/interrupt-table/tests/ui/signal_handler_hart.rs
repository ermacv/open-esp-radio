use oer_soc_espressif_family_interrupt_table::signal::{FromHandler, IrqSignal, host::{Deferred, Fact}};
include!("support/table.rs");

#[cfg(ui_reject)]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromHandler<OtherHartToken>, ExecutorToken>(); // ui-error@outside: E0080: evaluation panicked: a signal and its raiser must share a hart
#[cfg(not(ui_reject))]
const SIGNAL: IrqSignal<Deferred, Fact> = IrqSignal::new::<FromHandler<IrqToken>, ExecutorToken>();
