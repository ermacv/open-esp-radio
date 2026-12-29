//! The DHCP client through the owner's public calls: link, input, tick,
//! demands and transmit, with the times this client's jitter and acceptance
//! points give.

use super::*;
use crate::Class;
use crate::{AddressState, Configuration, DhcpDrop, DhcpState, Ipv4, LeaseFault, PrefixLength};
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::{
    self as wire, DhcpMessage, Fixed, Flags, HardwareType, MessageType, Op, OptionCode,
};
use oer_protocols_network_wire::ip::IpProtocol;

const SERVER: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
const SERVER_IP: [u8; 4] = [192, 0, 2, 254];
const OFFERED: [u8; 4] = [192, 0, 2, 50];
const DNS: [u8; 4] = [1, 1, 1, 1];
const SEED: u64 = 0x5EED;

fn dhcp_interface() -> Interface {
    Interface::dhcp(Eui48::new(LOCAL), Mtu::ETHERNET, AGE, SEED)
}

macro_rules! leasing {
    ($test:expr) => {{
        run(dhcp_interface(), $test);
    }};
}

fn secs(seconds: u32) -> Instant {
    at(seconds * 1000)
}

/// What the client sent: its frame's addresses and its message.
#[derive(Debug)]
struct Sent {
    hardware: [u8; 6],
    source: [u8; 4],
    destination: [u8; 4],
    message: Vec<u8>,
}

impl Sent {
    fn parse(frame: &[u8]) -> Option<Self> {
        let (ethernet, payload) = EthernetHeader::parse(frame).ok()?;
        assert_eq!(ethernet.source, Eui48::new(LOCAL));
        if ethernet.ether_type != EtherType::IPV4 {
            return None;
        }
        let ip = Ipv4Header::parse(payload).unwrap();
        assert!(Checksum::new().with(&payload[..20]).verifies());
        let (source, destination) = (ip.source().octets(), ip.destination().octets());
        assert_eq!(ip.protocol(), IpProtocol::UDP);
        let (udp, data) = UdpHeader::parse(ip.payload()).unwrap();
        assert_eq!(udp.ports.source, wire::CLIENT_PORT);
        assert_eq!(udp.ports.destination, wire::SERVER_PORT);
        assert!(
            Checksum::new()
                .with(&ipv4_pseudo_header(
                    Ipv4Address::new(source),
                    Ipv4Address::new(destination),
                    IpProtocol::UDP,
                    udp.length
                ))
                .with(ip.payload())
                .verifies()
        );
        Some(Self {
            hardware: ethernet.destination.octets(),
            source,
            destination,
            message: data.to_vec(),
        })
    }

    fn message(&self) -> DhcpMessage<'_> {
        DhcpMessage::parse(&self.message).unwrap()
    }

    fn kind(&self) -> MessageType {
        self.message().message_type().unwrap()
    }

    fn xid(&self) -> u32 {
        self.message().fixed.xid
    }

    fn option(&self, code: OptionCode) -> Option<Vec<u8>> {
        self.message().option(code).map(<[u8]>::to_vec)
    }
}

/// The link's state at the port, then one pass of the owner: link, tick,
/// and every ready work sent. What went out.
fn turn<B>(stack: &mut Stack<B>, now: Instant, events: &mut Dropped) -> Vec<Vec<u8>> {
    stack.observe_link(now);
    stack.tick(now, events);
    let before = stack.port().sent.len();
    for _ in 0..16 {
        let Some(demand) = stack.poll_demand(now) else {
            break;
        };
        stack
            .transmit(now, demand.grant(), unproduced, |_| true, &())
            .unwrap();
    }
    stack.port().sent[before..].to_vec()
}

/// The DHCP messages one pass sent.
fn dhcp_turn<B>(stack: &mut Stack<B>, now: Instant) -> Vec<Sent> {
    turn(stack, now, &mut Dropped::default())
        .iter()
        .filter_map(|frame| Sent::parse(frame))
        .collect()
}

