//! The table, its owner, and the peer's hand.

extern crate std;

use std::vec::Vec;

use oer_portable_time_values::Duration;
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::Operation;
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::dhcp::MessageType;
use oer_protocols_network_wire::ip::{DsField, Dscp, IpProtocol, Ipv4Fields, Ipv4Header};
use oer_protocols_network_wire::tcp::{
    Control, Header, SackBlock, SackBlocks, Segment, SegmentSize, SequenceNumber, SynOptions, Then,
    WindowField, WindowScale, fill_checksum,
};
use oer_protocols_network_wire::transport::Ports;

use super::super::dhcp::{answered, asked};
use super::super::{Dropped, LOCAL, OUR_IP, PEER, PEER_IP, Passes, Port, arp_frame, at, interface};
use crate::tests::ported::NetworkOwner;
use crate::{
    BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionId, ConnectionOptions,
    ConnectionStorage, Connections, CoreBrand, End, Ending, Interface, KeepAlive, LocalNetwork,
    NetworkClaim, NoServer, Progress, Read, Remote, Secret, TcpTerms, Unsent, WindowBlocks,
    claim_with_tcp, with_local_network,
};

pub const SIZE: usize = 1536;
/// Blocks a connection may have unacknowledged.
pub const GIVEN: usize = 4;
/// Blocks of a window.
pub const CELLS: usize = 4;
/// Segments under way at once.
pub const SEGMENTS: usize = 16;
pub const WINDOW: usize = SIZE * CELLS;
pub const POOL: usize = 16;
pub const PLACES: usize = 2;
pub const WAITS: usize = 2;
pub const ANSWERS: usize = 4;
pub const LISTENERS: usize = 2;
pub const PEER_PORT: u16 = 80;
/// The peer's first sequence number: its stream crosses the seam.
pub const IRS: u32 = 0xFFFF_FFF0;
pub const DELAY: u32 = 40;
pub const REST: u32 = 60_000;
pub const PATIENCE: u32 = 100_000;

pub type Storage<'t, B, const SEGMENTS: usize> = ConnectionStorage<
    't,
    'static,
    B,
    SIZE,
    PLACES,
    GIVEN,
    CELLS,
    SEGMENTS,
    WAITS,
    ANSWERS,
    LISTENERS,
>;
pub type Table<'t, B> = &'t mut Connections<'t, 'static, B, SIZE>;
pub type Net<'t, B> =
    NetworkOwner<'static, B, SIZE, 1, 1, 1, 2, POOL, Port, u32, NoServer, Table<'t, B>>;
pub type Here<'n> = LocalNetwork<'n>;

pub const OPTIONS: ConnectionOptions = ConnectionOptions {
    dscp: Dscp::from_field(oer_portable_values_bounded::bits::U8::constant::<0>()),
    coalesce: Coalesce::WhileUnanswered,
    user_timeout: Duration::from_millis(PATIENCE),
    closed_window: ClosedWindow::Forever,
    keep_alive: KeepAlive::Never,
};

/// Every cell of a table.
pub const WHOLE: WindowBlocks = WindowBlocks::new(CELLS).unwrap();

pub const fn terms() -> TcpTerms {
    match TcpTerms::new(Duration::from_millis(DELAY), Duration::from_millis(REST)) {
        Ok(terms) => terms,
        Err(_) => panic!("terms of the test"),
    }
}

/// The memory of one brand: its pool, the right to its core, and its table.
pub fn claims<'t, B: Brand + 't>(
    right: NetworkClaim<B>,
) -> (
    (crate::Pool<'static, B, SIZE, POOL>, CoreBrand<B>),
    Table<'t, B>,
) {
    claims_of::<_, SEGMENTS>(right)
}

fn claims_of<'t, B: Brand + 't, const SEGMENTS: usize>(
    right: NetworkClaim<B>,
) -> (
    (crate::Pool<'static, B, SIZE, POOL>, CoreBrand<B>),
    Table<'t, B>,
) {
    let blocks = std::boxed::Box::leak(std::boxed::Box::new(BlockStorage::<SIZE, POOL>::uninit()));
    let storage: &'t mut Storage<'t, B, SEGMENTS> =
        ConnectionStorage::place(std::boxed::Box::leak(std::boxed::Box::new_uninit()));
    let ((pool, brand), (table, _)) =
        claim_with_tcp(right, blocks, storage, terms(), Secret::new([3, 5]));
    ((pool.plain(), brand), table)
}

pub fn remote() -> Remote {
    Remote {
        address: Ipv4Address::new(PEER_IP),
        port: PEER_PORT,
    }
}

/// A segment of ours as it left, its checksum right.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub header: Header,
    pub text: Vec<u8>,
}

impl Seen {
    /// What a piece of the stream or an acknowledgement ends with.
    pub fn then(&self) -> Then {
        match self.header.control {
            Control::Stream { then, .. } => then,
            other => panic!("a piece of the stream, not {other:?}"),
        }
    }

    pub fn acknowledges(&self) -> u32 {
        self.header.acknowledgement.expect("it acknowledges").get()
    }

    /// What it says is kept past a gap, from `first` on.
    pub fn keeps(&self, first: u32) -> Vec<(u32, u32)> {
        let Control::Stream { sacks, .. } = self.header.control else {
            panic!("a piece of the stream, not {self:?}");
        };
        let place = |number: SequenceNumber| number.get().wrapping_sub(first);
        sacks
            .as_slice()
            .iter()
            .map(|block| (place(block.left), place(block.right)))
            .collect()
    }

    pub fn sequence(&self) -> u32 {
        self.header.sequence.get()
    }

    pub fn is_reset(&self) -> bool {
        self.header.control == Control::Reset
    }
}

pub struct Bench<'t, B> {
    pub net: Net<'t, B>,
    /// In milliseconds.
    pub now: u32,
    pub events: Dropped,
    /// Our port and first sequence number, once a SYN went.
    pub port: u16,
    pub iss: u32,
    /// Where the peer stands: its next number and what it acknowledges.
    pub next: u32,
    pub got: u32,
    pub window: u16,
    pub neighbor: Neighbor,
    /// Whether the peer's SYN permits selective acknowledgements.
    pub selective: Permits,
}

