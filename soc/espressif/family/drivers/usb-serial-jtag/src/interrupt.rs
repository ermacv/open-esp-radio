//! The console's interrupt: the endpoint's signal, in one static of the
//! image. The handler's registers are the interrupt table entry's part,
//! which the router moves where only the handler reaches it.

use oer_soc_espressif_family_interrupt_table::signal::{IrqSignal, SignalExecutor};

use oer_ip_espressif_usb_serial_jtag_block::{Event, Handler, Placement};

#[cfg(test)]
mod tests;

/// The console's interrupt side, a `static` of the image placed where its
/// handler runs: the signal of the task's executor `E`, which the handler
/// raises from the part its table entry holds.
pub struct Interrupt<E: SignalExecutor> {
    signal: IrqSignal<E, Event>,
}

impl<E: SignalExecutor> Interrupt<E> {
    pub const fn new<
        P: Placement,
        Source: oer_soc_espressif_family_interrupt_table::Entry<Part = Handler<P>>,
        Target: oer_soc_espressif_family_interrupt_table::Entry,
    >() -> Self
    where
        Target::Part: oer_soc_espressif_family_interrupt_table::InterruptSource,
    {
        Self {
            signal: IrqSignal::new::<
                oer_soc_espressif_family_interrupt_table::signal::FromHandler<Source>,
                Target,
            >(),
        }
    }

    /// The signal the endpoint waits on.
    pub fn signal(&'static self) -> &'static IrqSignal<E, Event> {
        &self.signal
    }

    /// The handler's work over the part its entry holds: take the pending
    /// events, acknowledging exactly those, and raise them to the endpoint.
    #[inline(always)]
    pub fn service<P: Placement>(&'static self, handler: &mut Handler<P>) {
        let events = handler.take_events();
        if !events.is_empty() {
            self.signal.raise(events);
        }
    }
}

#[cfg(test)]
impl<E: SignalExecutor> Interrupt<E> {
    pub const fn for_host_test() -> Self {
        Self {
            signal: IrqSignal::for_host_test(),
        }
    }
}
