extern crate std;

use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::IpProtocol;
use std::vec;
use std::vec::Vec;

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header, udp_field};
use oer_protocols_network_wire::ip::{DsField, Dscp, Ipv4Fields, Ipv4Header};
use oer_protocols_network_wire::transport::{Ports, UdpHeader};

use self::ported::{CommandState, NetworkOwner};
use crate::{
    Block, BlockStorage, Brand, Class, Core, CoreBrand, Evicted, Eviction, Group, Hears, Interface,
    Ipv4, Ipv4Refused, LoansRefused, LocalNetwork, MembershipStorage, Memberships, Mtu, NetEvent,
    NetworkClaim, NoGroups, NoNames, NoServer, NoTcp, NotLent, OpenRefused, Outcome, Pool,
    PrefixLength, Remote, SendRefusal, Unsent, claim, with_local_network,
};
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, FramePort, Lent, More, Priority, Slot, Way,
};

/// Longer than any of these tests: what a work's age does has tests of its own.
pub(crate) const AGE: crate::Age = match crate::Age::new(Duration::from_secs(86400)) {
    Some(age) => age,
    None => panic!("it is some time"),
};
const SIZE: usize = 1536;
const BLOCKS: usize = 8;
const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const MOVED: [u8; 6] = [2, 0, 0, 0, 0, 3];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const PEER_IP: [u8; 4] = [192, 0, 2, 2];
const GATEWAY: [u8; 4] = [192, 0, 2, 254];

/// A declared work's tag in these tests: a number each test chooses.
type Stack<'n, B, G = NoGroups> =
    NetworkOwner<'n, B, SIZE, 2, 2, 2, 2, Port, u32, NoServer, NoTcp, NoNames, G>;
type Hearing<'n, B> = Stack<'n, B, Memberships<'n>>;
type Small<'n, B> = NetworkOwner<'n, B, SIZE, 1, 1, 1, 2, Port, u32>;
type Blocks<'n, B> = Pool<'n, B, SIZE>;

#[derive(Default)]
struct Dropped(Vec<NetEvent>);

impl EventSink<NetEvent> for Dropped {
    fn event(&mut self, event: NetEvent) {
        self.0.push(event);
    }
}

/// A way the tests' port misbehaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PortFault {
    /// Has no room.
    Full,
    /// Keeps no buffer it is asked to.
    KeepsNothing,
    /// Writes every frame into one buffer it keeps.
    KeepsBuffer,
}

/// The faults a port has, a set of [`PortFault`]s.
#[derive(Clone, Copy, Debug, Default)]
struct PortFaults(u8);

impl PortFaults {
    fn inject(&mut self, fault: PortFault) {
        self.0 |= 1 << fault as u8;
    }

    fn clear(&mut self, fault: PortFault) {
        self.0 &= !(1 << fault as u8);
    }

    fn has(self, fault: PortFault) -> bool {
        self.0 & (1 << fault as u8) != 0
    }
}

/// The tests' port: what it accepted, and how it misbehaves on demand.
#[derive(Default)]
struct Port {
    /// How it misbehaves.
    faults: PortFaults,
    /// Its buffers are this short.
    room: Option<usize>,
    /// Something waits, by the core's word, since a buffer was lent last.
    raised: bool,
    /// What became of each buffer that was lent.
    answers: Vec<Answer>,
    sent: Vec<Vec<u8>>,
    /// The link's epoch while it is up.
    up: Option<u64>,
    /// Frames to take, each held as said.
    received:
        std::collections::VecDeque<(Vec<u8>, oer_protocols_network_contracts_ethernet::Holding)>,
    buffer: Option<Vec<u8>>,
}

/// A frame the tests' port lent, in its own octets.
#[derive(Debug)]
struct Held(Vec<u8>);

impl oer_protocols_network_contracts_ethernet::EthernetFrame for Held {
    fn view(
        &mut self,
    ) -> Result<
        oer_protocols_network_contracts_ethernet::EthernetFrameView<'_>,
        oer_protocols_network_contracts_ethernet::FrameLengthError,
    > {
        let (header, payload) = EthernetHeader::parse(&self.0).map_err(|_| {
            oer_protocols_network_contracts_ethernet::FrameLengthError::OutsideStorage
        })?;
        Ok(
            oer_protocols_network_contracts_ethernet::EthernetFrameView {
                destination: header.destination,
                source: header.source,
                ether_type: header.ether_type,
                payload,
            },
        )
    }
}

impl oer_protocols_network_contracts_ethernet::PortWakes for Port {
    fn register(&mut self, _: &mut core::task::Context<'_>) -> core::task::Poll<()> {
        if self.received.is_empty() {
            core::task::Poll::Pending
        } else {
            core::task::Poll::Ready(())
        }
    }
}

impl oer_protocols_network_contracts_ethernet::FrameSource for Port {
    const BRINGER: oer_protocols_network_contracts_ethernet::Bringer =
        oer_protocols_network_contracts_ethernet::Bringer::TakesTheHart;
    type Held = Held;
    type CopyPlace = oer_protocols_network_contracts_ethernet::NoPlace;

    fn take_places(&mut self, _: impl FnMut() -> Option<Self::CopyPlace>) {}

    fn poll_home(
        &mut self,
        _: &mut core::task::Context<'_>,
        _: impl FnMut(Self::CopyPlace),
    ) -> core::task::Poll<()> {
        core::task::Poll::Ready(())
    }

    fn take_frame(
        &mut self,
        read: impl FnOnce(
            oer_protocols_network_contracts_ethernet::EthernetFrameView<'_>,
            oer_protocols_network_contracts_ethernet::Holding,
        ) -> oer_protocols_network_contracts_ethernet::Keep,
    ) -> oer_protocols_network_contracts_ethernet::Taken<Held> {
        use oer_protocols_network_contracts_ethernet::{EthernetFrame, Holding, Keep, Taken};
        let Some((bytes, holding)) = self.received.pop_front() else {
            return Taken::Empty;
        };
        let mut held = Held(bytes);
        let Ok(view) = held.view() else {
            return Taken::Read;
        };
        let keep = read(view, holding);
        if keep == Keep::Keep
            && holding == Holding::Lendable
            && !self.faults.has(PortFault::KeepsNothing)
        {
            Taken::Kept(held)
        } else {
            Taken::Read
        }
    }

    fn link(&self) -> oer_protocols_network_contracts_ethernet::LinkSnapshot {
        self.up.map_or(
            oer_protocols_network_contracts_ethernet::LinkSnapshot::DOWN,
            |epoch| oer_protocols_network_contracts_ethernet::LinkSnapshot {
                state: oer_protocols_network_contracts_ethernet::LinkState::Up,
                epoch,
                changes: 0,
            },
        )
    }
}

/// The octets of a buffer: more than any frame of the tests has.
const BUFFER: usize = 2048;

impl FramePort for Port {
    const STATIONS: usize = 0;
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.raised = true;
        Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        if !self.raised || self.faults.has(PortFault::Full) {
            return Lent::None;
        }
        self.raised = false;
        let room = self.room.unwrap_or(BUFFER);
        let mut place = self.buffer.take().unwrap_or_default();
        place.resize(room, 0);
        let mut slot = Slot::new(&mut place);
        let answer = write(Asked::ANY, &mut slot);
        if self.faults.has(PortFault::KeepsBuffer) {
            self.buffer = Some(place.clone());
        }
        self.answers.push(answer);
        if let Answer::Written { frame, more } = answer {
            place.truncate(frame.octets());
            self.sent.push(place);
            self.raised = more != More::NONE;
        }
        Lent::One
    }
}

fn at(millis: u32) -> Instant {
    Instant::from_micros(u64::from(millis) * 1000)
}

fn interface(address: [u8; 4], prefix: usize, gateway: Option<[u8; 4]>) -> Interface {
    Interface::new(
        Eui48::new(LOCAL),
        Ipv4::new(
            Ipv4Address::new(address),
            PrefixLength::new(prefix).unwrap(),
            gateway.map(Ipv4Address::new),
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    )
}

/// The datagram that arrived.
pub(crate) fn datagram<B, const SIZE: usize>(
    arrival: crate::Arrival<'_, B, SIZE>,
) -> crate::Datagram<'_, B, SIZE> {
    match arrival {
        crate::Arrival::Datagram(datagram) => datagram,
        crate::Arrival::Undelivered(word) => panic!("a word came: {word:?}"),
    }
}

fn best_effort() -> Dscp {
    Dscp::default()
}

/// The pool and the core's right of `right`'s brand, over storage of its own.
fn claimed<'n, B: Brand>(right: NetworkClaim<B>) -> (Blocks<'n, B>, CoreBrand<B>) {
    let (pool, brand, []) = grouped(right, []);
    (pool, brand)
}

/// The size of a datagram of so many octets.
fn octets(octets: usize) -> crate::DatagramSize {
    crate::DatagramSize::new(octets).unwrap()
}

/// [`claimed`], with a group for each of `limits`.
fn grouped<'n, B: Brand, const NAMED: usize>(
    right: NetworkClaim<B>,
    limits: [usize; NAMED],
) -> (Blocks<'n, B>, CoreBrand<B>, [Group<B>; NAMED]) {
    let (pool, brand) = claim(
        right,
        std::boxed::Box::leak(std::boxed::Box::new(BlockStorage::<SIZE, BLOCKS>::uninit())),
    );
    let (pool, groups) = pool.groups(limits);
    (pool.plain(), brand, groups)
}

/// A world of one owner, of a brand of its own, on `interface`.
fn run(interface: Interface, test: impl for<'n> FnOnce(&mut Stack<'n, LocalNetwork<'n>>)) {
    run_with_group(interface, 0, |stack, _| test(stack));
}

