//! The endpoint over the fake block and the host signal executor: a write
//! completes only after the host read its packets, a read waits for a
//! packet, and an abandoned wait loses no event.

use core::{
    future::Future,
    pin::pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Waker},
};
use std::{boxed::Box, sync::Arc, task::Wake, vec, vec::Vec};

use embedded_io_async::{Read, Write};
use oer_soc_espressif_family_interrupt_table::signal::host::{Host, foreign_signal};

use super::Endpoint;
use crate::{
    Interrupt,
    bench::{Bench, Clocked, Place},
};
use oer_ip_espressif_usb_serial_jtag_block::{Event, PACKET};
use oer_ip_espressif_usb_serial_jtag_model::Raised;
use oer_protocols_host_link_wire::Before;

/// The block, the endpoint over it and its interrupt.
struct Console {
    block: Bench,
    endpoint: Endpoint<'static, Host, Place, Clocked>,
    interrupt: &'static Interrupt<Host>,
}

impl Console {
    fn new() -> Self {
        let block = Bench::new();
        let interrupt: &'static Interrupt<Host> = Box::leak(Box::new(Interrupt::for_host_test()));
        let endpoint = Endpoint::new(
            Box::leak(Box::new(block.fifo())),
            Clocked,
            interrupt.signal(),
            Before::NONE,
        );
        Self {
            block,
            endpoint,
            interrupt,
        }
    }
}

/// The host reads the packet in flight, and the interrupt fires.
fn host_reads(block: Bench, interrupt: &'static Interrupt<Host>) {
    block.host_reads();
    interrupt.service(&mut block.handler());
}

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn the_console_s_interrupts_are_enabled_for_as_long_as_the_endpoint_lives() {
    let block = Bench::new();
    assert_eq!(block.enabled(), 0);
    let interrupt: &'static Interrupt<Host> = Box::leak(Box::new(Interrupt::for_host_test()));
    let endpoint = Endpoint::new(
        Box::leak(Box::new(block.fifo())),
        Clocked,
        interrupt.signal(),
        Before::NONE,
    );
    assert_ne!(block.enabled(), 0);
    drop(endpoint);
    assert_eq!(block.enabled(), 0);
}

#[test]
fn a_write_completes_only_after_the_host_read_its_packet() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let mut write = pin!(endpoint.write(b"hello"));
    assert!(
        poll(write.as_mut()).is_pending(),
        "the host has not read yet"
    );
    assert!(block.is_in_flight(), "the packet was handed over");
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(5)));
    assert_eq!(block.packets(), vec![b"hello".to_vec()]);
}

#[test]
fn an_event_from_before_the_hand_over_completes_nothing() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    // IN-empty is set after reset: the event is pending before any write.
    block.raise(Raised::InEmpty);
    interrupt.service(&mut block.handler());
    let mut write = pin!(endpoint.write(b"ok"));
    assert!(
        poll(write.as_mut()).is_pending(),
        "a stale event is not the host's read"
    );
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(2)));
}

#[test]
fn an_event_without_room_keeps_the_write_waiting() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let mut write = pin!(endpoint.write(b"wait"));
    assert!(poll(write.as_mut()).is_pending());
    // An IN-empty of an earlier packet arrives late: the FIFO is still full.
    block.raise(Raised::InEmpty);
    interrupt.service(&mut block.handler());
    assert!(poll(write.as_mut()).is_pending(), "no room yet");
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(4)));
}

#[test]
fn a_long_write_goes_out_packet_by_packet() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let bytes: Vec<u8> = (0..100).collect();
    let mut write = pin!(endpoint.write(&bytes));
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert!(
        poll(write.as_mut()).is_pending(),
        "the second packet is out"
    );
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(100)));
    let packets = block.packets();
    assert_eq!(
        packets,
        vec![bytes[..PACKET].to_vec(), bytes[PACKET..].to_vec()]
    );
}

#[test]
fn a_write_ending_on_a_full_packet_ends_the_transfer_with_an_empty_one() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let bytes = [0x5a; PACKET];
    let mut write = pin!(endpoint.write(&bytes));
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert!(
        poll(write.as_mut()).is_pending(),
        "the zero-length packet is out"
    );
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(PACKET)));
    assert_eq!(block.packets(), vec![bytes.to_vec(), Vec::new()]);
}

/// The host resets the bus, and the interrupt fires.
fn host_resets_the_bus(block: Bench, interrupt: &'static Interrupt<Host>) {
    block.host_resets_the_bus();
    interrupt.service(&mut block.handler());
}

/// A device that wrote before the host found it: the reset takes the packet and tells no
/// reading, as often as the host resets the bus.
#[test]
fn a_packet_that_a_bus_reset_took_goes_again_once_the_host_reads() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let bytes: Vec<u8> = (0..PACKET as u8 + 6).collect();
    let mut write = pin!(endpoint.write(&bytes));
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert!(poll(write.as_mut()).is_pending(), "the second one is out");
    for _ in 0..2 {
        host_resets_the_bus(block, interrupt);
        assert!(poll(write.as_mut()).is_pending());
        assert!(!block.is_in_flight(), "nothing goes into the reset");
        block.host_releases_the_bus();
        assert!(poll(write.as_mut()).is_pending());
        assert!(block.is_in_flight(), "an empty one asks for the host");
        assert!(block.in_fifo().is_empty());
    }
    host_reads(block, interrupt);
    assert!(
        poll(write.as_mut()).is_pending(),
        "the lost one is out again"
    );
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(bytes.len())));
    assert_eq!(
        block.packets(),
        vec![
            bytes[..PACKET].to_vec(),
            Vec::new(),
            bytes[PACKET..].to_vec()
        ]
    );
}