/// The one DHCP message one pass sent.
fn one<B>(stack: &mut Stack<B>, now: Instant) -> Sent {
    let mut sent = dhcp_turn(stack, now);
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

fn quiet<B>(stack: &mut Stack<B>, now: Instant) {
    let sent = dhcp_turn(stack, now);
    assert!(sent.is_empty(), "at {now:?}: {sent:?}");
}

fn link_up<B>(stack: &mut Stack<B>, epoch: u64) {
    stack.port_mut().up = Some(epoch);
}

fn link_down<B>(stack: &mut Stack<B>) {
    stack.port_mut().up = None;
}

fn ack_options() -> Vec<(OptionCode, Vec<u8>)> {
    vec![
        (OptionCode::SUBNET_MASK, vec![255, 255, 255, 0]),
        (OptionCode::ROUTER, SERVER_IP.to_vec()),
        // A 0.0.0.0 server is dropped, as some servers send one.
        (OptionCode::DOMAIN_NAME_SERVER, vec![1, 1, 1, 1, 0, 0, 0, 0]),
        (OptionCode::LEASE_TIME, 1000_u32.to_be_bytes().to_vec()),
    ]
}

fn with(
    options: Vec<(OptionCode, Vec<u8>)>,
    code: OptionCode,
    data: Option<Vec<u8>>,
) -> Vec<(OptionCode, Vec<u8>)> {
    let mut options: Vec<_> = options.into_iter().filter(|(c, _)| *c != code).collect();
    if let Some(data) = data {
        options.push((code, data));
    }
    options
}

/// A server's reply in an Ethernet frame to our station, from the server's
/// address and to `to`.
struct Reply {
    kind: MessageType,
    xid: u32,
    yiaddr: [u8; 4],
    to: [u8; 4],
    from: [u8; 4],
    op: Op,
    chaddr: [u8; 6],
    server: Option<[u8; 4]>,
    options: Vec<(OptionCode, Vec<u8>)>,
}

impl Reply {
    fn new(kind: MessageType, xid: u32) -> Self {
        Self {
            kind,
            xid,
            yiaddr: if kind == MessageType::Nak {
                [0; 4]
            } else {
                OFFERED
            },
            to: if kind == MessageType::Nak {
                [255; 4]
            } else {
                OFFERED
            },
            from: SERVER_IP,
            op: Op::Reply,
            chaddr: LOCAL,
            server: Some(SERVER_IP),
            options: if kind == MessageType::Nak {
                vec![]
            } else {
                ack_options()
            },
        }
    }

    fn frame(&self) -> Vec<u8> {
        let mut message = vec![0; 600];
        let length = {
            let mut writer = Writer::new(&mut message);
            let [c0, c1, c2, c3, c4, c5] = self.chaddr;
            Fixed {
                op: self.op,
                htype: HardwareType::ETHERNET,
                hlen: 6,
                hops: 0,
                xid: self.xid,
                secs: oer_protocols_network_wire::dhcp::ElapsedSeconds::ZERO,
                flags: Flags::from_bytes([0; 2]),
                ciaddr: Ipv4Address::new([0; 4]),
                yiaddr: Ipv4Address::new(self.yiaddr),
                siaddr: Ipv4Address::new(SERVER_IP),
                giaddr: Ipv4Address::new([0; 4]),
                chaddr: [c0, c1, c2, c3, c4, c5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            }
            .write(&mut writer)
            .unwrap();
            wire::write_option(
                &mut writer,
                OptionCode::MESSAGE_TYPE,
                &[self.kind.encoding()],
            )
            .unwrap();
            if let Some(server) = self.server {
                wire::write_option(&mut writer, OptionCode::SERVER_IDENTIFIER, &server).unwrap();
            }
            for (code, data) in &self.options {
                wire::write_option(&mut writer, *code, data).unwrap();
            }
            wire::write_end(&mut writer).unwrap();
            writer.written()
        };
        message.truncate(length);
        udp_from(SERVER, self.from, self.to, (67, 68), &message)
    }
}

/// What the client asked in `frame`, if it is its message: the kind and the
/// transaction.
pub(super) fn asked(frame: &[u8]) -> Option<(MessageType, u32)> {
    let (_, packet) = EthernetHeader::parse(frame).ok()?;
    let ip = Ipv4Header::parse(packet).ok()?;
    (ip.protocol() == IpProtocol::UDP).then(|| {
        let sent = Sent::parse(frame).unwrap();
        (sent.kind(), sent.xid())
    })
}

/// The server's answer `kind` to the transaction `xid`, for `address`.
pub(super) fn answered(kind: MessageType, xid: u32, address: [u8; 4]) -> Vec<u8> {
    let mut reply = Reply::new(kind, xid);
    if kind != MessageType::Nak {
        reply.yiaddr = address;
        reply.to = address;
    }
    reply.frame()
}

/// A UDP datagram in an Ethernet frame to our station.
pub(super) fn udp_from(
    hardware: [u8; 6],
    from: [u8; 4],
    to: [u8; 4],
    (source, destination): (u16, u16),
    data: &[u8],
) -> Vec<u8> {
    let length = u16::try_from(8 + data.len()).unwrap();
    let unfilled = UdpHeader {
        ports: Ports {
            source,
            destination,
        },
        length,
        checksum: 0,
    };
    let checksum = udp_field(
        Checksum::new()
            .with(&ipv4_pseudo_header(
                Ipv4Address::new(from),
                Ipv4Address::new(to),
                IpProtocol::UDP,
                length,
            ))
            .with(&unfilled.to_bytes())
            .with(data)
            .finish(),
    );
    let mut frame = EthernetHeader {
        destination: Eui48::new(LOCAL),
        source: Eui48::new(hardware),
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
            source: Ipv4Address::new(from),
            destination: Ipv4Address::new(to),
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

fn give<B>(stack: &mut Stack<B>, now: Instant, frame: &[u8]) -> Dropped {
    let mut dropped = Dropped::default();
    stack.input(now, frame, &mut dropped);
    dropped
}

fn assert_discover(sent: &Sent) -> u32 {
    assert_eq!(sent.option(OptionCode::REQUESTED_ADDRESS), None);
    assert_discovers(sent)
}

/// A DISCOVER, whatever address it asks for.
fn assert_discovers(sent: &Sent) -> u32 {
    assert_eq!(sent.kind(), MessageType::Discover);
    assert_eq!(sent.hardware, [0xFF; 6]);
    assert_eq!(sent.source, [0; 4]);
    assert_eq!(sent.destination, [255; 4]);
    let message = sent.message();
    assert_eq!(message.fixed.op, Op::Request);
    assert_eq!(message.fixed.ciaddr, Ipv4Address::new([0; 4]));
    assert!(!message.fixed.flags.broadcast());
    assert_eq!(&message.fixed.chaddr[..6], &LOCAL);
    assert_eq!(sent.option(OptionCode::SERVER_IDENTIFIER), None);
    assert_eq!(
        sent.option(OptionCode::CLIENT_IDENTIFIER),
        Some(vec![1, 2, 0, 0, 0, 0, 1])
    );
    assert_eq!(
        sent.option(OptionCode::PARAMETER_REQUEST_LIST),
        Some(vec![1, 3, 6])
    );
    // RFC 2132, 9.10: the MTU less the largest IPv4 and UDP headers.
    assert_eq!(
        sent.option(OptionCode::MAXIMUM_MESSAGE_SIZE),
        Some(1432_u16.to_be_bytes().to_vec())
    );
    sent.xid()
}

/// The REQUEST that answers an OFFER, RFC 2131, Table 5.
fn assert_selecting_request(sent: &Sent, xid: u32) {
    assert_eq!(sent.kind(), MessageType::Request);
    assert_eq!(sent.xid(), xid);
    assert_eq!((sent.source, sent.destination), ([0; 4], [255; 4]));
    assert_eq!(sent.hardware, [0xFF; 6]);
    assert_eq!(sent.message().fixed.ciaddr, Ipv4Address::new([0; 4]));
    assert_eq!(
        sent.option(OptionCode::REQUESTED_ADDRESS),
        Some(OFFERED.to_vec())
    );
    assert_eq!(
        sent.option(OptionCode::SERVER_IDENTIFIER),
        Some(SERVER_IP.to_vec())
    );
    assert_eq!(
        sent.option(OptionCode::PARAMETER_REQUEST_LIST),
        Some(vec![1, 3, 6])
    );
}

/// Whom a lease's extension goes to.
#[derive(Clone, Copy)]
enum Extension {
    /// A renewal, to the server.
    Renewal,
    /// A rebinding, broadcast.
    Rebinding,
}

/// A renewal or a rebinding REQUEST.
fn assert_extension(sent: &Sent, extension: Extension) -> u32 {
    assert_eq!(sent.kind(), MessageType::Request);
    assert_eq!(sent.source, OFFERED);
    assert_eq!(sent.message().fixed.ciaddr, Ipv4Address::new(OFFERED));
    match extension {
        Extension::Rebinding => {
            assert_eq!((sent.destination, sent.hardware), ([255; 4], [0xFF; 6]));
        }
        Extension::Renewal => {
            assert_eq!((sent.destination, sent.hardware), (SERVER_IP, SERVER));
        }
    }
    assert_eq!(sent.option(OptionCode::REQUESTED_ADDRESS), None);
    assert_eq!(sent.option(OptionCode::SERVER_IDENTIFIER), None);
    sent.xid()
}

fn configuration<B>(stack: &Stack<B>) -> Configuration {
    stack.configuration()
}

fn leased_ipv4() -> Ipv4 {
    Ipv4::new(
        Ipv4Address::new(OFFERED),
        PrefixLength::constant::<24>(),
        Some(Ipv4Address::new(SERVER_IP)),
    )
    .unwrap()
}

/// DISCOVER, OFFER, REQUEST: all at `now`. The exchange's xid.
fn requesting<B>(stack: &mut Stack<B>, now: Instant) -> u32 {
    link_up(stack, 1);
    let xid = assert_discover(&one(stack, now));
    assert!(
        give(stack, now, &Reply::new(MessageType::Offer, xid).frame())
            .0
            .is_empty()
    );
    assert_selecting_request(&one(stack, now), xid);
    xid
}

/// Bound at `now` with `options`.
fn bound_with<B>(stack: &mut Stack<B>, now: Instant, options: Vec<(OptionCode, Vec<u8>)>) -> u32 {
    let xid = requesting(stack, now);
    let mut ack = Reply::new(MessageType::Ack, xid);
    ack.options = options;
    assert!(give(stack, now, &ack.frame()).0.is_empty());
    xid
}

fn bound<B>(stack: &mut Stack<B>, now: Instant) -> u32 {
    bound_with(stack, now, ack_options())
}

/// The server answers our request for its address, so a unicast can go.
fn server_answers_arp<B>(stack: &mut Stack<B>, now: Instant) {
    let reply = arp_frame(Operation::Reply, (SERVER, SERVER_IP), OFFERED);
    stack.input(now, &reply, &mut ());
}

#[test]
fn a_link_up_discovers_at_once_and_an_ack_binds_the_lease() {
    leasing!(|stack| {
        // No link, no message; no address, no datagram.
        quiet(stack, at(0));
        assert_eq!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Selecting)
        );
        assert_eq!(configuration(stack).ipv4(), None);
        let socket = stack.open(7, best_effort()).unwrap();
        let block = filled(stack.pool(), b"early");
        let refused = stack.send(at(0), &socket, peer(), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoAddress);
        stack.pool().give(refused.block);

        let xid = requesting(stack, at(1));
        assert_eq!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Requesting)
        );
        let version = stack.address_version();
        let changes = stack.configuration_changes();
        // The OFFER came unicast to the offered address, the ACK too.
        assert!(
            give(stack, at(2), &Reply::new(MessageType::Ack, xid).frame())
                .0
                .is_empty()
        );
        let configured = configuration(stack);
        assert_eq!(configured.ipv4(), Some(leased_ipv4()));
        assert!(matches!(
            configured.address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
        assert_ne!(configured.version, version);
        assert_ne!(stack.configuration_changes(), changes);
        let lease = configured.lease().unwrap();
        assert_eq!(lease.dns.as_slice(), &[Ipv4Address::new(DNS)]);
        assert_eq!(lease.server, Ipv4Address::new(SERVER_IP));
        // The lease counts from the REQUEST's acceptance, RFC 2131, 4.4.1.
        assert_eq!(lease.obtained, at(1));
        assert_eq!(lease.renew, at(1).saturating_add(Duration::from_secs(500)));
        assert_eq!(lease.rebind, at(1).saturating_add(Duration::from_secs(875)));
        assert_eq!(
            lease.expires,
            at(1).saturating_add(Duration::from_secs(1000))
        );
        assert_eq!(stack.poll_deadline(), Some(lease.renew));
        // A send goes from the leased address now.
        let block = filled(stack.pool(), b"late");
        stack.send(at(2), &socket, peer(), block).unwrap();
    });
}

/// RFC 2132, 9.10: what a datagram of the link carries behind the largest headers, and never
/// less than 576, which every host takes in fragments.
#[test]
fn a_narrow_link_still_takes_the_least_message_there_is() {
    for (mtu, told) in [(1500, 1432_u16), (645, 577), (643, 576), (68, 576)] {
        let mtu = Mtu::new(mtu).unwrap();
        let interface = Interface::dhcp(Eui48::new(LOCAL), mtu, AGE, 7);
        world_on!(interface, |stack| {
            link_up(stack, 1);
            let option = one(stack, at(0)).option(OptionCode::MAXIMUM_MESSAGE_SIZE);
            assert_eq!(option, Some(told.to_be_bytes().to_vec()));
        });
    }
}

#[test]
fn discover_repeats_keep_their_transaction_and_double_to_a_ceiling() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        let mut last = at(0);
        // RFC 2131, 4.1's randomized backoff: each wait is its nominal one
        // less up to a quarter, from 250 ms doubling to 10 s.
        for nominal in [250, 500, 1000, 2000, 4000, 8000, 10_000, 10_000] {
            let due = stack.poll_deadline().unwrap();
            let wait = due.as_micros() - last.as_micros();
            assert!(
                (nominal * 750..=nominal * 1000).contains(&wait),
                "{wait} µs for {nominal} ms"
            );
            quiet(stack, Instant::from_micros(due.as_micros() - 1));
            let sent = one(stack, due);
            assert_eq!(assert_discover(&sent), xid);
            last = due;
        }
    });
}

#[test]
fn a_late_offer_answers_a_repeated_discover() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        for _ in 0..3 {
            let due = stack.poll_deadline().unwrap();
            one(stack, due);
        }
        assert!(
            give(stack, secs(3), &Reply::new(MessageType::Offer, xid).frame())
                .0
                .is_empty()
        );
        assert_selecting_request(&one(stack, secs(3)), xid);
    });
}

