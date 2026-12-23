use super::{EthernetHeader, HEADER_LEN};
use crate::{EtherType, Eui48};
use oer_portable_values_wire::{Error, Writer};

const FRAME: [u8; 18] = [
    0x02, 0x11, 0x22, 0x33, 0x44, 0x55, // destination
    0x02, 0x66, 0x77, 0x88, 0x99, 0xaa, // source
    0x08, 0x00, // IPv4
    0x45, 0x00, 0x00, 0x14, // payload
];

#[test]
fn a_header_reads_its_addresses_and_type_and_lends_the_payload() {
    let (header, payload) = EthernetHeader::parse(&FRAME).unwrap();
    assert_eq!(
        header.destination,
        Eui48::new([0x02, 0x11, 0x22, 0x33, 0x44, 0x55])
    );
    assert_eq!(
        header.source,
        Eui48::new([0x02, 0x66, 0x77, 0x88, 0x99, 0xaa])
    );
    assert_eq!(header.ether_type, EtherType::IPV4);
    assert_eq!(payload, &[0x45, 0x00, 0x00, 0x14]);
    assert_eq!(header.to_bytes(), FRAME[..HEADER_LEN]);
}

#[test]
fn a_short_frame_has_no_header() {
    assert_eq!(
        EthernetHeader::parse(&FRAME[..13]),
        Err(Error::Truncated {
            required: 14,
            remaining: 13
        })
    );
}

#[test]
fn a_header_writes_its_octets_or_nothing() {
    let (header, _) = EthernetHeader::parse(&FRAME).unwrap();
    let mut buffer = [0xee; 16];
    let mut writer = Writer::new(&mut buffer);
    header.write(&mut writer).unwrap();
    assert_eq!(writer.written(), HEADER_LEN);
    assert_eq!(buffer[..HEADER_LEN], FRAME[..HEADER_LEN]);
    let mut short = [0xee; 13];
    let mut writer = Writer::new(&mut short);
    assert!(header.write(&mut writer).is_err());
    assert_eq!(short, [0xee; 13], "a refused write leaves the buffer");
}
