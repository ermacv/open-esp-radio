//! The handler tells exactly the events it takes, through the part its
//! entry lends it.

use oer_ip_espressif_usb_serial_jtag_block::{Event, Fifo};
use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_values_bounded::Set;

use super::{Events, service};
use crate::bench::Bench;

#[test]
fn a_handler_without_events_tells_nothing() {
    let mut events = Events::<AtomicWaker>::new();
    let (raises, mut hears) = events.split();
    let block = Bench::new();
    service(&mut block.handler(), &raises);
    assert_eq!(hears.take(), Set::EMPTY);
    assert!(block.cleared().is_empty(), "nothing was there to clear");
}

#[test]
fn an_event_told_waits_for_the_task() {
    let mut events = Events::<AtomicWaker>::new();
    let (raises, mut hears) = events.split();
    let block = Bench::new();
    Fifo::new(block.fifo().opened(&())).enable_events();
    block.host_sends(b"a");
    service(&mut block.handler(), &raises);
    assert_eq!(hears.take(), Event::OutReceived.set());
}