#[test]
fn an_unanswered_request_repeats_then_discovery_starts_over() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        let mut last = at(0);
        // 5 s doubling every two tries: 5, 5, 10, 10 s, then 20 s to give up.
        for nominal in [5, 5, 10, 10] {
            let due = stack.poll_deadline().unwrap();
            let wait = due.as_micros() - last.as_micros();
            assert!((nominal * 750_000..=nominal * 1_000_000).contains(&wait));
            assert_selecting_request(&one(stack, due), xid);
            last = due;
        }
        let due = stack.poll_deadline().unwrap();
        let wait = due.as_micros() - last.as_micros();
        assert!((15_000_000..=20_000_000).contains(&wait));
        let sent = one(stack, due);
        let new = assert_discover(&sent);
        assert_ne!(new, xid);
        assert_eq!(configuration(stack).ipv4(), None);
        // The new discovery works as the first.
        assert!(
            give(stack, due, &Reply::new(MessageType::Offer, new).frame())
                .0
                .is_empty()
        );
        assert_selecting_request(&one(stack, due), new);
    });
}

#[test]
fn an_ack_after_requests_repeated_still_binds() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        let due = stack.poll_deadline().unwrap();
        one(stack, due);
        give(stack, due, &Reply::new(MessageType::Ack, xid).frame());
        let lease = configuration(stack).lease().unwrap();
        // From the first REQUEST of the transaction.
        assert_eq!(lease.obtained, at(0));
    });
}

/// One pass whose every ready work the port refuses for good: how many it
/// refused. Nothing is left ready at `now` after it, so the client waits for
/// a time of its own.
fn refused_turn<B>(stack: &mut Stack<B>, now: Instant) -> usize {
    stack.port_mut().room = Some(0);
    stack.observe_link(now);
    stack.tick(now, &mut Dropped::default());
    let mut refused = 0;
    while let Some(demand) = stack.poll_demand(now) {
        assert!(
            stack
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        refused += 1;
        assert!(refused < 16, "a refusal is offered again at once");
    }
    stack.port_mut().room = None;
    refused
}

#[test]
fn final_refusals_of_requests_spend_none_of_the_requesting_tries() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        give(stack, at(0), &Reply::new(MessageType::Offer, xid).frame());
        // More refusals than REQUESTING has tries: each REQUEST is refused
        // for good, and the next waits for its time.
        let mut now = at(0);
        for _ in 0..7 {
            assert_eq!(refused_turn(stack, now), 1);
            let due = stack.poll_deadline().unwrap();
            assert!(due > now, "a refusal waits for a time");
            now = due;
        }
        // The port took none, so the client still asks for the OFFER's
        // address, not for a new one.
        assert_eq!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Requesting)
        );
        assert_selecting_request(&one(stack, now), xid);
    });
}

#[test]
fn a_lease_counts_from_the_first_request_the_port_took_not_from_a_refused_one() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        give(stack, at(0), &Reply::new(MessageType::Offer, xid).frame());
        let mut now = at(0);
        let mut passes = Passes::default();
        while now < at(4000) {
            passes.one();
            assert_eq!(refused_turn(stack, now), 1);
            now = stack.poll_deadline().unwrap();
        }
        // The first REQUEST the port takes, over 4 s after the first refusal.
        assert_selecting_request(&one(stack, now), xid);
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.options = with(
            ack_options(),
            OptionCode::LEASE_TIME,
            Some(1_u32.to_be_bytes().to_vec()),
        );
        // An ACK at once grants a lease of 1 s from that REQUEST.
        assert!(give(stack, now, &ack.frame()).0.is_empty());
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(lease.obtained, now);
        assert_eq!(lease.expires, now.saturating_add(Duration::from_secs(1)));
        assert_eq!(configuration(stack).ipv4(), Some(leased_ipv4()));
    });
}

#[test]
fn a_renewal_whose_server_never_answers_arp_starts_no_lease_clock() {
    leasing!(|stack| {
        bound(stack, at(0));
        // T1: the server's neighbor is asked for, three times a second apart,
        // and never answers: the REQUEST never went.
        let frames = turn(stack, secs(500), &mut Dropped::default());
        assert_eq!(frames.len(), 1, "an ARP request");
        let mut now = secs(500);
        for _ in 0..3 {
            now = stack.poll_deadline().unwrap();
            assert!(dhcp_turn(stack, now).is_empty());
        }
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Renewing(_))
        ));
        // The next renewal comes at its time, the server answers its ARP and
        // takes its REQUEST: the extension counts from that one.
        let due = stack.poll_deadline().unwrap();
        assert!(due.as_micros() - now.as_micros() >= 60_000_000, "{due:?}");
        let frames = turn(stack, due, &mut Dropped::default());
        assert_eq!(frames.len(), 1, "an ARP request");
        server_answers_arp(stack, due);
        let xid = assert_extension(&one(stack, due), Extension::Renewal);
        give(stack, due, &Reply::new(MessageType::Ack, xid).frame());
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(lease.obtained, due);
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
    });
}

#[test]
fn a_refused_init_reboot_request_keeps_its_wait_and_starts_no_lease_clock() {
    leasing!(|stack| {
        bound(stack, at(0));
        link_down(stack);
        link_up(stack, 2);
        // Refused at once, then again at its time: the wait stays at its
        // first, 250 ms less up to a quarter.
        let mut now = secs(11);
        for _ in 0..3 {
            assert_eq!(refused_turn(stack, now), 1);
            let due = stack.poll_deadline().unwrap();
            assert!((187_500..=250_000).contains(&(due.as_micros() - now.as_micros())));
            now = due;
        }
        let first = one(stack, now);
        give(
            stack,
            now,
            &Reply::new(MessageType::Ack, first.xid()).frame(),
        );
        assert_eq!(configuration(stack).lease().unwrap().obtained, now);
    });
}

#[test]
fn a_nak_to_the_request_starts_discovery_over_at_once() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        assert!(
            give(stack, at(1), &Reply::new(MessageType::Nak, xid).frame())
                .0
                .is_empty()
        );
        let new = assert_discover(&one(stack, at(1)));
        assert_ne!(new, xid);
        assert_eq!(configuration(stack).ipv4(), None);
        assert_eq!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Selecting)
        );
    });
}

#[test]
fn renewal_at_t1_goes_to_the_server_and_an_ack_extends_from_its_request() {
    leasing!(|stack| {
        bound(stack, at(0));
        let version = stack.address_version();
        quiet(stack, at(499_999));
        // T1: the server's neighbor is asked for first, then the REQUEST
        // goes to it.
        let frames = turn(stack, secs(500), &mut Dropped::default());
        assert_eq!(frames.len(), 1, "an ARP request");
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Renewing(_))
        ));
        server_answers_arp(stack, secs(500));
        let sent = one(stack, secs(500));
        let xid = assert_extension(&sent, Extension::Renewal);
        // The server extends the lease: no new version, times from now.
        assert!(
            give(stack, secs(501), &Reply::new(MessageType::Ack, xid).frame())
                .0
                .is_empty()
        );
        assert_eq!(stack.address_version(), version);
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(lease.obtained, secs(500));
        assert_eq!(lease.renew, secs(1000));
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
    });
}

#[test]
fn renewals_then_rebinds_follow_rfc_2131_4_4_5_until_the_lease_expires() {
    leasing!(|stack| {
        bound(stack, at(0));
        // T1 = 500 s, T2 = 875 s, the end at 1000 s.
        turn(stack, secs(500), &mut Dropped::default());
        server_answers_arp(stack, secs(500));
        let first = assert_extension(&one(stack, secs(500)), Extension::Renewal);
        // Half the time to T2: 500 + 187.5. The server's entry has expired
        // by then, and is asked for again.
        quiet(stack, at(687_499));
        server_answers_arp(stack, at(687_000));
        let second = assert_extension(&one(stack, at(687_500)), Extension::Renewal);
        assert_ne!(first, second, "a new transaction for each try");
        // Half again: 687.5 + 93.75.
        quiet(stack, at(781_249));
        server_answers_arp(stack, at(781_000));
        assert_extension(&one(stack, at(781_250)), Extension::Renewal);
        // Half of 93.75 s is under 60 s: 60 s later, which T2 cuts.
        quiet(stack, at(841_249));
        server_answers_arp(stack, at(841_000));
        assert_extension(&one(stack, at(841_250)), Extension::Renewal);
        quiet(stack, at(874_999));
        // T2: broadcast, to any server.
        assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Rebinding(_))
        ));
        // Half the time left: 875 + 62.5; then 60 s, past the end.
        quiet(stack, at(937_499));
        assert_extension(&one(stack, at(937_500)), Extension::Rebinding);
        quiet(stack, at(997_499));
        assert_extension(&one(stack, at(997_500)), Extension::Rebinding);
        // The lease ends at 1000 s, not a moment before.
        quiet(stack, at(999_999));
        assert_eq!(configuration(stack).ipv4(), Some(leased_ipv4()));
        let version = stack.address_version();
        let sent = one(stack, secs(1000));
        assert_discover(&sent);
        assert_eq!(configuration(stack).ipv4(), None);
        assert_eq!(configuration(stack).lease(), None);
        assert_ne!(stack.address_version(), version);
    });
}

#[test]
fn a_rebind_ack_just_before_the_end_renews_the_lease_from_its_request() {
    leasing!(|stack| {
        bound(stack, at(0));
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        assert!(
            give(stack, secs(900), &Reply::new(MessageType::Ack, xid).frame())
                .0
                .is_empty()
        );
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(lease.obtained, secs(875));
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
    });
}

#[test]
fn a_nak_to_a_renewal_takes_the_address_away() {
    leasing!(|stack| {
        bound(stack, at(0));
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        give(stack, secs(876), &Reply::new(MessageType::Nak, xid).frame());
        assert_eq!(configuration(stack).ipv4(), None);
        assert_discover(&one(stack, secs(876)));
    });
}

