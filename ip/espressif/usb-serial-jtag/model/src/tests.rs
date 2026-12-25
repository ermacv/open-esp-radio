//! The model by the block's own atoms.

use std::vec;

use oer_ip_espressif_usb_serial_jtag_block::{
    Bus, Event, Fifo, Handler, PACKET,
    registers::{Endpoint, Events, SIZE},
};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Region};
use oer_portable_values_address_space::Address;
use oer_portable_values_bounded::Set;

use super::{Raised, UsbSerialJtag};

const REGION: Region = match Region::new("USB_SERIAL_JTAG", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block's region"),
};

type Log = JournalLog<UsbSerialJtag>;

fn with(run: impl FnOnce(&UsbSerialJtag, Fifo<Hooked<'_, Log>>, Handler<Hooked<'_, Log>>)) {
    let mut log = Log::new(UsbSerialJtag::new(REGION));
    let block = log.block(REGION, 0);
    let held = "the journal holds the block";
    run(
        log.answers(),
        Fifo::new(Endpoint::new(Block::hooked(&log, block).expect(held))),
        Handler::new(Events::new(Block::hooked(&log, block).expect(held))),
    );
}

#[test]
fn a_packet_waits_for_the_host_and_leaves_no_room_until_it_is_read() {
    with(|usb, mut fifo, mut handler| {
        fifo.enable_events();
        assert!(fifo.has_room());
        fifo.push(7);
        assert!(!usb.is_in_flight());
        fifo.send();
        assert!(usb.is_in_flight() && !fifo.has_room());
        usb.host_reads();
        assert!(fifo.has_room());
        assert_eq!(usb.packets(), [vec![7]]);
        assert_eq!(handler.take_events(), Event::InEmpty.set());
        assert_eq!(handler.take_events(), Set::EMPTY);
        // With nothing in flight the host reads nothing.
        usb.host_reads();
        assert_eq!(usb.packets().len(), 1);
        assert_eq!(usb.misuses(), 0);
    });
}

#[test]
fn a_full_fifo_takes_no_octet_and_an_empty_one_gives_none() {
    with(|usb, mut fifo, _| {
        for _ in 0..PACKET {
            fifo.push(1);
        }
        assert!(!fifo.has_room());
        fifo.push(2);
        assert_eq!((usb.in_fifo().len(), usb.misuses()), (PACKET, 1));
        assert!(!fifo.has_data());
        fifo.pop();
        assert_eq!(usb.misuses(), 2);
        usb.host_sends(b"ab");
        assert_eq!(
            (fifo.pop(), fifo.pop(), fifo.has_data()),
            (b'a', b'b', false)
        );
    });
}

/// SOURCE: HW_S31_USB_BUS_RESET_TAKES_THE_PACKET_20261224.
#[test]
fn a_reset_of_the_bus_takes_the_packet_and_what_follows_it() {
    with(|usb, mut fifo, mut handler| {
        fifo.enable_events();
        fifo.push(1);
        fifo.send();
        usb.host_resets_the_bus();
        assert_eq!(fifo.bus(), Bus::InReset);
        assert!(!usb.is_in_flight() && usb.in_fifo().is_empty() && !fifo.has_room());
        assert_eq!(handler.take_events(), Event::BusReset.set());
        fifo.send();
        assert!(!usb.is_in_flight());
        usb.host_releases_the_bus();
        assert_eq!(fifo.bus(), Bus::Stands);
        assert_eq!(handler.take_events(), Set::EMPTY, "its end is no event");
        fifo.send();
        usb.host_reads();
        assert_eq!(usb.packets(), [vec![]]);
        assert!(fifo.has_room());
    });
}

#[test]
fn an_event_is_seen_while_it_is_enabled_and_waits_where_it_is_not() {
    with(|usb, mut fifo, mut handler| {
        usb.raise(Raised::OutReceived);
        assert_eq!(handler.take_events(), Set::EMPTY);
        fifo.enable_events();
        assert_eq!(handler.take_events(), Event::OutReceived.set());
        usb.raise(Raised::InEmpty);
        fifo.mask_events();
        assert_eq!(handler.take_events(), Set::EMPTY);
        assert_eq!(usb.cleared().len(), 1, "only what was seen is cleared");
    });
}
