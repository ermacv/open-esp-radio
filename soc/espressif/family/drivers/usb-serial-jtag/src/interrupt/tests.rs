//! The handler raises exactly the events it takes, through the part its
//! entry lends it.

use oer_ip_espressif_usb_serial_jtag_block::Fifo;
use std::boxed::Box;

use oer_soc_espressif_family_interrupt_table::signal::host::Deferred;

use super::Interrupt;
use crate::bench::Bench;

fn interrupt() -> &'static Interrupt<Deferred> {
    Box::leak(Box::new(Interrupt::for_host_test()))
}

#[test]
fn a_handler_without_events_raises_nothing() {
    let interrupt = interrupt();
    let block = Bench::new();
    interrupt.service(&mut block.handler());
    assert_eq!(interrupt.signal().has_pending(), Ok(false));
    assert!(block.cleared().is_empty(), "nothing was there to clear");
}

#[test]
fn a_raised_event_waits_on_the_signal_for_the_task() {
    let interrupt = interrupt();
    let block = Bench::new();
    Fifo::new(block.fifo().opened(&())).enable_events();
    block.host_sends(b"a");
    interrupt.service(&mut block.handler());
    assert_eq!(
        interrupt.signal().has_pending(),
        Ok(true),
        "the task finds the event"
    );
}