#[test]
fn work_accepted_for_an_address_ends_readdressed_when_it_goes() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        // The peer is never resolved: the datagram waits.
        let block = filled(stack.pool(), b"waiting");
        let free = stack.pool().free();
        let command = stack.send(secs(999), &socket, peer(), block).unwrap();
        turn(stack, at(999_500), &mut Dropped::default());
        one(stack, secs(1000));
        assert_eq!(finished(stack.take_result(command)), Outcome::Readdressed);
        assert_eq!(stack.pool().free(), free + 1);
        // The socket stays open; a send waits for the next address.
        let block = filled(stack.pool(), b"again");
        let refused = stack.send(secs(1000), &socket, peer(), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoAddress);
        stack.pool().give(refused.block);
        assert!(stack.receive(&socket).unwrap().is_none());
    });
}

#[test]
fn a_new_address_at_renewal_ends_old_work_and_new_work_goes_from_it() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        let block = filled(stack.pool(), b"old");
        let command = stack.send(secs(870), &socket, peer(), block).unwrap();
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        let version = stack.address_version();
        let moved = [192, 0, 2, 77];
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.yiaddr = moved;
        ack.to = moved;
        give(stack, secs(876), &ack.frame());
        assert_ne!(stack.address_version(), version);
        assert_eq!(finished(stack.take_result(command)), Outcome::Readdressed);
        assert_eq!(
            configuration(stack).ipv4().unwrap().address(),
            Ipv4Address::new(moved)
        );
        // The socket sends from the new address.
        let block = filled(stack.pool(), b"new");
        stack.send(secs(876), &socket, peer(), block).unwrap();
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), moved);
        stack.input(secs(876), &request, &mut ());
        let frames = turn(stack, secs(876), &mut Dropped::default());
        let datagram = frames
            .iter()
            .find(|frame| frame.len() > 42)
            .expect("the datagram went");
        assert_eq!(&datagram[26..30], &moved);
    });
}

/// A datagram that went from the old address prepared its socket's next:
/// the new address takes the next datagram through the whole path, from
/// the new address.
#[test]
fn a_new_address_takes_the_next_datagram_past_what_the_old_one_prepared() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OFFERED);
        stack.input(secs(869), &request, &mut ());
        let block = filled(stack.pool(), b"old");
        let command = stack.send(secs(870), &socket, peer(), block).unwrap();
        let frames = turn(stack, secs(870), &mut Dropped::default());
        let datagram = frames
            .iter()
            .find(|frame| frame.len() > 42)
            .expect("it went");
        assert_eq!(&datagram[26..30], &OFFERED);
        assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        let moved = [192, 0, 2, 77];
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.yiaddr = moved;
        ack.to = moved;
        give(stack, secs(876), &ack.frame());
        let block = filled(stack.pool(), b"new");
        stack.send(secs(876), &socket, peer(), block).unwrap();
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), moved);
        stack.input(secs(876), &request, &mut ());
        let frames = turn(stack, secs(876), &mut Dropped::default());
        let datagram = frames
            .iter()
            .find(|frame| frame.len() > 42)
            .expect("it went");
        assert_eq!(&datagram[26..30], &moved);
    });
}

/// A broadcast has no neighbor to hold on: the address version alone ends
/// what it prepared, and the next broadcast goes from the new address.
#[test]
fn a_new_address_takes_the_next_broadcast_past_what_the_old_one_prepared() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        let everyone = Remote {
            address: Ipv4Address::new([255, 255, 255, 255]),
            port: 9,
        };
        let block = filled(stack.pool(), b"old");
        stack.send(secs(870), &socket, everyone, block).unwrap();
        let frames = turn(stack, secs(870), &mut Dropped::default());
        let datagram = frames
            .iter()
            .find(|frame| frame.len() > 42)
            .expect("it went");
        assert_eq!(&datagram[26..30], &OFFERED);
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        let moved = [192, 0, 2, 77];
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.yiaddr = moved;
        ack.to = moved;
        give(stack, secs(876), &ack.frame());
        let block = filled(stack.pool(), b"new");
        stack.send(secs(876), &socket, everyone, block).unwrap();
        let frames = turn(stack, secs(876), &mut Dropped::default());
        let datagram = frames
            .iter()
            .find(|frame| frame.len() > 42)
            .expect("it went");
        assert_eq!(&datagram[26..30], &moved);
    });
}

#[test]
fn a_link_lost_and_back_mid_lease_runs_init_reboot_and_keeps_the_address() {
    leasing!(|stack| {
        bound(stack, at(0));
        link_down(stack);
        quiet(stack, secs(10));
        assert_eq!(configuration(stack).ipv4(), Some(leased_ipv4()));
        link_up(stack, 2);
        let sent = one(stack, secs(11));
        // RFC 2131, 3.2 (1) and Table 5: broadcast, 'ciaddr' zero, the
        // address requested, no server identifier.
        assert_eq!(sent.kind(), MessageType::Request);
        assert_eq!((sent.source, sent.destination), ([0; 4], [255; 4]));
        assert_eq!(sent.message().fixed.ciaddr, Ipv4Address::new([0; 4]));
        assert_eq!(
            sent.option(OptionCode::REQUESTED_ADDRESS),
            Some(OFFERED.to_vec())
        );
        assert_eq!(sent.option(OptionCode::SERVER_IDENTIFIER), None);
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Rebooting(_))
        ));
        // The address stays in use meanwhile, RFC 2131, 3.7.
        assert_eq!(configuration(stack).ipv4(), Some(leased_ipv4()));
        let version = stack.address_version();
        give(
            stack,
            secs(11),
            &Reply::new(MessageType::Ack, sent.xid()).frame(),
        );
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
        assert_eq!(stack.address_version(), version);
        assert_eq!(configuration(stack).lease().unwrap().obtained, secs(11));
    });
}

#[test]
fn the_configuration_names_the_link_the_core_last_saw_and_a_change_of_it_moves_the_count() {
    use oer_protocols_network_contracts_ethernet::{LinkSnapshot, LinkState};
    leasing!(|stack| {
        assert_eq!(configuration(stack).link, LinkSnapshot::DOWN);
        bound(stack, at(0));
        let up = configuration(stack).link;
        assert_eq!((up.state, up.epoch), (LinkState::Up, 1));
        let changes = stack.configuration_changes();
        link_down(stack);
        quiet(stack, secs(10));
        // The lease and its address stay; the link that carried them went.
        let down = configuration(stack);
        assert_eq!(down.link.state, LinkState::Down);
        assert_eq!(down.ipv4(), Some(leased_ipv4()));
        assert!(matches!(
            down.address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
        assert_ne!(stack.configuration_changes(), changes);
        link_up(stack, 2);
        one(stack, secs(11));
        let again = configuration(stack).link;
        assert_eq!((again.state, again.epoch), (LinkState::Up, 2));
    });
}

#[test]
fn a_nak_to_init_reboot_starts_discovery_without_the_address() {
    leasing!(|stack| {
        bound(stack, at(0));
        link_down(stack);
        quiet(stack, secs(10));
        link_up(stack, 2);
        let sent = one(stack, secs(11));
        give(
            stack,
            secs(11),
            &Reply::new(MessageType::Nak, sent.xid()).frame(),
        );
        assert_eq!(configuration(stack).ipv4(), None);
        assert_discover(&one(stack, secs(11)));
    });
}

/// The link is another one from 11 s on, and nobody lets the client keep its lease, bound at 0: its REQUEST
/// goes three times, and then a DISCOVER, which is given back with its time.
fn reselecting<B>(stack: &mut Stack<B>) -> (Instant, Sent) {
    bound(stack, at(0));
    link_down(stack);
    quiet(stack, secs(10));
    link_up(stack, 2);
    let first = one(stack, secs(11));
    // The DISCOVER's schedule: 250 ms doubling, each wait less up to a
    // quarter; the same transaction throughout.
    let mut last = secs(11);
    for (nominal, sends) in [
        (250, MessageType::Request),
        (500, MessageType::Request),
        (1000, MessageType::Discover),
    ] {
        let due = stack.poll_deadline().unwrap();
        let wait = due.as_micros() - last.as_micros();
        assert!(
            (nominal * 750..=nominal * 1000).contains(&wait),
            "{wait} µs for {nominal} ms"
        );
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Rebooting(_))
        ));
        quiet(stack, Instant::from_micros(due.as_micros() - 1));
        let sent = one(stack, due);
        assert_eq!(sent.kind(), sends);
        assert_eq!(
            sent.option(OptionCode::REQUESTED_ADDRESS),
            Some(OFFERED.to_vec())
        );
        assert_eq!(sent.option(OptionCode::SERVER_IDENTIFIER), None);
        last = due;
        if sends == MessageType::Discover {
            assert_ne!(assert_discovers(&sent), first.xid());
            assert_reselecting(stack);
            return (due, sent);
        }
        assert_eq!(sent.xid(), first.xid());
        assert_eq!(sent.message().fixed.ciaddr, Ipv4Address::new([0; 4]));
    }
    unreachable!("the last one is the DISCOVER");
}

/// The client asks anew, and uses its lease, the one that the first ACK granted.
fn assert_reselecting<B>(stack: &Stack<B>) {
    let configured = configuration(stack);
    assert!(matches!(
        configured.address,
        AddressState::Dhcp(DhcpState::Reselecting(_))
    ));
    assert_eq!(configured.ipv4(), Some(leased_ipv4()));
    assert_eq!(configured.lease().unwrap().expires, secs(1000));
}

