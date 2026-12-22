//! The peer by hand: it reads our segments off the wire and says its own.

use super::super::*;
use oer_portable_values_wire::Writer;
use oer_protocols_network_core::Remote;
use oer_protocols_network_wire::ip::IpProtocol;
use oer_protocols_network_wire::tcp::{
    Control, Header, SackBlocks, Segment, SegmentSize, SequenceNumber, SynOptions, Then,
    WindowField, WindowScale, fill_checksum,
};

/// A segment of ours.
#[derive(Clone, Debug)]
pub struct Seen {
    pub header: Header,
    pub text: Vec<u8>,
}

impl Seen {
    pub fn is_reset(&self) -> bool {
        self.header.control == Control::Reset
    }

    pub fn is_syn(&self) -> bool {
        matches!(self.header.control, Control::Synchronize(_))
    }

    pub fn is_fin(&self) -> bool {
        matches!(
            self.header.control,
            Control::Stream {
                then: Then::End,
                ..
            }
        )
    }

    pub fn window(&self) -> usize {
        usize::from(self.header.window.get())
    }
}

/// One end of one connection of the peer's, or of the next.
pub struct Peer {
    pub wire: WirePort,
    /// Frames of the wire already looked at.
    read: usize,
    /// Its port and ours.
    pub port: u16,
    pub ours: u16,
    /// Its next number, and what it acknowledges.
    pub next: u32,
    pub got: u32,
}

/// The segment in `frame`, if it is one of ours.
pub fn seen(frame: &[u8]) -> Option<Seen> {
    let (ethernet, packet) = EthernetHeader::parse(frame).unwrap();
    if ethernet.ether_type != EtherType::IPV4 {
        return None;
    }
    let ip = Ipv4Header::parse(packet).unwrap();
    if ip.protocol() != IpProtocol::TCP {
        return None;
    }
    let segment = Segment::parse(ip.payload()).unwrap();
    Some(Seen {
        header: segment.fields,
        text: segment.text.to_vec(),
    })
}

fn frame(header: &Header, text: &[u8]) -> Vec<u8> {
    let mut segment = vec![0; header.length()];
    header.write(&mut Writer::new(&mut segment)).unwrap();
    segment.extend_from_slice(text);
    let length = u16::try_from(segment.len()).unwrap();
    let (source, destination) = (Ipv4Address::new(PEER_IP), Ipv4Address::new(OUR_IP));
    let sum = Checksum::new()
        .with(&ipv4_pseudo_header(
            source,
            destination,
            IpProtocol::TCP,
            length,
        ))
        .with(&segment);
    fill_checksum(&mut segment, sum).unwrap();
    let mut frame = EthernetHeader {
        destination: Eui48::new(LOCAL),
        source: Eui48::new(PEER),
        ether_type: EtherType::IPV4,
    }
    .to_bytes()
    .to_vec();
    frame.extend_from_slice(
        &Ipv4Fields {
            services: DsField::from_bytes([0]),
            total_length: length + 20,
            identification: 1,
            time_to_live: 64,
            protocol: IpProtocol::TCP,
            source,
            destination,
        }
        .to_bytes(),
    );
    frame.extend_from_slice(&segment);
    frame
}

impl Peer {
    pub fn on(wire: WirePort) -> Self {
        Self {
            wire,
            read: 0,
            port: super::HTTP,
            ours: 0,
            next: 0xFFFF_FFF0,
            got: 0,
        }
    }

    pub fn remote(&self) -> Remote {
        Remote {
            address: Ipv4Address::new(PEER_IP),
            port: self.port,
        }
    }

    /// What we sent since the last look.
    pub fn looks(&mut self) -> Vec<Seen> {
        let wire = self.wire.0.borrow();
        let new = wire.sent[self.read..].iter();
        let seen = new.filter_map(|frame| seen(frame)).collect();
        self.read = wire.sent.len();
        seen
    }

    /// What goes while nobody has more to do.
    pub async fn hears(&mut self) -> Vec<Seen> {
        settle().await;
        self.looks()
    }

    pub async fn hears_one(&mut self) -> Seen {
        let mut all = self.hears().await;
        assert_eq!(all.len(), 1, "one segment: {all:?}");
        all.remove(0)
    }

    fn header(&self, control: Control) -> Header {
        Header {
            ports: Ports {
                source: self.port,
                destination: self.ours,
            },
            sequence: SequenceNumber::new(self.next),
            acknowledgement: Some(SequenceNumber::new(self.got)),
            window: WindowField::new(0xFFFF),
            control,
        }
    }

    pub fn sends(&self, header: &Header, text: &[u8]) {
        let mut wire = self.wire.0.borrow_mut();
        wire.incoming.push_back(frame(header, text));
        wire.wake();
    }

    pub fn streams(&mut self, then: Then, text: &[u8]) {
        let header = self.header(Control::Stream {
            then,
            sacks: SackBlocks::NONE,
        });
        self.sends(&header, text);
        self.next = self.next.wrapping_add(u32::try_from(text.len()).unwrap());
    }

    pub fn says(&mut self, text: &[u8]) {
        self.streams(Then::Push, text);
    }

    /// It has all of `seen`.
    pub fn acknowledges(&mut self, seen: &Seen) {
        let ends = u32::from(seen.is_fin() || seen.is_syn());
        self.got = seen
            .header
            .sequence
            .get()
            .wrapping_add(u32::try_from(seen.text.len()).unwrap())
            .wrapping_add(ends);
        self.streams(Then::More, &[]);
    }

    pub fn closes(&mut self) {
        self.streams(Then::End, &[]);
        self.next = self.next.wrapping_add(1);
    }

    pub fn resets(&self) {
        self.sends(&self.header(Control::Reset), &[]);
    }

    const fn options() -> SynOptions {
        SynOptions {
            segment: Some(SegmentSize::new(1460)),
            scale: Some(WindowScale::NONE),
            sack: false,
        }
    }

    /// Our SYN, and its answer.
    pub async fn accepts(&mut self) -> Seen {
        let syn = self.hears_one().await;
        assert!(syn.is_syn(), "{syn:?}");
        self.answers(&syn);
        syn
    }

    pub fn answers(&mut self, syn: &Seen) {
        self.ours = syn.header.ports.source;
        self.got = syn.header.sequence.get().wrapping_add(1);
        let header = self.header(Control::Synchronize(Self::options()));
        self.sends(&header, &[]);
        self.next = self.next.wrapping_add(1);
    }

    /// Its SYN from a port of its own, and the end of the handshake; our
    /// SYN,ACK.
    pub async fn connects(&mut self, from: u16) -> Seen {
        let answer = self.knocks(from).await;
        self.streams(Then::More, &[]);
        answer
    }

    pub async fn knocks(&mut self, from: u16) -> Seen {
        self.port = from;
        self.ours = super::HTTP;
        self.next = self.next.wrapping_add(100_000);
        let header = Header {
            acknowledgement: None,
            ..self.header(Control::Synchronize(Self::options()))
        };
        self.sends(&header, &[]);
        self.next = self.next.wrapping_add(1);
        let answer = self.hears_one().await;
        assert!(answer.is_syn(), "{answer:?}");
        self.got = answer.header.sequence.get().wrapping_add(1);
        answer
    }
}