/// [`run`], where the sockets may be in `PLACES` groups of hosts, counted for each.
fn run_hearing<const PLACES: usize>(test: impl for<'n> FnOnce(&mut Hearing<'n, LocalNetwork<'n>>)) {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let places =
            std::boxed::Box::leak(std::boxed::Box::new(MembershipStorage::<PLACES>::new()));
        let brand = brand.with_groups(places.places());
        let interface = interface(OUR_IP, 24, Some(GATEWAY));
        test(&mut NetworkOwner::new(
            brand,
            interface,
            pool,
            Port::default(),
        ));
    });
}

/// [`run`], with a group of at most `limit` blocks.
fn run_with_group(
    interface: Interface,
    limit: usize,
    test: impl for<'n> FnOnce(&mut Stack<'n, LocalNetwork<'n>>, Group<LocalNetwork<'n>>),
) {
    with_local_network(|right| {
        let (pool, brand, [group]) = grouped(right, [limit]);
        let mut stack = NetworkOwner::new(brand, interface, pool, Port::default());
        test(&mut stack, group);
    });
}

/// A world of one socket, one place, one receive slot and two neighbors.
fn run_small(test: impl for<'n> FnOnce(&mut Small<'n, LocalNetwork<'n>>)) {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        test(&mut NetworkOwner::new(
            brand,
            interface(OUR_IP, 24, None),
            pool,
            Port::default(),
        ));
    });
}

macro_rules! world {
    ($test:expr) => {{
        run(interface(OUR_IP, 24, Some(GATEWAY)), $test);
    }};
}

macro_rules! world_on {
    ($interface:expr, $test:expr) => {{
        run($interface, $test);
    }};
}

macro_rules! small {
    ($test:expr) => {{
        run_small($test);
    }};
}

/// More pieces of work than any core of these tests holds at once, and more
/// passes than any of them takes to have none left.
const MANY: usize = 256;

/// `walk`, which ends: past [`MANY`] items the test fails at once, before
/// what collects them takes the machine's memory.
fn finite<T>(walk: impl Iterator<Item = T>) -> impl Iterator<Item = T> {
    let mut passes = Passes::default();
    walk.inspect(move |_| passes.one())
}

/// The passes of a loop that ends: past [`MANY`] the test fails.
#[derive(Default)]
struct Passes(usize);

impl Passes {
    fn one(&mut self) {
        self.0 += 1;
        assert!(self.0 <= MANY, "the core never runs out of work");
    }
}

fn peer() -> Remote {
    Remote {
        address: Ipv4Address::new(PEER_IP),
        port: 7,
    }
}

fn arp_frame(operation: Operation, sender: ([u8; 6], [u8; 4]), target: [u8; 4]) -> Vec<u8> {
    let mut frame = EthernetHeader {
        destination: if operation == Operation::Request {
            Eui48::new([0xFF; 6])
        } else {
            Eui48::new(LOCAL)
        },
        source: Eui48::new(sender.0),
        ether_type: EtherType::ARP,
    }
    .to_bytes()
    .to_vec();
    let mut packet = [0; arp::PACKET_LEN];
    Arp {
        operation,
        sender_hardware: Eui48::new(sender.0),
        sender_protocol: Ipv4Address::new(sender.1),
        target_hardware: Eui48::new(LOCAL),
        target_protocol: Ipv4Address::new(target),
    }
    .write(&mut packet)
    .unwrap();
    frame.extend_from_slice(&packet);
    frame
}

fn udp_frame(source_port: u16, destination_port: u16, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(8 + data.len()).unwrap();
    let unfilled = UdpHeader {
        ports: Ports {
            source: source_port,
            destination: destination_port,
        },
        length,
        checksum: 0,
    };
    let pseudo = ipv4_pseudo_header(
        Ipv4Address::new(PEER_IP),
        Ipv4Address::new(OUR_IP),
        IpProtocol::UDP,
        length,
    );
    let checksum = udp_field(pseudo.with(&unfilled.to_bytes()).with(data).finish());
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
            protocol: IpProtocol::UDP,
            source: Ipv4Address::new(PEER_IP),
            destination: Ipv4Address::new(OUR_IP),
        }
        .to_bytes(),
    );
    frame.extend_from_slice(
        &UdpHeader {
            checksum,
            ..unfilled
        }
        .to_bytes(),
    );
    frame.extend_from_slice(data);
    frame
}

fn filled<'n, B>(pool: &mut Blocks<'n, B>, data: &[u8]) -> Block<'n, B, SIZE> {
    let mut block = pool.take().unwrap();
    block.fill(data).unwrap();
    block
}

/// The fill of a test whose work no producer declared: only a declared
/// work's frame calls it.
fn unproduced<T>(
    _: crate::WorkId,
    _: T,
    _: &mut crate::Payload<'_>,
) -> Result<(), crate::Declined> {
    panic!("no work of this test is a producer's")
}

/// Send the next ready work.
fn send_next<B, G: Hears>(stack: &mut Stack<'_, B, G>, now: Instant) -> Result<(), Unsent> {
    let demand = stack.poll_demand(now).unwrap();
    // No declared work: no producer's outcome comes with the frame.
    stack
        .transmit(now, demand.grant(), unproduced, |_| true, &())
        .map(|_| ())
}

/// Learn the peer through its own request for us.
fn knows_peer<B>(stack: &mut Stack<'_, B>) {
    let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
    stack.input(at(0), &request, &mut ());
    send_next(stack, at(0)).unwrap();
    stack.port_mut().sent.clear();
}

fn finished(state: CommandState) -> Outcome {
    match state {
        CommandState::Finished(outcome) => outcome,
        other => panic!("{other:?}"),
    }
}

fn running(state: CommandState) -> crate::WorkId {
    match state {
        CommandState::Running(command) => command,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_interface_has_an_address_and_an_mtu_that_can_be() {
    let ours = Ipv4Address::new(OUR_IP);
    let abroad = Ipv4Address::new([198, 51, 100, 1]);
    let prefix = PrefixLength::constant::<24>();
    assert_eq!(
        Ipv4::new(ours, prefix, Some(abroad)),
        Err(Ipv4Refused::Gateway)
    );
    assert_eq!(Mtu::new(67), None);
    assert!(Mtu::new(68).is_some());
    assert_eq!(Mtu::new(1_500), Some(Mtu::ETHERNET));
    assert_eq!(Mtu::new(1_501), None);
}

#[test]
fn a_datagram_to_an_unknown_neighbor_holds_a_block_and_no_port_room() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"hello");
        let _command = stack.send(at(0), &socket, peer(), block).unwrap();
        assert_eq!(stack.pool().free(), BLOCKS - 1);
        let demand = stack.poll_demand(at(0)).unwrap();
        assert_eq!(demand.ready().class, Class::Control);
        stack
            .transmit(at(0), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let (header, payload) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!(header.destination, Eui48::new([0xFF; 6]));
        let asked = Arp::parse(payload).unwrap().unwrap();
        assert_eq!(asked.operation, Operation::Request);
        assert_eq!(asked.target_protocol, Ipv4Address::new(PEER_IP));
        assert!(stack.poll_demand(at(0)).is_none(), "nothing to send yet");
    });
}

#[test]
fn a_reply_releases_the_datagram_and_its_frame_is_whole() {
    world!(|stack| {
        let dscp = Dscp::new(46).unwrap();
        let socket = stack.open(5000, dscp).unwrap();
        let block = filled(stack.pool(), b"hello");
        let command = stack.send(at(0), &socket, peer(), block).unwrap();
        send_next(stack, at(0)).unwrap();
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
        stack.input(at(1), &reply, &mut ());
        let demand = stack.poll_demand(at(1)).unwrap();
        assert_eq!(demand.ready().class, Class::Data);
        assert_eq!(demand.ready().peer, Eui48::new(PEER));
        assert_eq!(demand.ready().flow, Some(socket.flow()));
        assert_eq!(demand.ready().dscp, dscp);
        stack
            .transmit(at(1), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let frame = &stack.port_mut().sent[1];
        let (ethernet, payload) = EthernetHeader::parse(frame).unwrap();
        assert_eq!(
            (ethernet.destination, ethernet.source),
            (Eui48::new(PEER), Eui48::new(LOCAL))
        );
        let packet = Ipv4Header::parse(payload).unwrap();
        assert!(Checksum::new().with(&payload[..20]).verifies());
        assert_eq!(packet.destination().octets(), PEER_IP);
        assert_eq!(packet.dscp(), dscp);
        let (udp, data) = UdpHeader::parse(packet.payload()).unwrap();
        assert_eq!(data, b"hello");
        assert_eq!((udp.ports.source, udp.ports.destination), (5000, 7));
        let pseudo = ipv4_pseudo_header(
            Ipv4Address::new(OUR_IP),
            Ipv4Address::new(PEER_IP),
            IpProtocol::UDP,
            udp.length,
        );
        assert!(pseudo.with(packet.payload()).verifies());
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
        assert_eq!(stack.pool().free(), BLOCKS);
    });
}

#[test]
fn a_datagram_beyond_the_network_goes_through_the_gateway() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"far");
        let far = Remote {
            address: Ipv4Address::new([198, 51, 100, 1]),
            port: 7,
        };
        let _command = stack.send(at(0), &socket, far, block).unwrap();
        send_next(stack, at(0)).unwrap();
        let (_, payload) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!(
            Arp::parse(payload).unwrap().unwrap().target_protocol,
            Ipv4Address::new(GATEWAY)
        );
    });
}