/// Another network's server has no record of this client and says nothing to its REQUEST: the client asks
/// anew, and has that network's address once it is granted. The one before is in use until then.
#[test]
fn a_client_in_another_network_gets_its_address() {
    leasing!(|stack| {
        let (due, discover) = reselecting(stack);
        let version = stack.address_version();
        let moved = [10, 9, 8, 7];
        let gateway = [10, 9, 8, 1];
        let of_it = |kind| {
            let mut reply = Reply::new(kind, discover.xid());
            (reply.yiaddr, reply.to, reply.from) = (moved, moved, gateway);
            reply.server = Some(gateway);
            reply.options = with(ack_options(), OptionCode::ROUTER, Some(gateway.to_vec()));
            reply.frame()
        };
        give(stack, due, &of_it(MessageType::Offer));
        let request = one(stack, due);
        assert_eq!(request.kind(), MessageType::Request);
        assert_eq!((request.source, request.destination), ([0; 4], [255; 4]));
        assert_eq!(
            request.option(OptionCode::REQUESTED_ADDRESS),
            Some(moved.to_vec())
        );
        assert_eq!(
            request.option(OptionCode::SERVER_IDENTIFIER),
            Some(gateway.to_vec())
        );
        assert_reselecting(stack);
        assert_eq!(stack.address_version(), version);
        give(stack, due, &of_it(MessageType::Ack));
        assert_ne!(stack.address_version(), version);
        let configured = configuration(stack);
        assert!(matches!(
            configured.address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
        assert_eq!(
            configured.ipv4().unwrap().address(),
            Ipv4Address::new(moved)
        );
    });
}

/// Our own server was away for a while: it gives the same address again, and nothing that uses it ends.
#[test]
fn a_server_that_is_back_gives_the_same_address_and_ends_nothing() {
    leasing!(|stack| {
        reselecting(stack);
        let version = stack.address_version();
        for _ in 0..4 {
            let due = stack.poll_deadline().unwrap();
            assert_discovers(&one(stack, due));
            assert_reselecting(stack);
        }
        let due = stack.poll_deadline().unwrap();
        let xid = assert_discovers(&one(stack, due));
        give(stack, due, &Reply::new(MessageType::Offer, xid).frame());
        assert_selecting_request(&one(stack, due), xid);
        give(stack, due, &Reply::new(MessageType::Ack, xid).frame());
        assert_eq!(stack.address_version(), version);
        let lease = configuration(stack).lease().unwrap();
        assert_eq!((lease.ipv4, lease.obtained), (leased_ipv4(), due));
    });
}

/// Nobody ever answers: the address goes at the lease's end, and no repeat moves that.
#[test]
fn a_client_that_nobody_answers_has_its_address_until_the_lease_ends() {
    leasing!(|stack| {
        let (mut now, _) = reselecting(stack);
        let version = stack.address_version();
        let mut passes = Passes::default();
        while now < secs(1000) {
            passes.one();
            assert_reselecting(stack);
            assert_eq!(stack.address_version(), version);
            now = stack.poll_deadline().unwrap();
            assert_discovers(&one(stack, now));
        }
        assert_eq!(now, secs(1000));
        assert_ne!(stack.address_version(), version);
        assert_eq!(configuration(stack).ipv4(), None);
        assert_eq!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Selecting)
        );
    });
}

/// Behind an OFFER the lease is held as before it: until its end, over a REQUEST that nobody answers, and not over
/// a NAK.
#[test]
fn a_lease_is_held_behind_an_offer_too() {
    for refused in [false, true] {
        leasing!(|stack| {
            let (due, discover) = reselecting(stack);
            give(
                stack,
                due,
                &Reply::new(MessageType::Offer, discover.xid()).frame(),
            );
            assert_selecting_request(&one(stack, due), discover.xid());
            assert_reselecting(stack);
            if refused {
                give(
                    stack,
                    due,
                    &Reply::new(MessageType::Nak, discover.xid()).frame(),
                );
                assert_eq!(configuration(stack).ipv4(), None);
                assert_discover(&one(stack, due));
                return;
            }
            for _ in 0..4 {
                let due = stack.poll_deadline().unwrap();
                assert_selecting_request(&one(stack, due), discover.xid());
            }
            let due = stack.poll_deadline().unwrap();
            assert_ne!(assert_discovers(&one(stack, due)), discover.xid());
            assert_reselecting(stack);
        });
    }
}

/// A link that is back once more is asked for the lease again, before anything is discovered.
#[test]
fn a_link_back_while_a_client_asks_anew_is_asked_for_the_lease() {
    leasing!(|stack| {
        reselecting(stack);
        link_down(stack);
        quiet(stack, secs(20));
        assert_reselecting(stack);
        link_up(stack, 3);
        let sent = one(stack, secs(21));
        assert_eq!(sent.kind(), MessageType::Request);
        give(
            stack,
            secs(21),
            &Reply::new(MessageType::Ack, sent.xid()).frame(),
        );
        assert_eq!(configuration(stack).lease().unwrap().obtained, secs(21));
    });
}

#[test]
fn an_ack_to_a_late_init_reboot_repeat_confirms_the_lease() {
    leasing!(|stack| {
        bound(stack, at(0));
        link_down(stack);
        link_up(stack, 2);
        let first = one(stack, secs(11));
        let mut due = secs(11);
        for _ in 0..2 {
            due = stack.poll_deadline().unwrap();
            one(stack, due);
        }
        let version = stack.address_version();
        give(
            stack,
            due,
            &Reply::new(MessageType::Ack, first.xid()).frame(),
        );
        let configured = configuration(stack);
        assert!(matches!(
            configured.address,
            AddressState::Dhcp(DhcpState::Bound(_))
        ));
        assert_eq!(configured.ipv4(), Some(leased_ipv4()));
        assert_eq!(stack.address_version(), version);
        // It counts from the transaction's first REQUEST.
        assert_eq!(configured.lease().unwrap().obtained, secs(11));
        assert_eq!(
            stack.poll_deadline(),
            Some(configured.lease().unwrap().renew)
        );
    });
}

#[test]
fn a_link_back_without_a_lease_discovers_at_once_with_a_new_transaction() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        one(stack, stack.poll_deadline().unwrap());
        link_down(stack);
        quiet(stack, secs(1));
        link_up(stack, 2);
        let sent = one(stack, at(1100));
        assert_ne!(assert_discover(&sent), xid);
        // From the first wait again.
        let wait = stack.poll_deadline().unwrap().as_micros() - at(1100).as_micros();
        assert!((187_500..=250_000).contains(&wait));
    });
}

#[test]
fn the_same_link_seen_again_restarts_nothing() {
    leasing!(|stack| {
        link_up(stack, 1);
        assert_discover(&one(stack, at(0)));
        quiet(stack, at(10));
        quiet(stack, at(20));
    });
}

#[test]
fn the_lease_expires_during_a_link_loss() {
    leasing!(|stack| {
        bound(stack, at(0));
        link_down(stack);
        quiet(stack, secs(999));
        let version = stack.address_version();
        quiet(stack, secs(1000));
        assert_eq!(configuration(stack).ipv4(), None);
        assert_ne!(stack.address_version(), version);
        link_up(stack, 2);
        assert_discover(&one(stack, secs(1001)));
    });
}

#[test]
fn foreign_and_malformed_messages_are_counted_and_change_nothing() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        let before = configuration(stack);
        let deadline = stack.poll_deadline();
        let wrong_xid = Reply::new(MessageType::Ack, xid.wrapping_add(1));
        let mut foreign = Reply::new(MessageType::Ack, xid);
        foreign.chaddr = MOVED;
        let mut request = Reply::new(MessageType::Ack, xid);
        request.op = Op::Request;
        let mut no_server = Reply::new(MessageType::Ack, xid);
        no_server.server = None;
        let mut no_mask = Reply::new(MessageType::Ack, xid);
        no_mask.options = with(ack_options(), OptionCode::SUBNET_MASK, None);
        let mut gapped_mask = Reply::new(MessageType::Ack, xid);
        gapped_mask.options = with(
            ack_options(),
            OptionCode::SUBNET_MASK,
            Some(vec![255, 0, 255, 0]),
        );
        let mut no_time = Reply::new(MessageType::Ack, xid);
        no_time.options = with(ack_options(), OptionCode::LEASE_TIME, None);
        let mut zero_time = Reply::new(MessageType::Ack, xid);
        zero_time.options = with(ack_options(), OptionCode::LEASE_TIME, Some(vec![0; 4]));
        let mut far_router = Reply::new(MessageType::Ack, xid);
        far_router.options = with(ack_options(), OptionCode::ROUTER, Some(vec![10, 0, 0, 1]));
        let mut ragged_dns = Reply::new(MessageType::Ack, xid);
        ragged_dns.options = with(
            ack_options(),
            OptionCode::DOMAIN_NAME_SERVER,
            Some(vec![1, 1, 1]),
        );
        let mut broadcast_address = Reply::new(MessageType::Ack, xid);
        broadcast_address.yiaddr = [192, 0, 2, 255];
        let offer = Reply::new(MessageType::Offer, xid);
        let cases: Vec<(Vec<u8>, DhcpDrop)> = vec![
            (wrong_xid.frame(), DhcpDrop::Transaction),
            (foreign.frame(), DhcpDrop::Foreign),
            (request.frame(), DhcpDrop::NotReply),
            (no_server.frame(), DhcpDrop::NoServer),
            (no_mask.frame(), DhcpDrop::Lease(LeaseFault::Mask)),
            (gapped_mask.frame(), DhcpDrop::Lease(LeaseFault::Mask)),
            (no_time.frame(), DhcpDrop::Lease(LeaseFault::Time)),
            (zero_time.frame(), DhcpDrop::Lease(LeaseFault::Time)),
            (far_router.frame(), DhcpDrop::Lease(LeaseFault::Router)),
            (ragged_dns.frame(), DhcpDrop::Lease(LeaseFault::Servers)),
            (
                broadcast_address.frame(),
                DhcpDrop::Lease(LeaseFault::Address),
            ),
            (offer.frame(), DhcpDrop::Unexpected),
        ];
        for (frame, drop) in cases {
            let dropped = give(stack, at(1), &frame);
            assert_eq!(dropped.0, [NetEvent::Dhcp(drop)], "{drop:?}");
            assert_eq!(configuration(stack), before, "{drop:?}");
            assert_eq!(stack.poll_deadline(), deadline);
            quiet(stack, at(1));
        }
        // A message cut short, and one without the magic cookie.
        let mut short = Reply::new(MessageType::Ack, xid).frame();
        let cut = short.len() - 100;
        short.truncate(cut);
        // The IPv4 and UDP lengths still claim the whole: a malformed frame.
        assert_eq!(give(stack, at(1), &short).0, [NetEvent::Malformed]);
        let message = &Reply::new(MessageType::Ack, xid).frame()[42..42 + 200];
        let truncated = udp_from(SERVER, SERVER_IP, OFFERED, (67, 68), message);
        assert_eq!(
            give(stack, at(1), &truncated).0,
            [NetEvent::Dhcp(DhcpDrop::Malformed(
                oer_protocols_network_wire::dhcp::DhcpError::Truncated
            ))]
        );
        // From a port that is no server's.
        let stray = udp_from(SERVER, SERVER_IP, OFFERED, (1067, 68), b"x");
        assert_eq!(give(stack, at(1), &stray).0, [NetEvent::NoSocket]);
        assert_eq!(configuration(stack), before);
    });
}