/// Whether a SYN permits selective acknowledgements (RFC 2018, 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permits {
    Sacks,
    None,
}

/// Whether the peer's station answers for its address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Neighbor {
    Answers,
    Silent,
}

pub fn bench(test: impl for<'t, 'n> FnOnce(&mut Bench<'t, Here<'n>>)) {
    bench_on(interface(OUR_IP, 24, None), |b| {
        b.meets();
        test(b);
    });
}

/// The same on `interface`, before anything happened.
pub fn bench_on(interface: Interface, test: impl for<'t, 'n> FnOnce(&mut Bench<'t, Here<'n>>)) {
    bench_over::<SEGMENTS>(interface, test);
}

/// The same over a table whose connections have `SEGMENTS` under way.
pub fn bench_over<const SEGMENTS: usize>(
    interface: Interface,
    test: impl for<'t, 'n> FnOnce(&mut Bench<'t, Here<'n>>),
) {
    with_local_network(|right| {
        let ((pool, brand), table) = claims_of::<_, SEGMENTS>(right);
        let net = NetworkOwner::with_tcp(brand, interface, pool, Port::default(), table);
        let mut bench = Bench::over(net);
        test(&mut bench);
    });
}

/// The frame of a segment from the peer to us.
pub fn frame(header: &Header, text: &[u8]) -> Vec<u8> {
    frame_from(PEER_IP, header, text)
}