#[test]
fn no_route_refuses_and_returns_the_block() {
    world_on!(interface(OUR_IP, 24, None), |stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"far");
        let far = Remote {
            address: Ipv4Address::new([198, 51, 100, 1]),
            port: 7,
        };
        let refused = stack.send(at(0), &socket, far, block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoRoute);
        assert_eq!(refused.block.octets(), b"far");
    });
}

/// RFC 1122, 3.2.1.3: none of these is a host, so the router is not given them either.
#[test]
fn what_is_no_host_is_refused_beside_a_router() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        for address in [[0, 0, 0, 0], [127, 0, 0, 1], [192, 0, 2, 0], [240, 0, 0, 1]] {
            let block = filled(stack.pool(), b"nowhere");
            let to = Remote {
                address: Ipv4Address::new(address),
                port: 7,
            };
            let refused = stack.send(at(0), &socket, to, block).unwrap_err();
            assert_eq!(refused.reason, SendRefusal::NoRoute, "{address:?}");
            stack.pool().give(refused.block);
            assert_eq!(stack.poll_demand(at(0)), None, "nobody is asked");
        }
        let block = filled(stack.pool(), b"to all");
        let all = Remote {
            address: Ipv4Address::BROADCAST,
            port: 7,
        };
        stack.send(at(0), &socket, all, block).unwrap();
    });
}

#[test]
fn a_refused_frame_moves_nothing_and_its_outcome_waits_for_acceptance() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"hello");
        let command = stack.send(at(1), &socket, peer(), block).unwrap();
        stack.port_mut().faults.inject(PortFault::Full);
        assert_eq!(send_next(stack, at(1)), Err(Unsent::NoBuffer));
        assert_eq!(
            stack.pool().free(),
            BLOCKS - 1,
            "the data stays with the core"
        );
        let command = running(stack.take_result(command));
        stack.port_mut().faults.clear(PortFault::Full);
        send_next(stack, at(2)).unwrap();
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
    });
}

/// The port hears with each frame whether another may go, and the one that may comes back.
#[test]
fn a_frame_says_whether_more_waits() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        for data in [b"one", b"two"] {
            let block = filled(stack.pool(), data);
            let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        }
        stack.port_mut().answers.clear();
        let mut next = stack.poll_demand(at(1)).map(crate::Demand::grant);
        while let Some(demand) = next {
            let sent = stack.transmit(at(1), demand, unproduced, |_| true, &());
            next = sent.unwrap().goes_next;
        }
        let more: Vec<_> = stack
            .port()
            .answers
            .iter()
            .map(|answer| match answer {
                Answer::Written { more, .. } => Some(*more),
                Answer::Unused => None,
            })
            .collect();
        assert_eq!(more, [Some(More::of(1)), Some(More::NONE)]);
    });
}

/// How many the port hears of are those of the socket whose turn is next: what another has is told as
/// its turn comes.
#[test]
fn a_frame_says_how_many_the_next_ones_socket_has() {
    world!(|stack| {
        knows_peer(stack);
        let sockets = [5000, 5001].map(|port| stack.open(port, best_effort()).unwrap());
        for (socket, waits) in sockets.iter().zip([2, 1]) {
            for _ in 0..waits {
                let block = filled(stack.pool(), b"one");
                let _command = stack.send(at(1), socket, peer(), block).unwrap();
            }
        }
        stack.port_mut().answers.clear();
        for left in (0..3).rev() {
            send_next(stack, at(1)).unwrap();
            let Some(Answer::Written { more, .. }) = stack.port().answers.last() else {
                panic!("a frame went");
            };
            // The turn goes round: one of the first, the other's one, the first's last.
            assert_eq!(more.frames(), [0, 1, 1][left], "{left} wait");
        }
    });
}

/// A work that was raised may end before its buffer comes: the buffer goes back unused, and the
/// port lends none until something waits again.
#[test]
fn a_buffer_for_what_no_longer_waits_goes_back_unused() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"gone");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        let expected = stack.raise(at(1), |_| true, &());
        assert!(expected.is_some());
        let _closed = stack.close(socket).unwrap();
        stack.port_mut().answers.clear();
        let mut publish = || stack.publish(at(1), None, unproduced, |_| true, &());
        assert_eq!(publish(), Err(Unsent::NothingWaits));
        assert_eq!(publish(), Err(Unsent::NoBuffer));
        assert_eq!(stack.port().answers, [Answer::Unused]);
    });
}

/// Without a buffer what is expected stays so; a buffer that came back without its frame leaves nothing expected, so
/// that nobody asks for a work again that ended.
#[test]
fn what_did_not_go_is_expected_no_more_unless_no_buffer_came() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        for _ in 0..2 {
            let block = filled(stack.pool(), b"hello");
            let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        }
        let mut next = stack.raise(at(1), |_| true, &());
        stack.port_mut().faults.inject(PortFault::Full);
        let mut publish = |stack: &mut Stack<'_, _>| {
            let sent = stack.publish_next(at(1), &mut next, unproduced, |_| true, &());
            (sent.map(|_| ()), next.is_some())
        };
        assert_eq!(publish(stack), (Err(Unsent::NoBuffer), true));
        stack.port_mut().faults.clear(PortFault::Full);
        stack.port_mut().room = Some(10);
        assert_eq!(publish(stack), (Err(Unsent::SlotTooShort), false));
        let _raised = stack.raise(at(1), |_| true, &());
        stack.port_mut().room = None;
        assert_eq!(publish(stack), (Ok(()), false));
    });
}

#[test]
fn an_accepted_frame_is_never_offered_again() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"once");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        send_next(stack, at(1)).unwrap();
        assert!(stack.poll_demand(at(1)).is_none());
        assert_eq!(stack.port_mut().sent.len(), 1);
    });
}

#[test]
fn a_failed_fill_is_its_own_cause_and_the_port_goes_on() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"hello");
        let command = stack.send(at(1), &socket, peer(), block).unwrap();
        stack.port_mut().room = Some(10);
        assert_eq!(send_next(stack, at(1)), Err(Unsent::SlotTooShort));
        assert_eq!(finished(stack.take_result(command)), Outcome::Rejected);
        assert!(stack.poll_demand(at(1)).is_none(), "not offered again");
        assert_eq!(stack.pool().free(), BLOCKS);
        stack.port_mut().room = None;
        let block = filled(stack.pool(), b"after");
        let command = stack.send(at(1), &socket, peer(), block).unwrap();
        send_next(stack, at(1)).unwrap();
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
    });
}

#[test]
fn a_grant_of_a_reply_cannot_answer_a_later_asker() {
    world!(|stack| {
        let first = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(0), &first, &mut ());
        let stale = stack.poll_demand(at(0)).unwrap().grant();
        let again = stack.poll_demand(at(0)).unwrap();
        stack
            .transmit(at(0), again.grant(), unproduced, |_| true, &())
            .unwrap();
        let second = arp_frame(Operation::Request, (MOVED, [192, 0, 2, 3]), OUR_IP);
        stack.input(at(0), &second, &mut ());
        assert_eq!(
            stack.transmit(at(0), stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert_eq!(stack.port_mut().sent.len(), 1);
    });
}

#[test]
fn a_grant_stays_stale_however_often_its_place_is_used() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"first");
        let command = stack.send(at(1), &socket, peer(), block).unwrap();
        let stale = stack.demands(at(1), &()).next().unwrap().grant();
        send_next(stack, at(1)).unwrap();
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
        // Past any 16-bit generation.
        for _ in 0..70_000 {
            let block = filled(stack.pool(), b"later");
            let command = stack.send(at(1), &socket, peer(), block).unwrap();
            send_next(stack, at(1)).unwrap();
            assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
            stack.port_mut().sent.clear();
        }
        let block = filled(stack.pool(), b"waiting");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        assert_eq!(
            stack.transmit(at(1), stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert!(stack.port_mut().sent.is_empty());
    });
}

#[test]
fn a_changed_neighbor_reaches_a_datagram_that_waits() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        let moved = arp_frame(Operation::Reply, (MOVED, PEER_IP), OUR_IP);
        stack.input(at(2), &moved, &mut ());
        let demand = stack.poll_demand(at(2)).unwrap();
        assert_eq!(demand.ready().peer, Eui48::new(MOVED));
        stack
            .transmit(at(2), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let (header, _) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!(header.destination, Eui48::new(MOVED));
    });
}

/// An expired neighbor that no work needs is not asked again: a turn asks
/// only for what some work goes through.
#[test]
fn a_neighbor_that_expires_with_no_work_is_not_asked_again() {
    world!(|stack| {
        knows_peer(stack);
        let _socket = stack.open(5000, best_effort()).unwrap();
        let later = at(0).saturating_add(Duration::from_secs(61));
        stack.tick(later, &mut ());
        assert!(stack.poll_demand(later).is_none(), "no request is owed");
        assert!(stack.port().sent.is_empty());
    });
}

#[test]
fn a_neighbor_that_expires_under_a_datagram_is_asked_again() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let command = stack.send(at(1), &socket, peer(), block).unwrap();
        let stale = stack.demands(at(1), &()).next().unwrap().grant();
        let later = at(0).saturating_add(Duration::from_secs(61));
        assert_eq!(
            stack.transmit(later, stale, unproduced, |_| true, &()),
            Err(Unsent::Stale),
            "no frame to an address that expired"
        );
        stack.tick(later, &mut ());
        assert_eq!(
            stack.poll_demand(later).unwrap().ready().class,
            Class::Control
        );
        let command = running(stack.take_result(command));
        let mut now = later;
        let mut passes = Passes::default();
        while let Some(demand) = stack.poll_demand(now) {
            passes.one();
            stack
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .unwrap();
            now = stack.poll_deadline().unwrap();
            stack.tick(now, &mut ());
        }
        assert_eq!(finished(stack.take_result(command)), Outcome::Unreachable);
        assert_eq!(stack.pool().free(), BLOCKS);
    });
}

