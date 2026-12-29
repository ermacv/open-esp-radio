//! The USB Serial/JTAG controller's host model (`ip/espressif/usb-serial-jtag`) for the journal
//! of register accesses: its console's two FIFOs, its events, and the host at the other end.
//!
//! - **The IN FIFO** takes a packet's octets, and has no room from a hand-over until the host
//!   read a packet ([`UsbSerialJtag::host_reads`]), which is an event.
//! - **A reset of the bus** ([`UsbSerialJtag::host_resets_the_bus`]) takes a packet that the
//!   host has not read, and what is handed over until it ends
//!   ([`UsbSerialJtag::host_releases_the_bus`]); only its beginning is an event.
//! - **The OUT FIFO** gives what the host sent ([`UsbSerialJtag::host_sends`]).
//! - **An event** stands in `INT_ST` while its enable does, and until `INT_CLR` clears it.
//! - Every other word reads as written.
//!
//! SOURCE: `ip/espressif/usb-serial-jtag/facts/sources.toml`:
//! `ESP_IDF_4D59230D_S31_USB_SERIAL_JTAG` and
//! `HW_S31_USB_BUS_RESET_TAKES_THE_PACKET_20261224`.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::{collections::VecDeque, vec::Vec};
use core::cell::{Cell, RefCell};

use oer_ip_espressif_usb_serial_jtag_block::{
    PACKET,
    registers::{bus_reset_st, ep1, ep1_conf, int_clr, int_ena, int_raw, int_st},
};
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_values_address_space::Offset;

#[cfg(test)]
mod tests;

/// An event of the console, as the host or the test makes it stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Raised {
    InEmpty,
    OutReceived,
    BusReset,
}

impl Raised {
    const fn mask(self) -> u32 {
        match self {
            Self::InEmpty => int_raw::SERIAL_IN_EMPTY_INT_RAW_MASK,
            Self::OutReceived => int_raw::SERIAL_OUT_RECV_PKT_INT_RAW_MASK,
            Self::BusReset => int_raw::USB_BUS_RESET_INT_RAW_MASK,
        }
    }
}

/// The controller, and the host it hangs on.
pub struct UsbSerialJtag {
    region: Region,
    /// Octets in the IN FIFO that are not handed over yet, or that wait for the host.
    fifo: RefCell<Vec<u8>>,
    /// Whether a handed-over packet waits for the host.
    in_flight: Cell<bool>,
    /// Whether the FIFO tells no room: from a hand-over until the host reads a packet.
    full: Cell<bool>,
    /// The packets the host read, an empty one too.
    packets: RefCell<Vec<Vec<u8>>>,
    /// Whether the host holds the bus in its reset.
    in_reset: Cell<bool>,
    /// The octets that wait in the OUT FIFO.
    out: RefCell<VecDeque<u8>>,
    raw: Cell<u32>,
    enabled: Cell<u32>,
    /// What each clear cleared.
    cleared: RefCell<Vec<u32>>,
    /// The octets that were pushed without room, and the pops of an empty FIFO.
    misuses: Cell<usize>,
}

impl UsbSerialJtag {
    /// The controller at `region`, on a bus that stands, with no event and nothing sent.
    pub const fn new(region: Region) -> Self {
        Self {
            region,
            fifo: RefCell::new(Vec::new()),
            in_flight: Cell::new(false),
            full: Cell::new(false),
            packets: RefCell::new(Vec::new()),
            in_reset: Cell::new(false),
            out: RefCell::new(VecDeque::new()),
            raw: Cell::new(0),
            enabled: Cell::new(0),
            cleared: RefCell::new(Vec::new()),
            misuses: Cell::new(0),
        }
    }

    /// The host reads the packet in flight, if there is one.
    pub fn host_reads(&self) {
        if self.in_flight.replace(false) {
            let packet = self.fifo.take();
            self.packets.borrow_mut().push(packet);
            self.full.set(false);
            self.raise(Raised::InEmpty);
        }
    }

    /// The host sends `octets` as one packet.
    pub fn host_sends(&self, octets: &[u8]) {
        self.out.borrow_mut().extend(octets);
        self.raise(Raised::OutReceived);
    }

