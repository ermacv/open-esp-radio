//! The unit's model on a journal, as the driver's tests hold it: the words of the task and of
//! the handler over one block, for as long as the test runs.

use std::boxed::Box;

use oer_ip_espressif_usb_serial_jtag_block::{
    Handler, ShutEndpoint, ShutPads,
    registers::{Endpoint, Events, Pads, SIZE},
};
use oer_ip_espressif_usb_serial_jtag_model::UsbSerialJtag;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Region};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

pub(crate) const REGION: Region = Region::of::<Unit>();

type Log = JournalLog<UsbSerialJtag>;
/// Where a test's block lies.
pub(crate) type Place = Hooked<'static, Log, Unit>;

/// One test's block.
#[derive(Clone, Copy)]
pub(crate) struct Bench {
    log: &'static Log,
}

impl Bench {
    pub(crate) fn new() -> Self {
        let log = Box::new(Log::new(UsbSerialJtag::new(REGION)));
        Self {
            log: Box::leak(log),
        }
    }

    pub(crate) fn fifo(self) -> ShutEndpoint<Place> {
        let words = Block::hooked_at(self.log, Unit);
        ShutEndpoint::new(Endpoint::new(words))
    }

    pub(crate) fn pads(self) -> ShutPads<Place> {
        let words = Block::hooked_at(self.log, Unit);
        ShutPads::new(Pads::new(words))
    }

    pub(crate) fn handler(self) -> Handler<Place> {
        let words = Block::hooked_at(self.log, Unit);
        Handler::new(Events::new(words))
    }
}

/// The model, by which a test is the host.
impl core::ops::Deref for Bench {
    type Target = UsbSerialJtag;

    fn deref(&self) -> &UsbSerialJtag {
        self.log.answers()
    }
}

/// The block's bus clock, which a test's block has open.
pub(crate) struct Clocked;

impl crate::device::KeepsOpen for Clocked {
    type Open = ();

    fn open(&self) -> &() {
        &()
    }
}