#[test]
fn every_ready_piece_of_work_is_listed_with_who_it_is_for() {
    world!(|stack| {
        knows_peer(stack);
        let first = stack.open(5000, Dscp::new(46).unwrap()).unwrap();
        let second = stack.open(5001, best_effort()).unwrap();
        for socket in [&first, &second] {
            let block = filled(stack.pool(), b"x");
            let _command = stack.send(at(1), socket, peer(), block).unwrap();
        }
        let listed: Vec<_> = finite(stack.demands(at(1), &()))
            .map(|demand| {
                (
                    demand.ready().flow,
                    demand.ready().peer,
                    demand.ready().dscp.value(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (Some(first.flow()), Eui48::new(PEER), 46),
                (Some(second.flow()), Eui48::new(PEER), 0)
            ]
        );
    });
}

#[test]
fn a_datagram_that_went_frees_its_place_with_its_frame() {
    small!(|stack| {
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(0), &request, &mut ());
        let demand = stack.poll_demand(at(0)).unwrap();
        stack
            .transmit(at(0), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = stack.pool().take().unwrap();
        let _went = stack.send(at(1), &socket, peer(), block).unwrap();
        let second = stack.pool().take().unwrap();
        let refused = stack.send(at(1), &socket, peer(), second).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoPlace);
        let demand = stack.poll_demand(at(1)).unwrap();
        stack
            .transmit(at(1), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let command = stack.send(at(2), &socket, peer(), refused.block).unwrap();
        let demand = stack.poll_demand(at(2)).unwrap();
        stack
            .transmit(at(2), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
    });
}

#[test]
fn a_close_has_its_own_place_when_every_command_place_is_taken() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"one");
        let first = stack.send(at(1), &socket, peer(), block).unwrap();
        let block = filled(stack.pool(), b"two");
        let second = stack.send(at(1), &socket, peer(), block).unwrap();
        let close = stack.close(socket).unwrap();
        assert_eq!(finished(stack.take_result(first)), Outcome::Closed);
        assert_eq!(finished(stack.take_result(second)), Outcome::Closed);
        stack.closed(close);
        assert_eq!(stack.pool().free(), BLOCKS);
    });
}

#[test]
fn a_reused_socket_waits_for_the_old_ones_results() {
    small!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = stack.pool().take().unwrap();
        let _old = stack.send(at(0), &socket, peer(), block).unwrap();
        let close = stack.close(socket).unwrap();
        assert_eq!(
            stack.open(5000, best_effort()).err(),
            Some(OpenRefused::NoSocket),
            "its ends are not told"
        );
        stack.closed(close);
        let reused = stack.open(5000, best_effort()).unwrap();
        assert_eq!(stack.pool().free(), BLOCKS);
        assert!(stack.close(reused).is_ok());
    });
}

/// Three datagrams to three neighbors, over a table of two: the third waits
/// outside, and no datagram asks another's neighbor away.
#[test]
fn a_datagram_never_asks_anothers_neighbor_away() {
    world!(|stack| {
        let hops = [[192, 0, 2, 2], [192, 0, 2, 3], [192, 0, 2, 4]];
        let first = stack.open(5000, best_effort()).unwrap();
        let second = stack.open(5001, best_effort()).unwrap();
        let remote = |address| Remote { address, port: 7 };
        let block = filled(stack.pool(), b"one");
        let one = stack
            .send(at(0), &first, remote(Ipv4Address::new(hops[0])), block)
            .unwrap();
        let block = filled(stack.pool(), b"two");
        let two = stack
            .send(at(0), &second, remote(Ipv4Address::new(hops[1])), block)
            .unwrap();
        for hop in &hops[..2] {
            send_next(stack, at(0)).unwrap();
            let reply = arp_frame(Operation::Reply, (PEER, *hop), OUR_IP);
            stack.input(at(1), &reply, &mut ());
        }
        // Both neighbors are known and needed: neither is evicted for a third.
        let block = filled(stack.pool(), b"three");
        let refused = stack
            .send(at(2), &second, remote(Ipv4Address::new(hops[2])), block)
            .unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NeighborsFull);
        stack.tick(at(2), &mut ());
        send_next(stack, at(2)).unwrap();
        send_next(stack, at(2)).unwrap();
        assert_eq!(finished(stack.take_result(one)), Outcome::Accepted);
        assert_eq!(finished(stack.take_result(two)), Outcome::Accepted);
        let three = stack
            .send(
                at(3),
                &second,
                remote(Ipv4Address::new(hops[2])),
                refused.block,
            )
            .unwrap();
        send_next(stack, at(3)).unwrap();
        let reply = arp_frame(Operation::Reply, (PEER, hops[2]), OUR_IP);
        stack.input(at(4), &reply, &mut ());
        send_next(stack, at(4)).unwrap();
        assert_eq!(finished(stack.take_result(three)), Outcome::Accepted);
    });
}

#[test]
fn a_grant_of_a_request_cannot_serve_a_later_resolution() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let first = stack.send(at(0), &socket, peer(), block).unwrap();
        let stale = stack.demands(at(0), &()).next().unwrap().grant();
        let mut now = at(0);
        let mut passes = Passes::default();
        while let Some(demand) = stack.poll_demand(now) {
            passes.one();
            stack
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .unwrap();
            now = stack.poll_deadline().unwrap();
            stack.tick(now, &mut ());
        }
        assert_eq!(finished(stack.take_result(first)), Outcome::Unreachable);
        let block = filled(stack.pool(), b"y");
        let _second = stack.send(now, &socket, peer(), block).unwrap();
        stack.port_mut().sent.clear();
        assert_eq!(
            stack.transmit(now, stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert!(stack.port_mut().sent.is_empty());
    });
}

#[test]
fn a_grant_chosen_for_one_address_does_not_go_to_another() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        let chosen = stack.poll_demand(at(1)).unwrap().grant();
        let moved = arp_frame(Operation::Reply, (MOVED, PEER_IP), OUR_IP);
        stack.input(at(2), &moved, &mut ());
        assert_eq!(
            stack.transmit(at(2), chosen, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert!(stack.port_mut().sent.is_empty());
        assert_eq!(
            stack.poll_demand(at(2)).unwrap().ready().peer,
            Eui48::new(MOVED)
        );
    });
}

#[test]
fn a_neighbor_expiring_under_a_datagram_names_its_time() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        let expiry = at(0).saturating_add(Duration::from_secs(60));
        assert_eq!(stack.poll_deadline(), Some(expiry));
        assert!(stack.demands(expiry, &()).next().is_none(), "past its life");
        stack.tick(expiry, &mut ());
        assert_eq!(
            stack.demands(expiry, &()).next().unwrap().ready().class,
            Class::Control
        );
    });
}

#[test]
fn every_reply_owed_is_listed_and_any_can_be_chosen() {
    world!(|stack| {
        let first = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        let second = arp_frame(Operation::Request, (MOVED, [192, 0, 2, 3]), OUR_IP);
        stack.input(at(0), &first, &mut ());
        stack.input(at(0), &second, &mut ());
        let chosen = stack.demands(at(0), &()).nth(1).unwrap();
        assert_eq!(chosen.ready().peer, Eui48::new(MOVED));
        stack
            .transmit(at(0), chosen.grant(), unproduced, |_| true, &())
            .unwrap();
        let left: Vec<_> = finite(stack.demands(at(0), &()))
            .map(|demand| demand.ready().peer)
            .collect();
        assert_eq!(left, [Eui48::new(PEER)]);
    });
}

#[test]
fn an_ended_core_returns_its_blocks_and_the_next_run_finds_old_handles_gone() {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let local = interface(OUR_IP, 24, None);
        let mut stack: Stack<'_, _> = NetworkOwner::new(brand, local, pool, Port::default());
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"waits");
        let command = stack.send(at(0), &socket, peer(), block).unwrap();
        stack.input(at(0), &udp_frame(7, 5000, b"unread"), &mut ());
        let held = stack.pool().take().unwrap();
        let stale = stack.demands(at(0), &()).next().unwrap().grant();
        stack.again();
        let mut next = stack;
        assert_eq!(next.pool().outstanding(), 1, "the application's block");
        next.pool().give(held);
        assert_eq!(next.pool().outstanding(), 0);
        assert_eq!(next.take_result(command), CommandState::Gone);
        assert_eq!(next.receive(&socket).err(), Some(crate::StaleSocket));
        assert_eq!(
            next.transmit(at(0), stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        let reused = next.open(5000, best_effort()).unwrap();
        assert_ne!(reused, socket);
    });
}

/// One reset: what a core is built as is what an end and a beginning leave of one that was used.
#[test]
fn a_core_that_begins_again_is_as_a_new_one() {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let local = interface(OUR_IP, 24, Some(GATEWAY));
        let mut stack: Stack<'_, _> = NetworkOwner::new(brand, local, pool, Port::default());
        let new = std::format!("{:?}", stack.begun());
        stack.port_mut().up = Some(1);
        stack.observe_link(at(0));
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.input(at(0), &udp_frame(7, 5000, b"unread"), &mut ());
        stack.input(
            at(0),
            &echo::icmp_frame(OUR_IP, &echo::echo(1, b"ping")),
            &mut (),
        );
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(0), &request, &mut ());
        let block = filled(stack.pool(), b"waits");
        stack.send(at(0), &socket, peer(), block).unwrap();
        assert_ne!(std::format!("{:?}", stack.begun()), new);
        stack.again();
        assert_eq!(std::format!("{:?}", stack.begun()), new);
    });
}

