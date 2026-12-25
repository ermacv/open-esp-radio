//! The unit's model on a journal, as the driver's tests hold it: the words of the task and of
//! the handler over one block, for as long as the test runs.

use std::boxed::Box;

use oer_ip_espressif_usb_serial_jtag_block::{
    Fifo, Handler,
    registers::{Endpoint, Events, Pads, SIZE},
};
use oer_ip_espressif_usb_serial_jtag_model::UsbSerialJtag;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalBlock, JournalLog, Region};
use oer_portable_values_address_space::Address;

pub(crate) const REGION: Region = match Region::new("USB_SERIAL_JTAG", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block's region"),
};

type Log = JournalLog<UsbSerialJtag>;
/// Where a test's block lies.
pub(crate) type Place = Hooked<'static, Log>;

/// One test's block.
#[derive(Clone, Copy)]
pub(crate) struct Bench {
    log: &'static Log,
    block: JournalBlock,
}

impl Bench {
    pub(crate) fn new() -> Self {
        let mut log = Box::new(Log::new(UsbSerialJtag::new(REGION)));
        let block = log.block(REGION, 0);
        Self {
            log: Box::leak(log),
            block,
        }
    }

    pub(crate) fn fifo(self) -> Fifo<Place> {
        let words = Block::hooked(self.log, self.block).expect("the journal holds the block");
        Fifo::new(Endpoint::new(words))
    }

    pub(crate) fn pads(self) -> Pads<Place> {
        let words = Block::hooked(self.log, self.block).expect("the journal holds the block");
        Pads::new(words)
    }

    pub(crate) fn handler(self) -> Handler<Place> {
        let words = Block::hooked(self.log, self.block).expect("the journal holds the block");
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