#[test]
fn a_transfer_s_end_that_a_bus_reset_took_goes_again() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let bytes = [0x5a; PACKET];
    let mut write = pin!(endpoint.write(&bytes));
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert!(poll(write.as_mut()).is_pending(), "its end is out");
    host_resets_the_bus(block, interrupt);
    block.host_releases_the_bus();
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(PACKET)));
    assert_eq!(block.packets(), vec![bytes.to_vec(), Vec::new()]);
}

/// The reset had begun before the write, whose packet it would take without another event.
#[test]
fn a_write_waits_for_the_end_of_a_bus_reset_and_loses_nothing_to_it() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    host_resets_the_bus(block, interrupt);
    let mut write = pin!(endpoint.write(b"ok"));
    assert!(poll(write.as_mut()).is_pending());
    assert!(!block.is_in_flight());
    block.host_releases_the_bus();
    assert!(poll(write.as_mut()).is_pending());
    host_reads(block, interrupt);
    assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(2)));
    assert_eq!(block.packets(), vec![b"ok".to_vec()]);
}

#[test]
fn a_read_takes_what_the_host_sent_and_waits_for_more() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let mut buffer = [0; 8];
    {
        let mut read = pin!(endpoint.read(&mut buffer));
        assert!(poll(read.as_mut()).is_pending(), "nothing was sent");
        block.host_sends(b"abc");
        interrupt.service(&mut block.handler());
        assert_eq!(poll(read.as_mut()), Poll::Ready(Ok(3)));
    }
    assert_eq!(&buffer[..3], b"abc");
}

#[test]
fn a_short_buffer_leaves_the_rest_for_the_next_read() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    block.host_sends(b"abcdef");
    interrupt.service(&mut block.handler());
    let mut buffer = [0; 4];
    assert_eq!(poll(pin!(endpoint.read(&mut buffer))), Poll::Ready(Ok(4)));
    assert_eq!(poll(pin!(endpoint.read(&mut buffer))), Poll::Ready(Ok(2)));
    assert_eq!(&buffer[..2], b"ef");
}

#[test]
fn an_abandoned_read_loses_no_byte_and_no_event() {
    let Console {
        block,
        mut endpoint,
        interrupt,
    } = Console::new();
    let mut buffer = [0; 8];
    assert!(poll(pin!(endpoint.read(&mut buffer))).is_pending());
    block.host_sends(b"hi");
    interrupt.service(&mut block.handler());
    // The select that polled the read chose another branch and dropped it.
    {
        let mut write = pin!(endpoint.write(b"x"));
        assert!(poll(write.as_mut()).is_pending());
        host_reads(block, interrupt);
        assert_eq!(poll(write.as_mut()), Poll::Ready(Ok(1)));
    }
    let mut buffer = [0; 8];
    assert_eq!(poll(pin!(endpoint.read(&mut buffer))), Poll::Ready(Ok(2)));
    assert_eq!(&buffer[..2], b"hi");
}

/// Polled where its signal is not, the endpoint is woken at once and asks again: it
/// ends nothing, hands nothing over and leaves the host's octets where they are.
#[test]
fn an_endpoint_outside_its_executor_asks_again() {
    struct Counted(AtomicUsize);
    impl Wake for Counted {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let counted = Arc::new(Counted(AtomicUsize::new(0)));
    let waker = Waker::from(counted.clone());
    let mut cx = Context::from_waker(&waker);
    let block = Bench::new();
    let mut endpoint = Endpoint::new(
        Box::leak(Box::new(block.fifo())),
        Clocked,
        foreign_signal(),
        Before::NONE,
    );
    {
        let mut send = pin!(endpoint.send(b"x"));
        for asked in 1..=2 {
            assert!(send.as_mut().poll(&mut cx).is_pending());
            assert_eq!(counted.0.load(Ordering::SeqCst), asked);
        }
    }
    assert!(!block.is_in_flight(), "nothing went out");
    let mut place = [0; 4];
    {
        let mut receive = pin!(endpoint.receive(&mut place));
        assert!(receive.as_mut().poll(&mut cx).is_pending());
        assert_eq!(counted.0.load(Ordering::SeqCst), 3);
        block.host_sends(b"abc");
        assert!(receive.as_mut().poll(&mut cx).is_pending());
    }
    let mut receive = pin!(endpoint.receive(&mut place));
    assert_eq!(
        receive.as_mut().poll(&mut cx),
        Poll::Ready(&b"abc"[..]),
        "it stayed"
    );
}

#[test]
fn the_handler_raises_only_what_it_acknowledged() {
    let Console {
        block,
        endpoint: _enabled,
        interrupt,
    } = Console::new();
    block.host_sends(b"z");
    interrupt.service(&mut block.handler());
    interrupt.service(&mut block.handler());
    // The second entry sees nothing, and clears nothing.
    assert_eq!(block.cleared().len(), 1);
    assert_eq!(interrupt.signal().take(), Ok(Event::OutReceived.set()));
}