#[test]
fn a_confirmed_result_outlives_the_end_unread() {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let local = interface(OUR_IP, 24, Some(GATEWAY));
        let mut stack: NetworkOwner<'_, _, SIZE, 3, 2, 2, 2, Port> =
            NetworkOwner::new(brand, local, pool, Port::default());
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(0), &request, &mut ());
        let demand = stack.poll_demand(at(0)).unwrap();
        stack
            .transmit(at(0), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let first = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"one");
        let read = stack.send(at(1), &first, peer(), block).unwrap();
        let block = filled(stack.pool(), b"two");
        let unread = stack.send(at(1), &first, peer(), block).unwrap();
        for _ in 0..2 {
            let demand = stack.poll_demand(at(1)).unwrap();
            stack
                .transmit(at(1), demand.grant(), unproduced, |_| true, &())
                .unwrap();
        }
        assert_eq!(finished(stack.take_result(read)), Outcome::Accepted);
        let second = stack.open(5001, best_effort()).unwrap();
        let block = filled(stack.pool(), b"cancelled");
        let cancelled = stack.send(at(1), &second, peer(), block).unwrap();
        let close = stack.close(second).unwrap();
        let block = filled(stack.pool(), b"running");
        let running = stack.send(at(1), &first, peer(), block).unwrap();
        let third = stack.open(5002, best_effort()).unwrap();
        let block = filled(stack.pool(), b"unobserved");
        let _unread = stack.send(at(1), &third, peer(), block).unwrap();
        stack.ends();
        assert_eq!(stack.pool().free(), BLOCKS);
        for (command, outcome) in [
            (unread, Outcome::Accepted),
            (cancelled, Outcome::Closed),
            (running, Outcome::Retired),
        ] {
            assert_eq!(finished(stack.take_result(command)), outcome);
        }
        stack.closed(close);
    });
}

#[test]
fn a_network_task_holds_its_core_across_an_await() {
    with_local_network(|right| {
        use core::task::{Context, Poll, Waker};
        async fn service<'n, B: Brand + 'n>(
            pool: Blocks<'n, B>,
            brand: CoreBrand<B>,
            interface: Interface,
        ) -> bool {
            let mut stack: Stack<'n, B> =
                NetworkOwner::new(brand, interface, pool, Port::default());
            let socket = stack.open(5000, best_effort()).unwrap();
            embassy_futures::yield_now().await;
            stack.close(socket).is_ok()
        }
        let (pool, brand) = claimed(right);
        let run = service(pool, brand, interface(OUR_IP, 24, None));
        let mut run = core::pin::pin!(run);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(run.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(run.as_mut().poll(&mut cx), Poll::Ready(true));
    });
}

#[test]
fn a_closed_socket_leaves_no_neighbor_asked_for() {
    world!(|stack| {
        stack.port_mut().faults.inject(PortFault::Full);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let gone = stack.send(at(0), &socket, peer(), block).unwrap();
        assert!(send_next(stack, at(0)).is_err());
        let close = stack.close(socket).unwrap();
        assert_eq!(finished(stack.take_result(gone)), Outcome::Closed);
        stack.closed(close);
        assert!(
            stack.poll_demand(at(0)).is_none(),
            "nobody needs the answer"
        );
        let socket = stack.open(5000, best_effort()).unwrap();
        for last in [3, 4] {
            let block = filled(stack.pool(), b"y");
            let remote = Remote {
                address: Ipv4Address::new([192, 0, 2, last]),
                port: 7,
            };
            assert!(stack.send(at(0), &socket, remote, block).is_ok());
        }
    });
}

#[test]
fn a_neighbor_that_never_answers_ends_its_datagrams_after_its_requests() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"lost");
        let mut command = stack.send(at(0), &socket, peer(), block).unwrap();
        let mut now = at(0);
        let mut requests = 0;
        let mut passes = Passes::default();
        while let Some(demand) = stack.poll_demand(now) {
            passes.one();
            stack
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .unwrap();
            requests += 1;
            command = running(stack.take_result(command));
            now = stack.poll_deadline().unwrap();
            stack.tick(now, &mut ());
        }
        assert_eq!(requests, 3);
        assert_eq!(now, at(3000), "one request per second");
        assert_eq!(finished(stack.take_result(command)), Outcome::Unreachable);
        assert_eq!(stack.pool().free(), BLOCKS);
    });
}

#[test]
fn a_request_refused_by_the_port_counts_for_nothing() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(0), &socket, peer(), block).unwrap();
        stack.port_mut().faults.inject(PortFault::Full);
        assert!(send_next(stack, at(0)).is_err());
        assert!(stack.poll_demand(at(0)).is_some());
        assert_eq!(
            stack.poll_deadline(),
            Some(at(0).saturating_add(AGE.get())),
            "no retry runs while one is owed: the datagram's age alone"
        );
    });
}

#[test]
fn an_arp_request_for_us_is_answered_and_control_goes_before_data() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(1), &socket, peer(), block).unwrap();
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(1), &request, &mut ());
        let demand = stack.poll_demand(at(1)).unwrap();
        assert_eq!(demand.ready().class, Class::Control);
        stack
            .transmit(at(1), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let (header, payload) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!(header.destination, Eui48::new(PEER));
        let reply = Arp::parse(payload).unwrap().unwrap();
        assert_eq!(reply.operation, Operation::Reply);
        assert_eq!(reply.sender_protocol, Ipv4Address::new(OUR_IP));
        assert_eq!(reply.target_protocol, Ipv4Address::new(PEER_IP));
        assert_eq!(stack.poll_demand(at(1)).unwrap().ready().class, Class::Data);
    });
}

#[test]
fn replies_past_their_bound_are_dropped_and_counted() {
    world!(|stack| {
        let mut dropped = Dropped::default();
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        for _ in 0..3 {
            stack.input(at(0), &request, &mut dropped);
        }
        assert_eq!(dropped.0, [NetEvent::ReplyDropped]);
    });
}

#[test]
fn an_arp_packet_for_another_makes_no_entry() {
    world!(|stack| {
        let other = arp_frame(Operation::Request, (PEER, PEER_IP), [192, 0, 2, 9]);
        stack.input(at(0), &other, &mut ());
        assert!(stack.poll_demand(at(0)).is_none());
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let _command = stack.send(at(0), &socket, peer(), block).unwrap();
        assert_eq!(
            stack.poll_demand(at(0)).unwrap().ready().class,
            Class::Control
        );
    });
}

/// A probe asks whether an address is taken, from a station that has none
/// yet (RFC 5227, 2.1.1): it is answered, and its sender's 0.0.0.0 enters no
/// table, so both entries here stay for the peers that ask after it.
#[test]
fn a_probe_for_our_address_is_answered_and_its_sender_enters_no_table() {
    const OTHER_IP: [u8; 4] = [192, 0, 2, 3];
    world!(|stack| {
        let probe = arp_frame(Operation::Request, (MOVED, [0; 4]), OUR_IP);
        stack.input(at(0), &probe, &mut ());
        send_next(stack, at(0)).unwrap();
        let (header, payload) = EthernetHeader::parse(&stack.port_mut().sent[0]).unwrap();
        assert_eq!(header.destination, Eui48::new(MOVED));
        let answer = Arp::parse(payload).unwrap().unwrap();
        assert_eq!(answer.operation, Operation::Reply);
        assert_eq!(answer.sender_protocol, Ipv4Address::new(OUR_IP));
        let other = [2, 0, 0, 0, 0, 4];
        for sender in [(PEER, PEER_IP), (other, OTHER_IP)] {
            stack.input(
                at(0),
                &arp_frame(Operation::Request, sender, OUR_IP),
                &mut (),
            );
            send_next(stack, at(0)).unwrap();
        }
        let socket = stack.open(5000, best_effort()).unwrap();
        for (address, hardware) in [(PEER_IP, PEER), (OTHER_IP, other)] {
            let block = filled(stack.pool(), b"x");
            let remote = Remote {
                address: Ipv4Address::new(address),
                port: 7,
            };
            let _command = stack.send(at(1), &socket, remote, block).unwrap();
            let demand = stack.poll_demand(at(1)).unwrap();
            assert_eq!(demand.ready().class, Class::Data, "{address:?} is known");
            assert_eq!(demand.ready().peer, Eui48::new(hardware));
            stack
                .transmit(at(1), demand.grant(), unproduced, |_| true, &())
                .unwrap();
        }
    });
}

#[test]
fn a_datagram_reaches_its_socket_and_its_block_is_the_applications() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.input(at(0), &udp_frame(7, 5000, b"payload"), &mut ());
        let received = datagram(stack.receive(&socket).unwrap().unwrap());
        assert_eq!(received.block.octets(), b"payload");
        assert_eq!(received.remote, peer());
        assert_eq!(stack.pool().free(), BLOCKS - 1);
        stack.pool().give(received.block);
        assert!(stack.receive(&socket).unwrap().is_none());
    });
}

#[test]
fn received_datagrams_are_refused_with_a_counted_reason() {
    world!(|stack| {
        let mut dropped = Dropped::default();
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.input(at(0), &udp_frame(7, 6000, b"x"), &mut dropped);
        let mut broken = udp_frame(7, 5000, b"x");
        *broken.last_mut().unwrap() ^= 1;
        stack.input(at(0), &broken, &mut dropped);
        for _ in 0..3 {
            stack.input(at(0), &udp_frame(7, 5000, b"x"), &mut dropped);
        }
        assert_eq!(
            dropped.0,
            [
                NetEvent::NoSocket,
                NetEvent::Checksum,
                NetEvent::ReceiveFull
            ]
        );
        assert_eq!(stack.pool().free(), BLOCKS - 2);
        let _first = stack.receive(&socket).unwrap().unwrap();
    });
}