#[test]
fn an_offer_of_no_host_or_from_no_host_is_refused() {
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        let mut from_nowhere = Reply::new(MessageType::Offer, xid);
        from_nowhere.from = [0; 4];
        let mut multicast = Reply::new(MessageType::Offer, xid);
        multicast.yiaddr = [224, 0, 0, 1];
        for reply in [from_nowhere, multicast] {
            assert_eq!(
                give(stack, at(10), &reply.frame()).0,
                [NetEvent::Dhcp(DhcpDrop::Offer)]
            );
            quiet(stack, at(10));
        }
    });
}

/// RFC 6842, 3: a reply that returns another client's identifier is for that
/// client, whatever its 'chaddr' and 'xid' say. One that returns ours, or
/// none, as RFC 2131's servers do, is taken.
#[test]
fn a_reply_to_another_identifier_is_not_ours() {
    let ours = [1, 2, 0, 0, 0, 0, 1];
    let identified = |kind, xid, identifier: &[u8]| {
        let mut reply = Reply::new(kind, xid);
        reply
            .options
            .push((OptionCode::CLIENT_IDENTIFIER, identifier.to_vec()));
        reply.frame()
    };
    leasing!(|stack| {
        link_up(stack, 1);
        let xid = assert_discover(&one(stack, at(0)));
        for other in [&[1, 2, 0, 0, 0, 0, 9][..], &ours[..6], &[0, 7]] {
            assert_eq!(
                give(stack, at(1), &identified(MessageType::Offer, xid, other)).0,
                [NetEvent::Dhcp(DhcpDrop::Identifier)]
            );
            quiet(stack, at(1));
        }
        assert_eq!(
            give(stack, at(2), &identified(MessageType::Offer, xid, &ours)).0,
            []
        );
        assert_eq!(one(stack, at(2)).kind(), MessageType::Request);
        for kind in [MessageType::Ack, MessageType::Nak] {
            assert_eq!(
                give(stack, at(3), &identified(kind, xid, &[0, 7])).0,
                [NetEvent::Dhcp(DhcpDrop::Identifier)]
            );
        }
        assert_eq!(
            give(stack, at(3), &identified(MessageType::Ack, xid, &ours)).0,
            []
        );
        assert!(configuration(stack).lease().is_some());
    });
}

#[test]
fn a_duplicate_ack_in_bound_is_unexpected() {
    leasing!(|stack| {
        let xid = bound(stack, at(0));
        let lease = configuration(stack);
        assert_eq!(
            give(stack, secs(1), &Reply::new(MessageType::Ack, xid).frame()).0,
            [NetEvent::Dhcp(DhcpDrop::Unexpected)]
        );
        assert_eq!(configuration(stack), lease);
    });
}

fn times_of<B>(stack: &mut Stack<B>, t1: Option<u32>, t2: Option<u32>) -> (u64, u64) {
    let mut options = ack_options();
    if let Some(t1) = t1 {
        options.push((OptionCode::RENEWAL_TIME, t1.to_be_bytes().to_vec()));
    }
    if let Some(t2) = t2 {
        options.push((OptionCode::REBINDING_TIME, t2.to_be_bytes().to_vec()));
    }
    bound_with(stack, at(0), options);
    let lease = configuration(stack).lease().unwrap();
    (
        lease.renew.as_micros() / 1_000_000,
        lease.rebind.as_micros() / 1_000_000,
    )
}

/// Each case on a brand of its own, as a brand claims once.
macro_rules! times {
    ($t1:expr, $t2:expr) => {{
        let mut times = (0, 0);
        run(dhcp_interface(), |stack| times = times_of(stack, $t1, $t2));
        times
    }};
}

fn micros_of<B>(stack: &mut Stack<B>, t1: Option<u32>, t2: Option<u32>) -> (u64, u64) {
    times_of(stack, t1, t2);
    let lease = configuration(stack).lease().unwrap();
    (lease.renew.as_micros(), lease.rebind.as_micros())
}

macro_rules! times_micros {
    ($t1:expr, $t2:expr) => {{
        let mut times = (0, 0);
        run(dhcp_interface(), |stack| times = micros_of(stack, $t1, $t2));
        times
    }};
}

#[test]
fn a_lease_takes_the_servers_t1_and_t2_when_they_are_in_order() {
    // A lease of 1000 s.
    assert_eq!(times!(Some(100), Some(200)), (100, 200));
    // T1 alone: T2 three quarters of the way from it to the end.
    assert_eq!(times!(Some(200), None), (200, 800));
    // T2 alone: T1 half the lease, or half T2 when T2 comes first, so T1
    // stays before T2.
    assert_eq!(times!(None, Some(300)), (150, 300));
    assert_eq!(times!(None, Some(900)), (500, 900));
    // Out of order, or past the end: the defaults.
    assert_eq!(times!(Some(900), Some(200)), (500, 875));
    assert_eq!(times!(Some(2000), None), (500, 875));
    // One of them equal to the lease and the other not said: the defaults too.
    assert_eq!(times!(Some(1000), None), (500, 875));
    assert_eq!(times!(None, Some(1000)), (500, 875));
}

#[test]
fn an_infinite_lease_is_kept_for_its_value() {
    leasing!(|stack| {
        bound_with(
            stack,
            at(0),
            with(ack_options(), OptionCode::LEASE_TIME, Some(vec![0xFF; 4])),
        );
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(lease.expires.as_micros(), u64::from(u32::MAX) * 1_000_000);
    });
}

#[test]
fn more_dns_servers_than_a_lease_holds_keep_the_first() {
    leasing!(|stack| {
        let servers = [[1, 1, 1, 1], [8, 8, 8, 8], [9, 9, 9, 9], [4, 4, 4, 4]];
        bound_with(
            stack,
            at(0),
            with(
                ack_options(),
                OptionCode::DOMAIN_NAME_SERVER,
                Some(servers.concat()),
            ),
        );
        let lease = configuration(stack).lease().unwrap();
        assert_eq!(
            lease.dns.as_slice(),
            servers[..crate::DNS_SERVERS]
                .iter()
                .copied()
                .map(Ipv4Address::new)
                .collect::<Vec<_>>()
        );
    });
}

#[test]
fn secs_counts_from_the_start_of_the_acquisition() {
    leasing!(|stack| {
        link_up(stack, 1);
        one(stack, at(0));
        let mut late = None;
        let mut passes = Passes::default();
        while late.is_none() {
            passes.one();
            let due = stack.poll_deadline().unwrap();
            let sent = one(stack, due);
            if due >= secs(3) {
                late = Some((due, sent.message().fixed.secs.get()));
            }
        }
        let (due, seconds) = late.unwrap();
        assert_eq!(u64::from(seconds), due.as_micros() / 1_000_000);
    });
}

#[test]
fn data_leaves_a_neighbor_entry_for_the_renewal() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        // Two entries: data takes one, the second stays for control.
        let block = filled(stack.pool(), b"one");
        stack.send(secs(400), &socket, peer(), block).unwrap();
        let other = Remote {
            address: Ipv4Address::new([192, 0, 2, 3]),
            port: 7,
        };
        let block = filled(stack.pool(), b"two");
        let refused = stack.send(secs(400), &socket, other, block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NeighborsFull);
        stack.pool().give(refused.block);
        // The data's neighbor answers, its datagram stays on.
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED);
        stack.input(secs(400), &reply, &mut ());
        // T1: the renewal finds its entry.
        let frames = turn(stack, secs(500), &mut Dropped::default());
        assert!(
            frames.iter().any(|frame| frame[12..14] == [8, 6]),
            "ARP for the server"
        );
        server_answers_arp(stack, secs(500));
        assert_extension(&one(stack, secs(500)), Extension::Renewal);
    });
}

