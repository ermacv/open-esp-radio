//! A host model of the block for the tests: the IN FIFO with its packets
//! and the host that reads them, the OUT FIFO and the pending events.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    vec::Vec,
};

use crate::{Bus, EndpointRegisters, Event, InterruptRegisters, PACKET};
use oer_portable_values_bounded::Set;

/// The block's state, shared by the task's and the handler's registers.
#[derive(Default)]
pub(crate) struct Block {
    /// Bytes in the IN FIFO, not yet handed over.
    pub(crate) fifo: Vec<u8>,
    /// Whether a handed-over packet waits for the host.
    pub(crate) in_flight: bool,
    /// Whether the FIFO tells no room: from a hand-over until the host reads a packet.
    full: bool,
    /// Packets the host read, a zero-length one empty.
    pub(crate) packets: Vec<Vec<u8>>,
    /// Whether the host holds the bus in its reset.
    pub(crate) in_reset: bool,
    /// Bytes waiting in the OUT FIFO.
    pub(crate) out: VecDeque<u8>,
    /// Pending events.
    pub(crate) events: Set<Event>,
    /// Whether the task enabled the interrupts.
    pub(crate) enabled: bool,
    /// Every acknowledgement the handler wrote.
    pub(crate) acknowledged: Vec<Set<Event>>,
}

/// The block as both sides of the fake see it.
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<Mutex<Block>>);

impl Shared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Block> {
        self.0.lock().expect("the fake block's lock")
    }
}

impl Block {
    /// The host reads the packet in flight: the FIFO empties and an
    /// IN-empty event is pending.
    pub(crate) fn host_reads(&mut self) {
        if self.in_flight {
            let packet = core::mem::take(&mut self.fifo);
            self.packets.push(packet);
            self.in_flight = false;
            self.full = false;
            self.events = self.events | Event::InEmpty.set();
        }
    }

    /// The host begins a reset of the bus: a packet in flight is gone, and so is what is
    /// handed over until it ends. Its FIFO has no room until the host reads another, and only
    /// the reset's beginning is an event.
    ///
    /// SOURCE: the register evidence `HW_S31_USB_BUS_RESET_TAKES_THE_PACKET_20261224`.
    pub(crate) fn host_resets_the_bus(&mut self) {
        self.in_reset = true;
        self.in_flight = false;
        self.fifo.clear();
        self.out.clear();
        self.events = self.events | Event::BusReset.set();
    }

    /// The host sends `bytes` as one packet.
    pub(crate) fn host_sends(&mut self, bytes: &[u8]) {
        self.out.extend(bytes);
        self.events = self.events | Event::OutReceived.set();
    }
}

pub(crate) struct Task(pub(crate) Shared);

impl EndpointRegisters for Task {
    fn has_room(&self) -> bool {
        let block = self.0.lock();
        !block.full && block.fifo.len() < PACKET
    }

    fn push(&mut self, byte: u8) {
        let mut block = self.0.lock();
        assert!(
            !block.full && block.fifo.len() < PACKET,
            "push without room"
        );
        block.fifo.push(byte);
    }

    fn send(&mut self) {
        let mut block = self.0.lock();
        block.full = true;
        block.in_flight = !block.in_reset;
        if block.in_reset {
            block.fifo.clear();
        }
    }

    fn bus(&self) -> Bus {
        if self.0.lock().in_reset {
            Bus::InReset
        } else {
            Bus::Stands
        }
    }

    fn has_data(&self) -> bool {
        !self.0.lock().out.is_empty()
    }

    fn pop(&mut self) -> u8 {
        self.0
            .lock()
            .out
            .pop_front()
            .expect("pop with data available")
    }

    fn enable_events(&mut self) {
        self.0.lock().enabled = true;
    }

    fn mask_events(&mut self) {
        self.0.lock().enabled = false;
    }
}

pub(crate) struct Irq(pub(crate) Shared);

impl oer_soc_espressif_family_interrupt_table::InterruptSource for Irq {
    // Synthetic source in the host controller, independent of chip identities.
    const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
        oer_soc_espressif_family_interrupt_table::SourceNumber::new(0);
}

impl InterruptRegisters for Irq {
    fn take_events(&mut self) -> Set<Event> {
        let mut block = self.0.lock();
        let events = core::mem::take(&mut block.events);
        block.acknowledged.push(events);
        events
    }
}