/// A datagram is summed as it is copied, so its block is taken first: one with a wrong sum leaves nothing behind it,
/// whatever its length and wherever the octet that changed, and one whose sender computed no sum is taken as it is.
#[test]
fn a_datagram_with_a_wrong_sum_takes_no_block_and_reaches_nobody() {
    const HEADERS: usize = oer_protocols_network_wire::udp_frame::UDP_FRAME_HEADERS;
    for length in 0..12 {
        let text = &b"abcdefghijkl"[..length];
        let right = udp_frame(7, 5000, text);
        for changed in HEADERS - 8..right.len() {
            // The length says how much is summed, and a changed port is another socket's.
            if (HEADERS - 6..HEADERS - 2).contains(&changed) {
                continue;
            }
            world!(|stack| {
                let mut dropped = Dropped::default();
                let socket = stack.open(5000, best_effort()).unwrap();
                let known = stack.neighbor_writes();
                let mut wrong = right.clone();
                wrong[changed] ^= 0x10;
                stack.input(at(0), &wrong, &mut dropped);
                assert_eq!(
                    dropped.0,
                    [NetEvent::Checksum],
                    "octet {changed} of {length}"
                );
                assert!(stack.receive(&socket).unwrap().is_none());
                assert_eq!(stack.pool().free(), BLOCKS);
                assert_eq!(stack.neighbor_writes(), known);
                stack.input(at(0), &right, &mut dropped);
                let received = datagram(stack.receive(&socket).unwrap().unwrap());
                assert_eq!(received.block.octets(), text);
            });
        }
        world!(|stack| {
            let socket = stack.open(5000, best_effort()).unwrap();
            let mut unsummed = right.clone();
            unsummed[HEADERS - 2..HEADERS].fill(0);
            stack.input(at(0), &unsummed, &mut ());
            let received = datagram(stack.receive(&socket).unwrap().unwrap());
            assert_eq!(received.block.octets(), text);
        });
    }
}

/// A datagram without a block is counted by what it lacked: one that is free for
/// its socket, or room below its group's limit.
#[test]
fn a_datagram_without_a_block_says_what_it_lacked() {
    run_with_group(interface(OUR_IP, 24, None), 1, |stack, group| {
        let mut dropped = Dropped::default();
        let _socket = stack.open_in(5000, best_effort(), group).unwrap();
        for _ in 0..2 {
            stack.input(at(0), &udp_frame(7, 5000, b"x"), &mut dropped);
        }
        assert_eq!(dropped.0, [NetEvent::GroupLimit]);
    });
    world!(|stack| {
        let mut dropped = Dropped::default();
        // All that is free is the streams'.
        stack.pool().keep(BLOCKS);
        let _socket = stack.open(5000, best_effort()).unwrap();
        stack.input(at(0), &udp_frame(7, 5000, b"x"), &mut dropped);
        assert_eq!(dropped.0, [NetEvent::NoBlock]);
    });
}

#[test]
fn a_broken_ipv4_header_is_counted_not_delivered() {
    world!(|stack| {
        let mut dropped = Dropped::default();
        let socket = stack.open(5000, best_effort()).unwrap();
        let mut frame = udp_frame(7, 5000, b"x");
        frame[14 + 10] ^= 1;
        stack.input(at(0), &frame, &mut dropped);
        assert_eq!(dropped.0, [NetEvent::Checksum]);
        assert!(stack.receive(&socket).unwrap().is_none());
    });
}

#[test]
fn a_fragment_is_counted_not_delivered() {
    world!(|stack| {
        let mut dropped = Dropped::default();
        let socket = stack.open(5000, best_effort()).unwrap();
        let mut frame = udp_frame(7, 5000, b"x");
        // More Fragments, then the header's checksum again.
        frame[14 + 6] |= 0x20;
        frame[14 + 10..14 + 12].copy_from_slice(&[0, 0]);
        let field = Checksum::new().with(&frame[14..34]).finish();
        frame[14 + 10..14 + 12].copy_from_slice(&field.to_be_bytes());
        stack.input(at(0), &frame, &mut dropped);
        assert_eq!(dropped.0, [NetEvent::Fragment]);
        assert!(stack.receive(&socket).unwrap().is_none());
    });
}

#[test]
fn no_block_drops_a_received_datagram_and_counts_it() {
    world!(|stack| {
        let mut dropped = Dropped::default();
        let _socket = stack.open(5000, best_effort()).unwrap();
        let mut held = Vec::new();
        while let Ok(block) = stack.pool().take() {
            held.push(block);
        }
        stack.input(at(0), &udp_frame(7, 5000, b"x"), &mut dropped);
        assert_eq!(dropped.0, [NetEvent::NoBlock]);
        for block in held {
            stack.pool().give(block);
        }
    });
}

#[test]
fn a_frame_cut_at_any_length_is_handled() {
    world!(|stack| {
        let _socket = stack.open(5000, best_effort()).unwrap();
        let udp = udp_frame(7, 5000, b"payload");
        let arp = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        for frame in [&udp, &arp] {
            for length in 0..frame.len() {
                stack.input(at(0), &frame[..length], &mut ());
            }
        }
    });
}

#[test]
fn a_frame_for_another_station_is_ignored() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let mut frame = udp_frame(7, 5000, b"x");
        frame[5] = 9;
        stack.input(at(0), &frame, &mut ());
        assert!(stack.receive(&socket).unwrap().is_none());
    });
}

#[test]
fn a_host_prefix_has_no_broadcast_of_its_own() {
    world_on!(interface(PEER_IP, 31, None), |stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let other = Remote {
            address: Ipv4Address::new([192, 0, 2, 3]),
            port: 7,
        };
        let _command = stack.send(at(0), &socket, other, block).unwrap();
        assert_eq!(
            stack.poll_demand(at(0)).unwrap().ready().class,
            Class::Control
        );
    });
}

#[test]
fn sockets_take_turns() {
    world!(|stack| {
        knows_peer(stack);
        let first = stack.open(5000, best_effort()).unwrap();
        let second = stack.open(5001, best_effort()).unwrap();
        for socket in [&first, &second, &first, &second] {
            let block = filled(stack.pool(), b"x");
            let _command = stack.send(at(1), socket, peer(), block).unwrap();
        }
        let mut passes = Passes::default();
        while stack.demands(at(1), &()).next().is_some() {
            passes.one();
            send_next(stack, at(1)).unwrap();
        }
        assert_eq!(senders(stack), [5000, 5001, 5000, 5001]);
    });
}

#[test]
fn a_port_in_use_and_a_full_table_refuse_to_open() {
    world!(|stack| {
        let _first = stack.open(5000, best_effort()).unwrap();
        assert_eq!(
            stack.open(5000, best_effort()).err(),
            Some(OpenRefused::PortInUse)
        );
        let _second = stack.open(5001, best_effort()).unwrap();
        assert_eq!(
            stack.open(5002, best_effort()).err(),
            Some(OpenRefused::NoSocket)
        );
    });
}

#[test]
fn a_time_past_a_neighbors_life_asks_again() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"x");
        let later = at(0).saturating_add(Duration::from_secs(61));
        let _command = stack.send(later, &socket, peer(), block).unwrap();
        assert_eq!(
            stack.poll_demand(later).unwrap().ready().class,
            Class::Control
        );
    });
}

/// The source port of each datagram the port took, in order.
fn senders<B>(stack: &Stack<'_, B>) -> Vec<u16> {
    stack
        .port()
        .sent
        .iter()
        .map(|frame| {
            let (_, payload) = EthernetHeader::parse(frame).unwrap();
            let packet = Ipv4Header::parse(payload).unwrap();
            UdpHeader::parse(packet.payload()).unwrap().0.ports.source
        })
        .collect()
}

/// Two datagrams of the first socket and one of the second are ready, with
/// the first's turn; the first frame meets a final refusal.
#[test]
fn a_failed_fill_passes_the_turn_to_the_next_socket() {
    world!(|stack| {
        knows_peer(stack);
        let first = stack.open(5000, best_effort()).unwrap();
        let second = stack.open(5001, best_effort()).unwrap();
        for socket in [&first, &first, &second] {
            let block = filled(stack.pool(), b"x");
            let _command = stack.send(at(1), socket, peer(), block).unwrap();
        }
        stack.port_mut().room = Some(10);
        assert_eq!(send_next(stack, at(1)), Err(Unsent::SlotTooShort));
        stack.port_mut().room = None;
        let mut passes = Passes::default();
        while stack.demands(at(1), &()).next().is_some() {
            passes.one();
            send_next(stack, at(1)).unwrap();
        }
        assert_eq!(senders(stack), [5001, 5000], "the second socket's turn");
    });
}