#[test]
fn a_static_interface_has_no_client_and_its_port_68_is_a_socket() {
    world!(|stack| {
        assert!(matches!(
            stack.configuration().address,
            AddressState::Given(_)
        ));
        assert_eq!(stack.configuration().lease(), None);
        let socket = stack.open(68, best_effort()).unwrap();
        let datagram = udp_frame(67, 68, b"to a socket");
        stack.input(at(0), &datagram, &mut ());
        assert!(stack.receive(&socket).unwrap().is_some());
    });
}

#[test]
fn a_lost_address_drops_the_echo_replies_owed() {
    leasing!(|stack| {
        bound(stack, at(0));
        let free = stack.pool().free();
        let mut dropped = Dropped::default();
        let request = super::echo::icmp_frame(OFFERED, &super::echo::echo(1, b"ping"));
        stack.input(secs(990), &request, &mut dropped);
        assert!(dropped.0.is_empty());
        assert_eq!(stack.pool().free(), free - 1);
        stack.tick(secs(1000), &mut dropped);
        assert!(
            dropped
                .0
                .contains(&NetEvent::Icmp(crate::IcmpDrop::Readdressed))
        );
        assert_eq!(stack.pool().free(), free);
    });
}

#[test]
fn a_router_that_is_no_host_is_none_and_the_next_one_counts() {
    leasing!(|stack| {
        bound_with(
            stack,
            at(0),
            with(ack_options(), OptionCode::ROUTER, Some(vec![0, 0, 0, 0])),
        );
        assert_eq!(configuration(stack).ipv4().unwrap().gateway(), None);
    });
    leasing!(|stack| {
        bound_with(
            stack,
            at(0),
            with(
                ack_options(),
                OptionCode::ROUTER,
                Some([[0, 0, 0, 0], SERVER_IP].concat()),
            ),
        );
        assert_eq!(
            configuration(stack).ipv4().unwrap().gateway(),
            Some(Ipv4Address::new(SERVER_IP))
        );
    });
}

#[test]
fn a_neighbor_data_holds_takes_no_second_entry_even_once_expired() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED);
        let block = filled(stack.pool(), b"one");
        stack.send(secs(10), &socket, peer(), block).unwrap();
        stack.input(secs(10), &reply, &mut ());
        // Its entry expires with the datagram still waiting; a second
        // datagram to the same peer reuses it in place.
        let block = filled(stack.pool(), b"two");
        stack.send(secs(100), &socket, peer(), block).unwrap();
    });
}

// Review of #1187 at cdf1ecc74: its seven counterexamples, as regressions.

#[test]
fn an_echo_s_end_releases_the_neighbors_wait_counter() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(10);
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED);
        stack.input(now, &reply, &mut ());
        let request = super::echo::icmp_frame(OFFERED, &super::echo::echo(1, b"ping"));
        stack.input(now, &request, &mut ());
        let socket = stack.open_local(6000, best_effort()).unwrap();
        let next = Remote {
            address: Ipv4Address::new([192, 0, 2, 3]),
            port: 7,
        };
        assert_eq!(
            stack.declare(now, &socket, next, octets(16), 1).err(),
            Some(SendRefusal::NeighborsFull)
        );
        let seen = stack.neighbors_changed();
        let demand = stack.poll_demand(now).unwrap();
        assert_eq!(demand.ready().class, Class::Control);
        stack
            .transmit(now, demand.grant(), unproduced, |_| true, &())
            .unwrap();
        assert_ne!(
            stack.neighbors_changed(),
            seen,
            "a held producer learns that a neighbor can be used"
        );
        assert!(stack.declare(now, &socket, next, octets(16), 2).is_ok());
    });
}

#[test]
fn an_echo_refused_for_good_releases_the_neighbors_wait_counter() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(10);
        let reply = arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED);
        stack.input(now, &reply, &mut ());
        let request = super::echo::icmp_frame(OFFERED, &super::echo::echo(1, b"ping"));
        stack.input(now, &request, &mut ());
        let seen = stack.neighbors_changed();
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(now).unwrap();
        assert!(
            stack
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .is_err()
        );
        assert_ne!(stack.neighbors_changed(), seen);
        assert_eq!(stack.poll_demand(now), None);
    });
}

#[test]
fn a_cached_neighbor_data_does_not_hold_takes_the_reserve_like_any_other() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(10);
        let other_ip = [192, 0, 2, 3];
        for (hardware, ip) in [(PEER, PEER_IP), (MOVED, other_ip)] {
            stack.input(
                now,
                &arp_frame(Operation::Reply, (hardware, ip), OFFERED),
                &mut (),
            );
        }
        let socket = stack.open_local(6000, best_effort()).unwrap();
        let _first = stack.declare(now, &socket, peer(), octets(16), 3).unwrap();
        let second = stack.declare(
            now,
            &socket,
            Remote {
                address: Ipv4Address::new(other_ip),
                port: 7,
            },
            octets(16),
            4,
        );
        assert_eq!(second.err(), Some(SendRefusal::NeighborsFull));
        // The entry data holds stays its own, expired too.
        assert!(
            stack
                .declare(secs(100), &socket, peer(), octets(16), 5)
                .is_ok()
        );
    });
}

/// What a socket prepared for a neighbor no work of its own needs any
/// more takes no reserve: with the data's share of the table held by
/// another's work, the next datagram is refused as any other would be.
#[test]
fn a_prepared_neighbor_no_work_needs_takes_the_reserve_like_any_other() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(10);
        let other = Remote {
            address: Ipv4Address::new([192, 0, 2, 3]),
            port: 7,
        };
        for (hardware, ip) in [(PEER, PEER_IP), (MOVED, other.address.octets())] {
            stack.input(
                now,
                &arp_frame(Operation::Reply, (hardware, ip), OFFERED),
                &mut (),
            );
        }
        let first = stack.open_local(6000, best_effort()).unwrap();
        let _work = stack.declare(now, &first, peer(), octets(16), 3).unwrap();
        // The producer takes its offer back: nothing of the socket's runs.
        assert_eq!(
            stack.withdraw_declared(&first, |_| crate::TagState::Stale),
            1
        );
        let second = stack.open_local(6001, best_effort()).unwrap();
        let _held = stack.declare(now, &second, other, octets(16), 4).unwrap();
        assert_eq!(
            stack.declare(now, &first, peer(), octets(16), 5).err(),
            Some(SendRefusal::NeighborsFull)
        );
    });
}

/// With a DHCP client keeping its reserve, what a socket prepared stays
/// its own while it holds: bursts of declarations, and declarations each
/// sent before the next, prepare once.
#[test]
fn a_prepared_remote_is_prepared_once_under_the_dhcp_reserve() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(10);
        stack.input(
            now,
            &arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED),
            &mut (),
        );
        let socket = stack.open_local(6000, best_effort()).unwrap();
        let before = stack.prepares();
        let mut tag = 0;
        // Four bursts of declarations, as many as the socket's places, each
        // burst sent whole.
        for _ in 0..4 {
            for _ in 0..2 {
                tag += 1;
                stack
                    .declare(now, &socket, peer(), octets(16), tag)
                    .unwrap();
            }
            let mut passes = Passes::default();
            while let Some(demand) = stack.poll_demand(now) {
                passes.one();
                let _sent = stack.transmit(
                    now,
                    demand.grant(),
                    |_, _, data| data.put(&[0; 16]).map_err(|_| crate::Declined::Unwritable),
                    |_| true,
                    &(),
                );
            }
        }
        assert_eq!(stack.prepares() - before, 1, "bursts");
        // Four declarations, each sent before the next: nothing of the
        // socket's runs at the next one.
        for _ in 0..4 {
            tag += 1;
            stack
                .declare(now, &socket, peer(), octets(16), tag)
                .unwrap();
            let demand = stack.poll_demand(now).unwrap();
            let _sent = stack.transmit(
                now,
                demand.grant(),
                |_, _, data| data.put(&[0; 16]).map_err(|_| crate::Declined::Unwritable),
                |_| true,
                &(),
            );
        }
        assert_eq!(stack.prepares() - before, 1, "one at a time");
    });
}

#[test]
fn warm_data_neighbors_cannot_keep_the_renewal_from_its_server() {
    leasing!(|stack| {
        bound(stack, at(0));
        let now = secs(490);
        let other_ip = [192, 0, 2, 3];
        for (hardware, ip) in [(PEER, PEER_IP), (MOVED, other_ip)] {
            stack.input(
                now,
                &arp_frame(Operation::Reply, (hardware, ip), OFFERED),
                &mut (),
            );
        }
        let socket = stack.open_local(6000, best_effort()).unwrap();
        let _first = stack.declare(now, &socket, peer(), octets(16), 6).unwrap();
        let _second = stack.declare(
            now,
            &socket,
            Remote {
                address: Ipv4Address::new(other_ip),
                port: 7,
            },
            octets(16),
            7,
        );
        stack.tick(secs(500), &mut ());
        assert!(matches!(
            stack.configuration().address,
            AddressState::Dhcp(DhcpState::Renewing(_))
        ));
        let ready: Vec<_> = finite(stack.demands(secs(500), &())).collect();
        assert!(
            ready
                .iter()
                .any(|work| work.ready().class == Class::Control),
            "T1 owes a renewal or its server's ARP: {ready:?}"
        );
    });
}