    /// The host begins a reset of the bus, and holds it.
    pub fn host_resets_the_bus(&self) {
        self.in_reset.set(true);
        self.in_flight.set(false);
        self.fifo.take();
        self.out.take();
        self.raise(Raised::BusReset);
    }

    /// The host ends its reset of the bus.
    pub fn host_releases_the_bus(&self) {
        self.in_reset.set(false);
    }

    /// Make `event` stand, whatever led to it.
    pub fn raise(&self, event: Raised) {
        self.raw.set(self.raw.get() | event.mask());
    }

    /// The packets the host read so far.
    pub fn packets(&self) -> Vec<Vec<u8>> {
        self.packets.borrow().clone()
    }

    /// What lies in the IN FIFO.
    pub fn in_fifo(&self) -> Vec<u8> {
        self.fifo.borrow().clone()
    }

    /// Whether a packet waits for the host to read it.
    pub fn is_in_flight(&self) -> bool {
        self.in_flight.get()
    }

    /// The word of the events' enables.
    pub fn enabled(&self) -> u32 {
        self.enabled.get()
    }

    /// What each clear of the events cleared, in order.
    pub fn cleared(&self) -> Vec<u32> {
        self.cleared.borrow().clone()
    }

    /// How often the console was written without room or read empty: never, by its atoms' terms.
    pub fn misuses(&self) -> usize {
        self.misuses.get()
    }

    fn misused(&self) {
        self.misuses.set(self.misuses.get().saturating_add(1));
    }

    fn has_room(&self) -> bool {
        !self.full.get() && self.fifo.borrow().len() < PACKET
    }

    fn hand_over(&self) {
        self.full.set(true);
        let in_reset = self.in_reset.get();
        self.in_flight.set(!in_reset);
        if in_reset {
            self.fifo.take();
        }
    }

    /// Told of `write`, when it is one of the block's.
    pub fn stored(&self, write: &Write) {
        if write.region != self.region {
            return;
        }
        if write.offset == offset!(ep1::OFFSET) {
            if self.has_room() {
                let [octet, ..] = write.value.to_le_bytes();
                self.fifo.borrow_mut().push(octet);
            } else {
                self.misused();
            }
        } else if write.offset == offset!(ep1_conf::OFFSET) {
            if write.value & ep1_conf::WR_DONE_MASK != 0 {
                self.hand_over();
            }
        } else if write.offset == offset!(int_ena::OFFSET) {
            self.enabled.set(write.word);
        } else if write.offset == offset!(int_clr::OFFSET) {
            self.raw.set(self.raw.get() & !write.value);
            self.cleared.borrow_mut().push(write.value);
        } else {
            // It reads as written.
        }
    }

    /// `read` comes: when it is one of the block's, the word it finds is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region == self.region {
            block.set(read.offset, self.found(read));
        }
    }

    /// The word of the block's that `read` finds.
    fn found(&self, read: &Read) -> u32 {
        let when = |condition: bool, mask: u32| if condition { mask } else { 0 };
        let is = |at: Offset| read.offset == at;
        if is(offset!(ep1::OFFSET)) {
            self.out.borrow_mut().pop_front().map_or_else(
                || {
                    self.misused();
                    0
                },
                u32::from,
            )
        } else if is(offset!(ep1_conf::OFFSET)) {
            when(self.has_room(), ep1_conf::SERIAL_IN_EP_DATA_FREE_MASK)
                | when(
                    !self.out.borrow().is_empty(),
                    ep1_conf::SERIAL_OUT_EP_DATA_AVAIL_MASK,
                )
        } else if is(offset!(int_raw::OFFSET)) {
            self.raw.get()
        } else if is(offset!(int_st::OFFSET)) {
            self.raw.get() & self.enabled.get()
        } else if is(offset!(bus_reset_st::OFFSET)) {
            when(!self.in_reset.get(), bus_reset_st::USB_BUS_RESET_ST_MASK)
        } else {
            read.word
        }
    }
}

impl Answers for UsbSerialJtag {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == self.region).then_some(&oer_ip_espressif_usb_serial_jtag_block::facts::FACTS)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        Self::read(self, block, read);
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        self.stored(write);
    }
}
