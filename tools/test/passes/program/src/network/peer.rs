//! The peer's end of the one connection of the network's cases. Nothing of it is the network's, so it is counted apart.

use alloc::vec;
use alloc::vec::Vec;

use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::ip::{
    DsField, IPV4_HEADER_LEN, IpProtocol, Ipv4Fields, Ipv4Header,
};
use oer_protocols_network_wire::tcp::{
    Control, Header, SackBlocks, Segment, SegmentSize, SequenceNumber, SynOptions, Then,
    WindowField, fill_checksum,
};
use oer_protocols_network_wire::transport::Ports;

use super::{LOCAL, OUR_IP, PEER, PEER_IP, SERVED, TEXT};

/// It, whose window is always open.
pub(super) struct Peer {
    /// Its next number, and ours that it waits for.
    next: u32,
    got: u32,
}

impl Peer {
    /// It, and its SYN.
    pub(super) fn opens() -> (Self, Vec<u8>) {
        let mut peer = Self {
            next: 1_000,
            got: 0,
        };
        let control = Control::Synchronize(SynOptions {
            segment: Some(SegmentSize::constant::<{ TEXT as u16 }>()),
            scale: None,
            sack: false,
        });
        let frame = peer.segment(control, None, &[]);
        peer.next += 1;
        (peer, frame)
    }

    /// It reads our SYN out of `frame`.
    pub(super) fn is_answered(&mut self, frame: &[u8]) {
        let segment = EthernetHeader::parse(frame)
            .ok()
            .and_then(|(_, packet)| Ipv4Header::parse(packet).ok())
            .and_then(|ip| Segment::parse(ip.payload()).ok());
        let Some(segment) = segment else {
            panic!("the network answers a SYN");
        };
        self.got = segment.fields.sequence.get().wrapping_add(1);
    }

    /// So many whole texts of ours came to it.
    pub(super) const fn reads(&mut self, texts: usize) {
        self.got = self.got.wrapping_add((texts * TEXT) as u32);
    }

    /// Its acknowledgement of all that it read.
    pub(super) fn acknowledges(&self) -> Vec<u8> {
        self.streams(Then::More, &[])
    }

    /// Its next text, a whole one, which it pushes.
    pub(super) fn says(&mut self) -> Vec<u8> {
        let frame = self.streams(Then::Push, &[5; TEXT]);
        self.next = self.next.wrapping_add(TEXT as u32);
        frame
    }

    fn streams(&self, then: Then, text: &[u8]) -> Vec<u8> {
        let sacks = SackBlocks::NONE;
        self.segment(Control::Stream { then, sacks }, Some(self.got), text)
    }

    fn segment(&self, control: Control, got: Option<u32>, text: &[u8]) -> Vec<u8> {
        let header = Header {
            ports: Ports {
                source: 9,
                destination: SERVED,
            },
            sequence: SequenceNumber::new(self.next),
            acknowledgement: got.map(SequenceNumber::new),
            window: WindowField::new(u16::MAX),
            control,
        };
        let mut segment = vec![0; header.length().get()];
        if header.write(&mut Writer::new(&mut segment)).is_err() {
            panic!("the header has its room");
        }
        segment.extend_from_slice(text);
        let length = segment.len() as u16;
        let ip = Ipv4Fields {
            services: DsField::from_bytes([0]),
            total_length: length + IPV4_HEADER_LEN as u16,
            identification: 1,
            time_to_live: 64,
            protocol: IpProtocol::TCP,
            source: Ipv4Address::new(PEER_IP),
            destination: Ipv4Address::new(OUR_IP),
        };
        let pseudo = ipv4_pseudo_header(ip.source, ip.destination, ip.protocol, length);
        let sum = Checksum::new().with(&pseudo).with(&segment);
        if fill_checksum(&mut segment, sum).is_err() {
            panic!("the header is there");
        }
        let ethernet = EthernetHeader {
            destination: Eui48::new(LOCAL),
            source: Eui48::new(PEER),
            ether_type: EtherType::IPV4,
        };
        let mut frame = ethernet.to_bytes().to_vec();
        frame.extend_from_slice(&ip.to_bytes());
        frame.extend_from_slice(&segment);
        frame
    }
}