#[test]
fn an_ack_already_expired_from_its_request_enables_no_address() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        let now = secs(2);
        // A tick comes before intake, as in a service's turn.
        stack.tick(now, &mut ());
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.options = with(
            ack_options(),
            OptionCode::LEASE_TIME,
            Some(1_u32.to_be_bytes().to_vec()),
        );
        assert_eq!(
            give(stack, now, &ack.frame()).0,
            [NetEvent::Dhcp(DhcpDrop::Lease(LeaseFault::Expired))]
        );
        assert!(stack.configuration().ipv4().is_none());
        assert_eq!(
            stack.configuration().address,
            AddressState::Dhcp(DhcpState::Requesting)
        );
    });
}

#[test]
fn a_late_expired_ack_publishes_no_user_data_before_the_next_tick() {
    leasing!(|stack| {
        let xid = requesting(stack, at(0));
        let now = secs(2);
        stack.tick(now, &mut ());
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.options = with(
            ack_options(),
            OptionCode::LEASE_TIME,
            Some(1_u32.to_be_bytes().to_vec()),
        );
        give(stack, now, &ack.frame());
        let socket = stack.open(7, best_effort()).unwrap();
        let block = filled(stack.pool(), b"expired");
        let to = Remote {
            address: Ipv4Address::new([255; 4]),
            port: 7,
        };
        let refused = stack.send(now, &socket, to, block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoAddress);
        stack.pool().give(refused.block);
    });
}

#[test]
fn a_renewal_ack_already_past_its_end_keeps_the_lease_to_its_own_end() {
    leasing!(|stack| {
        bound(stack, at(0));
        // A rebind REQUEST at T2, its ACK of a 100 s lease 200 s late.
        let xid = assert_extension(&one(stack, secs(875)), Extension::Rebinding);
        let mut ack = Reply::new(MessageType::Ack, xid);
        ack.options = with(
            ack_options(),
            OptionCode::LEASE_TIME,
            Some(100_u32.to_be_bytes().to_vec()),
        );
        assert_eq!(
            give(stack, secs(990), &ack.frame()).0,
            [NetEvent::Dhcp(DhcpDrop::Lease(LeaseFault::Expired))]
        );
        assert_eq!(configuration(stack).lease().unwrap().expires, secs(1000));
        // At the old lease's end the address goes, as without the ACK.
        one(stack, secs(1000));
        assert_eq!(configuration(stack).ipv4(), None);
    });
}

#[test]
fn a_lease_at_its_exact_end_carries_no_send() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(7, best_effort()).unwrap();
        let block = filled(stack.pool(), b"late");
        // No tick at 1000 s yet: the send itself meets the end.
        let refused = stack.send(secs(1000), &socket, peer(), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoAddress);
        stack.pool().give(refused.block);
        let block = filled(stack.pool(), b"in time");
        assert!(stack.send(at(999_999), &socket, peer(), block).is_ok());
    });
}

#[test]
fn an_ack_with_only_an_early_t2_still_renews_before_it_rebinds() {
    leasing!(|stack| {
        bound_with(
            stack,
            at(0),
            with(
                ack_options(),
                OptionCode::REBINDING_TIME,
                Some(300_u32.to_be_bytes().to_vec()),
            ),
        );
        let lease = stack.configuration().lease().unwrap();
        assert!(lease.renew < lease.rebind, "{lease:?}");
        turn(stack, secs(150), &mut Dropped::default());
        assert!(matches!(
            configuration(stack).address,
            AddressState::Dhcp(DhcpState::Renewing(_))
        ));
    });
}

#[test]
fn t1_and_t2_stay_in_order_at_their_bounds() {
    // T2 of one second: T1 half of it.
    assert_eq!(times_micros!(None, Some(1)), (500_000, 1_000_000));
    // T2 at half the lease: T1 half of T2, not equal to it.
    assert_eq!(times_micros!(None, Some(500)), (250_000_000, 500_000_000));
    // A zero T2 cannot follow any T1: the defaults.
    assert_eq!(times_micros!(None, Some(0)), (500_000_000, 875_000_000));
    // T1 a second before the end: T2 three quarters of that second on.
    assert_eq!(times_micros!(Some(999), None), (999_000_000, 999_750_000));
    // T2 equal to T1, or to the end: the defaults.
    assert_eq!(
        times_micros!(Some(300), Some(300)),
        (500_000_000, 875_000_000)
    );
    assert_eq!(
        times_micros!(Some(300), Some(1000)),
        (500_000_000, 875_000_000)
    );
}

/// An outcome of a message that is not the one owed changes nothing.
#[test]
fn the_outcome_of_another_message_leaves_the_owed_one() {
    let mut client = crate::dhcp::Client::new(Eui48::new(LOCAL), Mtu::ETHERNET, 1);
    let mut serials = crate::serial::Serials::new();
    client.link_up(at(0), 1, &mut serials);
    let owed = client.owed().unwrap();
    let another = serials.next();
    client.sent(at(1), another);
    assert_eq!(client.owed(), Some(owed));
    client.refused(at(1), another);
    assert_eq!(client.owed(), Some(owed));
    client.refused(at(1), owed);
    assert_eq!(client.owed(), None);
    assert!(client.deadline().is_some(), "its repeat has its time");
}

/// The configuration's count moves with the client's state, and not with a
/// tick that changes nothing.
#[test]
fn a_tick_moves_the_configuration_s_count_only_with_the_state() {
    leasing!(|stack| {
        bound(stack, at(0));
        let changes = stack.configuration_changes();
        stack.tick(secs(100), &mut ());
        assert_eq!(stack.configuration_changes(), changes, "nothing was due");
        stack.tick(secs(500), &mut ());
        assert_ne!(stack.configuration_changes(), changes, "T1");
    });
}

/// While a renewal is owed, the life of the server's neighbor is the one
/// waited for, not another's.
#[test]
fn an_owed_renewal_waits_for_its_server_s_neighbor_alone() {
    leasing!(|stack| {
        bound(stack, at(0));
        stack.input(
            secs(450),
            &arp_frame(Operation::Reply, (PEER, PEER_IP), OFFERED),
            &mut (),
        );
        stack.input(
            secs(460),
            &arp_frame(Operation::Reply, (SERVER, SERVER_IP), OFFERED),
            &mut (),
        );
        stack.tick(secs(500), &mut ());
        assert_eq!(stack.poll_deadline(), Some(secs(520)));
    });
}

/// A link that goes down takes the owed renewal with it, and at once the question for its
/// server's neighbor: no time of the client is due then. Up again, the client asks everybody.
#[test]
fn a_link_that_goes_down_asks_no_more_for_the_renewal_s_server() {
    leasing!(|stack| {
        bound(stack, at(0));
        stack.tick(secs(500), &mut ());
        assert!(
            stack.poll_demand(secs(500)).is_some(),
            "the server's neighbor"
        );
        link_down(stack);
        stack.observe_link(secs(500));
        assert!(stack.poll_demand(secs(500)).is_none());
        // T2, and no repeat of the question before it.
        assert_eq!(stack.poll_deadline(), Some(secs(875)));
    });
}

/// The refusal of a request for the server's neighbor is the renewal's: its
/// next try comes at its time, half of what is left to T2.
#[test]
fn a_refused_request_for_the_server_refuses_the_renewal() {
    leasing!(|stack| {
        bound(stack, at(0));
        stack.tick(secs(500), &mut ());
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(secs(500)).unwrap();
        let refused = stack.transmit(secs(500), demand.grant(), unproduced, |_| true, &());
        assert!(matches!(refused, Err(Unsent::SlotTooShort)));
        assert!(stack.poll_demand(secs(500)).is_none());
        let next = stack.poll_deadline().unwrap();
        assert_eq!(next.as_micros(), 687_500_000);
    });
}

/// The refusal of a request for another neighbor is not.
#[test]
fn a_refused_request_for_another_neighbor_leaves_the_renewal_owed() {
    leasing!(|stack| {
        bound(stack, at(0));
        let socket = stack.open(6000, best_effort()).unwrap();
        // Asked before T1: the first request of the table.
        let block = filled(stack.pool(), b"data");
        let sent = stack.send(secs(499), &socket, peer(), block).unwrap();
        stack.tick(secs(500), &mut ());
        stack.port_mut().room = Some(0);
        let demand = stack.poll_demand(secs(500)).unwrap();
        let refused = stack.transmit(secs(500), demand.grant(), unproduced, |_| true, &());
        assert!(matches!(refused, Err(Unsent::SlotTooShort)));
        assert_eq!(finished(stack.take_result(sent)), Outcome::Rejected);
        assert!(
            stack.poll_demand(secs(500)).is_some(),
            "the server's request is still owed"
        );
    });
}

/// A renewal comes by its time, between two turns of a batch.
#[test]
fn a_renewal_goes_before_the_rest_of_a_batch() {
    leasing!(|stack| {
        bound(stack, at(0));
        // The server is met just before T1, so its REQUEST needs no question first.
        let now = secs(499);
        stack.tick(now, &mut ());
        let met = arp_frame(Operation::Request, (SERVER, SERVER_IP), OFFERED);
        stack.input(now, &met, &mut ());
        while stack.poll_demand(now).is_some() {
            send_next(stack, now).unwrap();
        }
        let server = Remote {
            address: Ipv4Address::new(SERVER_IP),
            port: 7,
        };
        for port in [5000, 5001] {
            let socket = stack.open(port, best_effort()).unwrap();
            for _ in 0..2 {
                let block = filled(stack.pool(), b"batch");
                let command = stack.send(now, &socket, server, block).unwrap();
                stack.drop_observer(command);
            }
        }
        let renews = secs(500);
        let sent = urgent_goes_first!(stack, now, stack.tick(renews, &mut ()), renews);
        assert_eq!(asked(&sent).unwrap().0, MessageType::Request);
    });
}