#[test]
fn a_refused_datagram_keeps_its_turn() {
    world!(|stack| {
        let first = stack.open(1, best_effort()).unwrap();
        let second = stack.open(2, best_effort()).unwrap();
        let block = filled(stack.pool(), b"resolve");
        stack.send(at(0), &first, peer(), block).unwrap();
        send_next(stack, at(0)).unwrap();
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
        stack.input(at(1), &reply, &mut ());
        send_next(stack, at(1)).unwrap();
        for socket in [&first, &second] {
            let block = filled(stack.pool(), b"x");
            stack.send(at(1), socket, peer(), block).unwrap();
        }
        stack.port_mut().faults.inject(PortFault::Full);
        let demand = stack.poll_demand(at(1)).unwrap();
        let flow = demand.ready().flow;
        assert!(
            stack
                .transmit(at(1), demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        stack.port_mut().faults.clear(PortFault::Full);
        let demand = stack.poll_demand(at(1)).unwrap();
        assert_eq!(demand.ready().flow, flow, "refused work stays first");
        stack
            .transmit(at(1), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        assert_ne!(stack.poll_demand(at(1)).unwrap().ready().flow, flow);
    });
}

#[test]
fn an_evicted_datagram_returns_its_block_and_names_its_end() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"waits");
        let command = stack.send(at(3), &socket, peer(), block).unwrap();
        let held = stack.pool().free();
        let queued = stack.queued().next().unwrap();
        assert_eq!((queued.flow(), queued.since), (socket.flow(), at(3)));
        assert_eq!(
            stack.evict(queued, Eviction::MemoryPressure),
            Evicted::TakenBack
        );
        assert_eq!(stack.pool().free(), held + 1);
        assert!(stack.queued().next().is_none());
        assert_eq!(
            stack.take_result(command),
            CommandState::Finished(Outcome::Evicted(Eviction::MemoryPressure))
        );
        assert!(stack.poll_deadline().is_none(), "no neighbor is asked for");
    });
}

#[test]
fn work_the_port_took_cannot_be_evicted() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"goes");
        let command = stack.send(at(0), &socket, peer(), block).unwrap();
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
        send_next(stack, at(0)).unwrap();
        stack.input(at(1), &reply, &mut ());
        let queued = stack.queued().next().unwrap();
        send_next(stack, at(1)).unwrap();
        assert_eq!(
            stack.evict(queued, Eviction::MemoryPressure),
            Evicted::NotQueued
        );
        assert_eq!(
            stack.take_result(command),
            CommandState::Finished(Outcome::Accepted)
        );
    });
}

#[test]
fn a_group_counts_a_block_until_the_pool_has_it_back() {
    with_local_network(|right| {
        let (mut pool, _, [group]) = grouped(right, [1]);
        let block = pool.take_as(group).unwrap();
        assert_eq!(block.group(), group);
        assert_eq!(pool.held(group), 1);
        assert!(
            pool.take_as(group).is_err(),
            "free blocks do not lift a limit"
        );
        assert!(pool.take().is_ok(), "the shared group has its own count");
        pool.give(block);
        assert_eq!(pool.held(group), 0);
        assert!(pool.take_as(group).is_ok());
    });
}

#[test]
fn the_heaviest_group_is_found_with_no_socket_in_it() {
    with_local_network(|right| {
        let (mut pool, _, [first, second]) = grouped(right, [usize::MAX; 2]);
        assert!(pool.heaviest().is_none(), "nothing is out");
        let _unnamed = pool.take().unwrap();
        let _one = pool.take_as(first).unwrap();
        assert_eq!(pool.heaviest(), Some((first, 1)), "a named one of the two");
        let _two = pool.take_as(second).unwrap();
        let _three = pool.take_as(second).unwrap();
        assert_eq!(pool.heaviest(), Some((second, 2)));
    });
}

/// Each of the most groups a pool has bounds itself alone, and not one of the two that every pool
/// has.
#[test]
fn each_group_of_a_full_pool_has_its_own_limit() {
    with_local_network(|right| {
        let (mut pool, _, groups) = grouped(right, [1, 2, 3, 4, 5, 6]);
        for (group, limit) in groups.into_iter().zip(1..) {
            assert_eq!((pool.below_limit(group), pool.held(group)), (limit, 0));
            let block = pool.take_as(group).unwrap();
            assert_eq!(pool.below_limit(group), limit - 1);
            drop(block);
        }
        pool.take_home();
        assert_eq!(pool.outstanding(), 0);
        for free in [Group::shared(), Group::streams()] {
            assert_eq!(pool.below_limit(free), usize::MAX);
        }
    });
}

/// A generator of no consequence: the walk below only needs to be repeatable.
struct Walk(u64);

impl Walk {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap()).unwrap()
    }
}

/// What the test itself knows is out of the pool, apart from the pool's count.
struct Ledger<'n, B> {
    /// In the application's hands, with the group each was taken for.
    held: Vec<(Block<'n, B, SIZE>, usize)>,
    /// Commands running, with their blocks' groups.
    running: Vec<(crate::WorkId, usize)>,
    /// Datagrams waiting in each socket, by group.
    received: [Vec<usize>; 2],
}

impl<'n, B: core::fmt::Debug + 'n> Ledger<'n, B> {
    fn count(&self, group: usize) -> usize {
        self.held.iter().filter(|(_, of)| *of == group).count()
            + self.running.iter().filter(|(_, of)| *of == group).count()
            + self
                .received
                .iter()
                .flatten()
                .filter(|of| **of == group)
                .count()
    }

    /// Commands that ended have returned their blocks.
    fn harvest(&mut self, stack: &mut Stack<'_, B>) {
        let running = core::mem::take(&mut self.running);
        for (command, group) in running {
            if let CommandState::Running(command) = stack.take_result(command) {
                self.running.push((command, group));
            }
        }
    }
}

/// Every way a block moves, in a repeatable order, with the pool's count held to
/// the test's own ledger after each step.
fn walk_blocks<B: Brand>(right: NetworkClaim<B>, seed: u64) {
    const LIMITS: [usize; 3] = [usize::MAX, 2, 3];
    let (pool, brand, [first, second]) = grouped(right, [LIMITS[1], LIMITS[2]]);
    let groups = [Group::shared(), first, second];
    let of_socket = [1, 2];
    let local = interface(OUR_IP, 24, None);
    let mut stack: Stack<'_, B> = NetworkOwner::new(brand, local, pool, Port::default());
    let open = |stack: &mut Stack<'_, B>, index: usize| {
        let port = 5000 + u16::try_from(index).unwrap();
        let group = groups[of_socket[index]];
        stack.open_in(port, best_effort(), group).unwrap()
    };
    let mut sockets = [Some(open(&mut stack, 0)), Some(open(&mut stack, 1))];
    let mut ledger = Ledger {
        held: Vec::new(),
        running: Vec::new(),
        received: [Vec::new(), Vec::new()],
    };
    let mut walk = Walk(seed.wrapping_mul(0x9e37_79b9).wrapping_add(1));
    for step in 0..2_000_u32 {
        let now = at(step);
        let socket = walk.below(2);
        match walk.below(10) {
            0 => {
                let group = walk.below(3);
                let wanted = stack.pool().free() > 0 && ledger.count(group) < LIMITS[group];
                let block = stack.pool().take_as(groups[group]);
                assert_eq!(block.is_ok(), wanted, "step {step}");
                if let Ok(block) = block {
                    ledger.held.push((block, group));
                }
            }
            1 if !ledger.held.is_empty() => {
                let at_random = walk.below(ledger.held.len());
                let (block, _) = ledger.held.swap_remove(at_random);
                stack.pool().give(block);
            }
            2 if !ledger.held.is_empty() => {
                let at_random = walk.below(ledger.held.len());
                let (block, group) = ledger.held.swap_remove(at_random);
                let id = sockets[socket].as_ref().unwrap();
                match stack.send(now, id, peer(), block) {
                    Ok(command) => ledger.running.push((command, group)),
                    Err(refused) => ledger.held.push((refused.block, group)),
                }
            }
            3 => {
                if walk.below(3) == 0 {
                    stack.port_mut().faults.inject(PortFault::Full);
                } else {
                    stack.port_mut().faults.clear(PortFault::Full);
                }
                if let Some(demand) = stack.poll_demand(now) {
                    let _taken = stack.transmit(now, demand.grant(), unproduced, |_| true, &());
                }
            }
            4 => {
                let group = of_socket[socket];
                let wanted = ledger.received[socket].len() < 2
                    && stack.pool().free() > 0
                    && ledger.count(group) < LIMITS[group];
                let port = 5000 + u16::try_from(socket).unwrap();
                stack.input(now, &udp_frame(7, port, b"in"), &mut ());
                if wanted {
                    ledger.received[socket].push(group);
                }
            }
            5 => {
                let id = sockets[socket].as_ref().unwrap();
                if let Some(arrival) = stack.receive(id).unwrap() {
                    let datagram = datagram(arrival);
                    let group = ledger.received[socket].remove(0);
                    ledger.held.push((datagram.block, group));
                }
            }
            6 => {
                let queued: Vec<_> = finite(stack.queued()).collect();
                let count = queued.len();
                if count != 0 {
                    let chosen = walk.below(count);
                    let queued = queued.into_iter().nth(chosen).unwrap();
                    assert_eq!(
                        stack.evict(queued, Eviction::MemoryPressure),
                        Evicted::TakenBack
                    );
                }
            }
            7 => {
                let id = sockets[socket].take().unwrap();
                let close = stack.close(id).unwrap();
                ledger.received[socket].clear();
                ledger.harvest(&mut stack);
                stack.closed(close);
                sockets[socket] = Some(open(&mut stack, socket));
            }
            8 => {
                let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
                stack.input(now, &reply, &mut ());
            }
            9 if walk.below(20) == 0 => {
                stack.again();
                ledger.running.clear();
                ledger.received = [Vec::new(), Vec::new()];
                sockets = [Some(open(&mut stack, 0)), Some(open(&mut stack, 1))];
            }
            _ => stack.tick(now, &mut ()),
        }
        ledger.harvest(&mut stack);
        let mut sum = 0;
        for group in 0..3 {
            let held = stack.pool().held(groups[group]);
            assert_eq!(held, ledger.count(group), "step {step}, group {group}");
            assert!(held <= LIMITS[group], "step {step}, group {group}");
            sum += held;
        }
        assert_eq!(sum, stack.pool().outstanding(), "step {step}");
    }
    for (block, group) in ledger.held.drain(..) {
        assert_eq!(block.group(), groups[group]);
        stack.pool().give(block);
    }
}