/// The same from another address, by the peer's station.
pub fn frame_from(source: [u8; 4], header: &Header, text: &[u8]) -> Vec<u8> {
    let mut segment = std::vec![0; header.length().get()];
    header.write(&mut Writer::new(&mut segment)).unwrap();
    segment.extend_from_slice(text);
    let length = u16::try_from(segment.len()).unwrap();
    let (source, destination) = (Ipv4Address::new(source), Ipv4Address::new(OUR_IP));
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

/// The segment in a frame of ours, if it is one: its checksum is right, and
/// it goes to the peer.
pub fn seen(frame: &[u8]) -> Option<Seen> {
    let (ethernet, packet) = EthernetHeader::parse(frame).unwrap();
    if ethernet.ether_type != EtherType::IPV4 {
        return None;
    }
    let ip = Ipv4Header::parse(packet).unwrap();
    if ip.protocol() != IpProtocol::TCP {
        return None;
    }
    assert_eq!(ethernet.destination, Eui48::new(PEER));
    let length = u16::try_from(ip.payload().len()).unwrap();
    let pseudo = ipv4_pseudo_header(ip.source(), ip.destination(), IpProtocol::TCP, length);
    let sum = Checksum::new().with(&pseudo).with(ip.payload());
    assert!(sum.verifies(), "our checksum is right");
    let segment = Segment::parse(ip.payload()).unwrap();
    Some(Seen {
        header: segment.fields,
        text: segment.text.to_vec(),
    })
}

impl<'t, B> Bench<'t, B> {
    pub fn over(net: Net<'t, B>) -> Self {
        Self {
            net,
            now: 0,
            events: Dropped::default(),
            port: 0,
            iss: 0,
            next: IRS,
            got: 0,
            window: 0xFFFF,
            neighbor: Neighbor::Answers,
            selective: Permits::None,
        }
    }
}

impl<B: core::fmt::Debug> Bench<'_, B> {
    /// The peer's station address is known, as if it had just asked for ours.
    pub fn meets(&mut self) {
        let frame = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        self.net.input(at(self.now), &frame, &mut self.events);
        self.all();
    }

    /// A DHCP server leases `address`: each message the client sends now has
    /// its answer, a REQUEST of a rejoin `rejoin`.
    pub fn leases(&mut self, epoch: u64, rejoin: MessageType, address: [u8; 4]) {
        self.net.port_mut().up = Some(epoch);
        self.net.observe_link(at(self.now));
        let mut offered = false;
        for _ in 0..8 {
            self.now += 50;
            self.net.tick(at(self.now), &mut self.events);
            let mut passes = Passes::default();
            while let Some(demand) = self.net.poll_demand(at(self.now)) {
                passes.one();
                self.net
                    .transmit(
                        at(self.now),
                        demand.grant(),
                        super::super::unproduced,
                        |_| true,
                        &(),
                    )
                    .unwrap();
            }
            let sent = core::mem::take(&mut self.net.port_mut().sent);
            for (kind, xid) in sent.iter().filter_map(|frame| asked(frame)) {
                let answer = match kind {
                    MessageType::Discover => {
                        offered = true;
                        MessageType::Offer
                    }
                    MessageType::Request if offered => MessageType::Ack,
                    _ => rejoin,
                };
                let frame = answered(answer, xid, address);
                self.net.input(at(self.now), &frame, &mut self.events);
            }
        }
    }

    /// Everything that may go now, goes.
    pub fn all(&mut self) -> Vec<Seen> {
        let mut passes = Passes::default();
        self.net.tick(at(self.now), &mut self.events);
        while let Some(demand) = self.net.poll_demand(at(self.now)) {
            passes.one();
            let sent = self.net.transmit(
                at(self.now),
                demand.grant(),
                super::super::unproduced,
                |_| true,
                &(),
            );
            match sent {
                Ok(_) => {}
                Err(Unsent::NoBuffer | Unsent::SlotTooShort) => break,
                Err(other) => panic!("a segment that is ready can be written: {other:?}"),
            }
            let asked = self.net.port_mut().sent.last().is_some_and(|frame| {
                let (ethernet, _) = EthernetHeader::parse(frame).unwrap();
                ethernet.ether_type == EtherType::ARP
                    && ethernet.destination == Eui48::new([0xFF; 6])
            });
            if asked && self.neighbor == Neighbor::Answers {
                let answer = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
                self.net.input(at(self.now), &answer, &mut self.events);
            }
        }
        self.net
            .port_mut()
            .sent
            .drain(..)
            .filter_map(|frame| seen(&frame))
            .collect()
    }

    /// The one segment that goes now.
    pub fn one(&mut self) -> Seen {
        let mut all = self.all();
        assert_eq!(all.len(), 1, "one segment: {all:?}");
        all.remove(0)
    }

    pub fn none(&mut self) {
        assert_eq!(self.all(), []);
    }

    /// `millis` pass, a deadline at a time, and nothing goes meanwhile.
    pub fn quiet(&mut self, millis: u32) {
        let sent = self.pass(millis);
        assert_eq!(sent, [], "nothing goes in {millis} ms");
    }

    /// `millis` pass, a deadline at a time: what went, and when.
    pub fn pass(&mut self, millis: u32) -> Vec<(u32, Seen)> {
        let end = self.now + millis;
        let mut sent = Vec::new();
        let mut passes = Passes::default();
        loop {
            passes.one();
            let next = self.net.poll_deadline().map_or(end, |next| {
                u32::try_from(next.as_micros().div_ceil(1000)).unwrap_or(end)
            });
            self.now = next.clamp(self.now, end);
            let now = self.now;
            sent.extend(self.all().into_iter().map(|seen| (now, seen)));
            if self.now == end {
                return sent;
            }
        }
    }

    /// The next segment, and when it goes: two minutes are waited at most.
    pub fn next_sent(&mut self) -> (u32, Seen) {
        for _ in 0..1200 {
            let mut sent = self.pass(100);
            if !sent.is_empty() {
                assert_eq!(sent.len(), 1, "{sent:?}");
                return sent.remove(0);
            }
        }
        panic!("nothing went for two minutes");
    }

    pub fn peers(&self, control: Control) -> Header {
        Header {
            ports: Ports {
                source: PEER_PORT,
                destination: self.port,
            },
            sequence: SequenceNumber::new(self.next),
            acknowledgement: Some(SequenceNumber::new(self.got)),
            window: WindowField::new(self.window),
            control,
        }
    }

    pub fn stream(&self, then: Then) -> Header {
        self.peers(Control::Stream {
            then,
            sacks: SackBlocks::NONE,
        })
    }

    pub fn hears(&mut self, header: &Header, text: &[u8]) {
        self.net
            .input(at(self.now), &frame(header, text), &mut self.events);
    }

    /// The peer acknowledges `octets` more of ours.
    pub fn acknowledges(&mut self, octets: u32) {
        self.got = self.got.wrapping_add(octets);
        self.hears(&self.stream(Then::More), &[]);
    }

    /// The peer has all before `una` octets of our stream, and keeps `kept`
    /// past it.
    pub fn keeps(&mut self, una: usize, kept: &[(usize, usize)]) {
        let place =
            |at: usize| SequenceNumber::new(self.iss.wrapping_add(1).wrapping_add(at as u32));
        let mut sacks = SackBlocks::NONE;
        for &(from, to) in kept {
            let block = SackBlock {
                left: place(from),
                right: place(to),
            };
            sacks.push(block).unwrap();
        }
        self.got = place(una).get();
        let then = Then::More;
        let header = self.peers(Control::Stream { then, sacks });
        self.hears(&header, &[]);
    }

    /// The segments that go now, by their place in our stream.
    pub fn goes(&mut self) -> Vec<(usize, usize)> {
        let first = self.iss.wrapping_add(1);
        self.all()
            .iter()
            .filter(|seen| !seen.text.is_empty())
            .map(|seen| {
                let from = seen.sequence().wrapping_sub(first) as usize;
                (from, from + seen.text.len())
            })
            .collect()
    }

    /// The peer's next text.
    pub fn says(&mut self, text: &[u8]) {
        self.hears(&self.stream(Then::Push), text);
        self.next = self.next.wrapping_add(u32::try_from(text.len()).unwrap());
    }

    /// The peer's FIN.
    pub fn closes(&mut self) {
        self.hears(&self.stream(Then::End), &[]);
        self.next = self.next.wrapping_add(1);
    }

    pub fn connects(&mut self) -> ConnectionId<B> {
        self.connects_with(OPTIONS)
    }

    pub fn connects_with(&mut self, options: ConnectionOptions) -> ConnectionId<B> {
        self.net
            .connect(at(self.now), remote(), options, WHOLE)
            .expect("there is a place")
    }

    /// Our SYN goes: the peer learns our port and number.
    pub fn syn(&mut self) -> Seen {
        let syn = self.one();
        self.port = syn.header.ports.source;
        self.iss = syn.sequence();
        self.got = self.iss.wrapping_add(1);
        syn
    }

    pub fn syn_options(&self) -> SynOptions {
        SynOptions {
            segment: SegmentSize::new(1460),
            scale: Some(WindowScale::NONE),
            sack: self.selective == Permits::Sacks,
        }
    }

    /// The peer accepts, and we acknowledge.
    pub fn accepts(&mut self, options: SynOptions) {
        self.hears(&self.peers(Control::Synchronize(options)), &[]);
        self.next = self.next.wrapping_add(1);
        let last = self.one();
        assert_eq!(
            (last.sequence(), last.acknowledges(), last.then()),
            (self.got, self.next, Then::More)
        );
        assert!(last.text.is_empty());
    }

    /// A connection in ESTABLISHED.
    pub fn open(&mut self) -> ConnectionId<B> {
        self.open_with(OPTIONS)
    }

    pub fn open_with(&mut self, options: ConnectionOptions) -> ConnectionId<B> {
        let id = self.connects_with(options);
        self.syn();
        self.accepts(self.syn_options());
        id
    }

    /// We give `text` in one block.
    pub fn gives(&mut self, id: &ConnectionId<B>, text: &[u8]) {
        let mut block = self.net.pool().take().unwrap();
        block.fill(text).unwrap();
        self.net.write(at(self.now), id, block).unwrap();
    }

    /// Everything there is to read, given back.
    pub fn reads(&mut self, id: &ConnectionId<B>) -> Vec<u8> {
        let mut octets = Vec::new();
        while let Read::Text(text) = self.net.read(id).unwrap() {
            octets.extend_from_slice(text.octets());
            self.net.pool().give(text.into_block());
        }
        octets
    }

    pub fn ended(&self, id: &ConnectionId<B>) -> Option<Ending> {
        match self.net.progress(id) {
            Progress::Ended(End { ending, .. }) => Some(ending),
            Progress::Opening | Progress::Open { .. } => None,
        }
    }

    pub fn acknowledged(&self, id: &ConnectionId<B>) -> u64 {
        match self.net.progress(id) {
            Progress::Ended(End { acknowledged, .. }) | Progress::Open { acknowledged, .. } => {
                acknowledged.get()
            }
            Progress::Opening => 0,
        }
    }

    pub fn free(&mut self) -> usize {
        self.net.pool().free()
    }
}

/// `length` octets that tell where they are.
pub fn text(from: usize, length: usize) -> Vec<u8> {
    (from..from + length)
        .map(|at| (at as u8).wrapping_mul(37) ^ (at >> 8) as u8)
        .collect()
}
