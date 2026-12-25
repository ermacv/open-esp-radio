#![no_std]
#![forbid(unsafe_code)]

//! The USB Serial/JTAG console of Espressif chips, over the registers the
//! chip HAL lends ([`EndpointRegisters`], [`InterruptRegisters`],
//! [`device::DeviceRegisters`]).
//!
//! The block has one holder at a time, which the chip HAL's [`ownership`]
//! state names and every writer takes with one compare-and-swap, never
//! waiting for it. From reset the early writer may hold it for one record at
//! a time: it builds the HAL's owner for each record, writes while the FIFO
//! has room, waits for room within a budget before an executor exists, and
//! drops and counts the rest, as it does with a record that finds the block
//! held. The console's driver takes only a free block; then every early
//! record goes to the driver. The driver is one duplex [`Endpoint`]
//! (`embedded-io-async` `Read` and `Write`) of one task and its
//! [`Interrupt`]: the handler, which holds the interrupt's registers as its
//! table entry's part, reads the pending events, acknowledges exactly those
//! and raises the endpoint's static
//! [`IrqSignal`](oer_soc_espressif_family_interrupt_table::signal::IrqSignal); it calls no
//! waker, and the interrupt enables belong to the task, which sets them
//! when it is made and masks them at its end,
//! so the two share no register and no lock. A fatal path takes only a free
//! block, for good, and never one the driver or an early record holds.

#[cfg(test)]
extern crate std;

use oer_portable_values_bounded::Set;

pub mod device;
mod endpoint;
mod interrupt;
pub mod ownership;

pub use endpoint::Endpoint;
pub use interrupt::Interrupt;

/// The bytes of one full-speed bulk packet: the size of the IN FIFO.
pub const PACKET: usize = 64;

oer_portable_values_bounded::members! {
    /// The console's interrupt events, as the handler takes them and the
    /// endpoint's signal carries them.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Event {
        /// The IN FIFO became empty: the host read the last packet.
        InEmpty,
        /// The OUT endpoint received a packet.
        OutReceived,
        /// The host reset the bus, as it finds the device anew: a packet that it had not read
        /// is gone, and no other event tells it.
        BusReset,
    }
}

/// The bus as the block sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bus {
    /// The host holds it in its reset: what the IN FIFO is given meanwhile is taken too.
    InReset,
    Stands,
}

/// The task's registers of the block: the data FIFO, its configuration and
/// the interrupt enables.
pub trait EndpointRegisters {
    /// Whether the IN FIFO has room for a byte. After [`send`](Self::send)
    /// it has none until the host read the packet, nor after a bus reset that took the packet,
    /// until the host read another.
    fn has_room(&self) -> bool;
    /// Appends `byte` to the IN FIFO; called only while it has room.
    fn push(&mut self, byte: u8);
    /// Hands the IN FIFO's bytes to the host as one packet; with none, a
    /// zero-length packet. Never waits.
    fn send(&mut self);
    /// What the host does with the bus now.
    fn bus(&self) -> Bus;
    /// Whether the OUT FIFO holds a byte.
    fn has_data(&self) -> bool;
    /// Takes one byte from the OUT FIFO; called only while it holds one.
    fn pop(&mut self) -> u8;
    /// Enables the console's three interrupts and no other. Alone it lets nobody in: the
    /// right to the handler's line does.
    fn enable_events(&mut self);
    /// Masks every interrupt of the block.
    fn mask_events(&mut self);
}

/// Lent registers are their owner's.
impl<R: EndpointRegisters> EndpointRegisters for &mut R {
    fn has_room(&self) -> bool {
        (**self).has_room()
    }

    fn push(&mut self, byte: u8) {
        (**self).push(byte);
    }

    fn send(&mut self) {
        (**self).send();
    }

    fn bus(&self) -> Bus {
        (**self).bus()
    }

    fn has_data(&self) -> bool {
        (**self).has_data()
    }

    fn pop(&mut self) -> u8 {
        (**self).pop()
    }

    fn enable_events(&mut self) {
        (**self).enable_events();
    }

    fn mask_events(&mut self) {
        (**self).mask_events();
    }
}

/// The interrupt handler's registers of the block.
pub trait InterruptRegisters {
    /// Reads the pending console events and acknowledges exactly those.
    fn take_events(&mut self) -> Set<Event>;
}

#[cfg(test)]
mod fake;