#[test]
fn a_block_counts_toward_its_group_through_every_move() {
    for seed in 1..=3 {
        with_local_network(|right| walk_blocks(right, seed));
    }
}

/// A core with a pool of `buffers` driver buffers, all of them the credit of one lender.
fn lending<'n, B: Brand>(
    right: NetworkClaim<B>,
    buffers: usize,
) -> (Blocks<'n, B>, CoreBrand<B>, crate::Lender<B>) {
    let (mut pool, brand) = claimed(right);
    pool.loans().pool(buffers, 0).unwrap();
    let lender = pool.loans().grant(buffers).unwrap();
    (pool, brand, lender)
}

type LoanCore<'n, B> = Core<'n, B, SIZE, 1, 1, 1, 1>;

/// A run of a core that ends, over `pool`.
fn a_run<'n, B: 'n>(pool: &mut Blocks<'n, B>, brand: CoreBrand<B>) {
    let mut core: LoanCore<'n, B> = Core::new(
        std::boxed::Box::leak(std::boxed::Box::default()),
        brand,
        interface(OUR_IP, 24, None),
    );
    core.ends(pool);
}

#[test]
fn a_loan_stays_owed_across_a_core() {
    with_local_network(|right| {
        let (mut pool, brand, lender) = lending(right, 1);
        let held = pool.loans().lend(lender).unwrap();
        a_run(&mut pool, brand);
        assert_eq!(pool.loans().outstanding(), 1);
        assert_eq!(
            pool.loans().grant(1),
            Err(LoansRefused::Pool { room: 0 }),
            "the old loan still takes its buffer"
        );
        pool.loans().give_back(held);
        assert!(pool.loans().released());
        pool.loans().grant(1).unwrap();
    });
}

#[test]
fn an_old_loan_pays_nothing_of_a_new_one() {
    with_local_network(|right| {
        let (mut pool, brand, lender) = lending(right, 2);
        let old = pool.loans().lend(lender).unwrap();
        a_run(&mut pool, brand);
        let lender = pool.loans().grant(1).unwrap();
        let new = pool.loans().lend(lender).unwrap();
        pool.loans().give_back(old);
        assert_eq!(pool.loans().outstanding(), 1, "the new loan is still out");
        assert!(!pool.loans().released());
        assert_eq!(pool.loans().lend(lender).err(), Some(NotLent::NoCredit));
        pool.loans().give_back(new);
        assert!(pool.loans().released());
    });
}

#[test]
fn a_datagram_the_port_rejects_for_good_ends_named_and_goes_no_more() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        knows_peer(stack);
        let block = filled(stack.pool(), b"never");
        let free = stack.pool().free();
        let command = stack.send(at(0), &socket, peer(), block).unwrap();
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(at(0)).unwrap();
        let refused = stack.transmit(at(0), demand.grant(), unproduced, |_| true, &());
        assert!(matches!(refused, Err(Unsent::SlotTooShort)));
        assert!(
            stack.poll_demand(at(0)).is_none(),
            "it is not offered again"
        );
        assert_eq!(stack.pool().free(), free + 1);
        assert_eq!(
            stack.take_result(command),
            CommandState::Finished(Outcome::Rejected)
        );
    });
}

#[test]
fn an_arp_request_rejected_for_good_ends_what_waits_with_that_cause() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let one = filled(stack.pool(), b"one");
        let two = filled(stack.pool(), b"two");
        let free = stack.pool().free();
        let first = stack.send(at(0), &socket, peer(), one).unwrap();
        let second = stack.send(at(0), &socket, peer(), two).unwrap();
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(at(0)).unwrap();
        let refused = stack.transmit(at(0), demand.grant(), unproduced, |_| true, &());
        assert!(matches!(refused, Err(Unsent::SlotTooShort)));
        assert_eq!(finished(stack.take_result(first)), Outcome::Rejected);
        assert_eq!(finished(stack.take_result(second)), Outcome::Rejected);
        assert_eq!(stack.pool().free(), free + 2);
        assert!(stack.poll_demand(at(0)).is_none(), "nothing is asked again");
        assert_eq!(stack.poll_deadline(), None, "and no time is owed to it");
    });
}

#[test]
fn a_rejected_arp_request_leaves_another_neighbor_waiting() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let near = filled(stack.pool(), b"near");
        let far = filled(stack.pool(), b"far");
        let other = Remote {
            address: Ipv4Address::new([192, 0, 2, 77]),
            ..peer()
        };
        let first = stack.send(at(0), &socket, peer(), near).unwrap();
        let waiting = stack.send(at(0), &socket, other, far).unwrap();
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(at(0)).unwrap();
        assert!(
            stack
                .transmit(at(0), demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        assert_eq!(finished(stack.take_result(first)), Outcome::Rejected);
        stack.port_mut().room = None;
        assert!(send_next(stack, at(0)).is_ok(), "the other is still asked");
        let waiting = running(stack.take_result(waiting));
        stack.tick(at(4000), &mut ());
        stack.tick(at(5000), &mut ());
        assert!(send_next(stack, at(5000)).is_ok(), "asked once more");
        stack.tick(at(6000), &mut ());
        assert!(send_next(stack, at(6000)).is_ok(), "asked once more");
        stack.tick(at(7000), &mut ());
        assert_eq!(finished(stack.take_result(waiting)), Outcome::Unreachable);
    });
}

#[test]
fn a_request_refused_after_one_went_out_ends_rejected() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"waits");
        let command = stack.send(at(0), &socket, peer(), block).unwrap();
        send_next(stack, at(0)).unwrap();
        stack.tick(at(1000), &mut ());
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(at(1000)).unwrap();
        assert!(
            stack
                .transmit(at(1000), demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        assert_eq!(finished(stack.take_result(command)), Outcome::Rejected);
    });
}

#[test]
fn a_new_datagram_after_a_rejected_request_asks_anew() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"never");
        let first = stack.send(at(0), &socket, peer(), block).unwrap();
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(at(0)).unwrap();
        assert!(
            stack
                .transmit(at(0), demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        assert_eq!(finished(stack.take_result(first)), Outcome::Rejected);
        stack.port_mut().room = None;
        let block = filled(stack.pool(), b"later");
        let later = stack.send(at(0), &socket, peer(), block).unwrap();
        assert!(send_next(stack, at(0)).is_ok());
        assert!(matches!(stack.take_result(later), CommandState::Running(_)));
    });
}

mod ages;
mod another_link;
mod blocks;
mod copied;
mod counted;
mod demands;
mod dhcp;
mod echo;
mod ends;
mod groups;
mod idle;
mod igmp;
mod lending;
mod links;
mod materialised;
mod names;
mod ported;
mod prepared;
mod produced;
mod serving;
mod stations;
mod streams;
mod undelivered;

/// A handle of a retired core sends nothing through the next core's socket
/// in the same slot, and reads nothing of its results.
#[test]
fn a_retired_core_s_handles_reach_nothing_of_the_next_core_s_slot() {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let local = interface(OUR_IP, 24, None);
        let mut stack: Stack<'_, _> = NetworkOwner::new(brand, local, pool, Port::default());
        let old = stack.open(5000, best_effort()).unwrap();
        let block = filled(stack.pool(), b"old");
        let old_command = stack.send(at(0), &old, peer(), block).unwrap();
        stack.again();
        let mut next = stack;
        let socket = next.open(5000, best_effort()).unwrap();
        let block = filled(next.pool(), b"stale");
        let refused = next.send(at(0), &old, peer(), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::Stale);
        next.pool().give(refused.block);
        let block = filled(next.pool(), b"new");
        let command = next.send(at(0), &socket, peer(), block).unwrap();
        next.ends();
        assert_eq!(next.take_result(old_command), CommandState::Gone);
        assert_eq!(finished(next.take_result(command)), Outcome::Retired);
    });
}

/// A neighbor's life ends at its end: a send at that instant asks again.
#[test]
fn a_neighbor_at_the_end_of_its_life_is_asked_for_again() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        stack.input(
            at(0),
            &arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP),
            &mut (),
        );
        send_next(stack, at(0)).unwrap();
        let end = Instant::from_micros(60_000_000);
        let block = filled(stack.pool(), b"late");
        let _command = stack.send(end, &socket, peer(), block).unwrap();
        let demand = stack.poll_demand(end).expect("its request is owed");
        assert_eq!(demand.ready().class, Class::Control);
    });
}

/// A close frees a neighbor entry for a new send only if a command held one.
#[test]
fn a_close_tells_of_neighbors_only_when_a_command_held_one() {
    world!(|stack| {
        let idle = stack.open(5000, best_effort()).unwrap();
        let before = stack.neighbors_changed();
        let _closed = stack.close(idle).unwrap();
        assert_eq!(stack.neighbors_changed(), before);
        let busy = stack.open(5001, best_effort()).unwrap();
        let block = filled(stack.pool(), b"waits");
        let _command = stack.send(at(0), &busy, peer(), block).unwrap();
        let before = stack.neighbors_changed();
        let _closed = stack.close(busy).unwrap();
        assert_ne!(stack.neighbors_changed(), before);
    });
}
