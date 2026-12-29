//! The DHCP server through the owner's public calls: a client's message in a
//! frame, and what goes out for it.

mod air;
mod probe;

use super::*;
use crate::{
    Ipv4, LeasePlace, LeaseTable, LeaseTime, Link, PrefixLength, Probe, Server, ServerEvent,
    Servers, Serving, ServingMtu, Terms, TermsRefused,
};
use oer_portable_values_bounded::{Entries, Filled};
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_network_wire::dhcp::{
    self as wire, DhcpError, DhcpMessage, ElapsedSeconds, Fixed, Flags, HardwareType, MessageType,
    Op, OptionCode,
};
use std::boxed::Box;

/// A core whose interface serves.
type Access<B> = NetworkOwner<'static, B, SIZE, 2, 2, 2, 2, BLOCKS, Port, u32, Server<'static>>;

const DNS: [u8; 4] = [192, 0, 2, 53];
const FIRST: u8 = 100;
const CLIENT: [u8; 6] = [2, 0, 0, 0, 0, 0x51];
const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 0x52];
const THIRD: [u8; 6] = [2, 0, 0, 0, 0, 0x53];
const ANY: [u8; 4] = [0; 4];
const ALL: [u8; 4] = [255; 4];
const LEASE: u32 = 600;
const OFFER: u32 = 30;
const KEPT: u32 = 20;
const DECLINED: u32 = 100;

fn secs(seconds: u32) -> Instant {
    at(seconds * 1000)
}

/// The `index`-th address leased.
const fn leased(index: u8) -> [u8; 4] {
    [192, 0, 2, FIRST + index]
}

fn terms() -> Serving {
    Serving {
        address: Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        first: Ipv4Address::new(leased(0)),
        router: Some(Ipv4Address::new(OUR_IP)),
        servers: Servers::of([Ipv4Address::new(DNS)]),
        lease: LeaseTime::from_secs(LEASE).unwrap(),
        offer: Duration::from_secs(OFFER),
        kept: Duration::from_secs(KEPT),
        declined: Duration::from_secs(DECLINED),
        probe: Probe::Never,
        link: Link::OthersMayServe,
    }
}

fn alone() -> Serving {
    Serving {
        link: Link::WeAloneServe,
        ..terms()
    }
}

/// An empty table of `PLACES` addresses, as after a reboot.
fn table<const PLACES: usize>(serving: Serving) -> &'static mut LeaseTable<PLACES> {
    Box::leak(Box::new(LeaseTable::new(Terms::new(serving).unwrap())))
}

fn access<B: Brand>(right: NetworkClaim<B>, server: Server<'static>) -> Access<B> {
    let (pool, brand) = claimed(right);
    NetworkOwner::new(
        brand,
        Interface::serving(Eui48::new(LOCAL), ServingMtu::ETHERNET, AGE, server),
        pool,
        Port::default(),
    )
}

fn serve<const PLACES: usize>(
    serving: Serving,
    test: impl for<'n> FnOnce(&mut Access<LocalNetwork<'n>>),
) where
    Entries<PLACES>: Filled<PLACES>,
{
    with_local_network(|right| test(&mut access(right, table::<PLACES>(serving).server())));
}

/// A client's message in its frame.
#[derive(Clone)]
struct Ask {
    kind: MessageType,
    xid: u32,
    broadcast: bool,
    ciaddr: [u8; 4],
    giaddr: [u8; 4],
    op: Op,
    hardware: (HardwareType, u8, [u8; 6]),
    /// The IP destination.
    to: [u8; 4],
    options: Vec<(OptionCode, Vec<u8>)>,
}

impl Ask {
    fn new(kind: MessageType, client: [u8; 6]) -> Self {
        Self {
            kind,
            xid: 0x1234_5678,
            broadcast: false,
            ciaddr: ANY,
            giaddr: ANY,
            op: Op::Request,
            hardware: (HardwareType::ETHERNET, 6, client),
            to: ALL,
            options: vec![],
        }
    }

    fn with(mut self, code: OptionCode, data: &[u8]) -> Self {
        self.options.push((code, data.to_vec()));
        self
    }

    fn discover(client: [u8; 6]) -> Self {
        Self::new(MessageType::Discover, client)
    }

    /// SELECTING, RFC 2131, Table 4.
    fn select(client: [u8; 6], address: [u8; 4]) -> Self {
        Self::new(MessageType::Request, client)
            .with(OptionCode::SERVER_IDENTIFIER, &OUR_IP)
            .with(OptionCode::REQUESTED_ADDRESS, &address)
    }

    /// INIT-REBOOT.
    fn verify(client: [u8; 6], address: [u8; 4]) -> Self {
        Self::new(MessageType::Request, client).with(OptionCode::REQUESTED_ADDRESS, &address)
    }

    /// RENEWING.
    fn renew(client: [u8; 6], address: [u8; 4]) -> Self {
        Self {
            ciaddr: address,
            to: OUR_IP,
            ..Self::new(MessageType::Request, client)
        }
    }

    /// REBINDING.
    fn rebind(client: [u8; 6], address: [u8; 4]) -> Self {
        Self {
            to: ALL,
            ..Self::renew(client, address)
        }
    }

    fn release(client: [u8; 6], address: [u8; 4]) -> Self {
        Self {
            ciaddr: address,
            to: OUR_IP,
            ..Self::new(MessageType::Release, client)
        }
        .with(OptionCode::SERVER_IDENTIFIER, &OUR_IP)
    }

    fn decline(client: [u8; 6], address: [u8; 4]) -> Self {
        Self::new(MessageType::Decline, client)
            .with(OptionCode::SERVER_IDENTIFIER, &OUR_IP)
            .with(OptionCode::REQUESTED_ADDRESS, &address)
    }

    fn message(&self) -> Vec<u8> {
        let mut message = vec![0; 1200];
        let length = {
            let mut writer = Writer::new(&mut message);
            let (htype, hlen, client) = self.hardware;
            let mut chaddr = [0; 16];
            chaddr[..6].copy_from_slice(&client);
            Fixed {
                op: self.op,
                htype,
                hlen,
                hops: 0,
                xid: self.xid,
                secs: ElapsedSeconds::ZERO,
                flags: Flags::from_bytes([0; 2]).with_broadcast(self.broadcast),
                ciaddr: Ipv4Address::new(self.ciaddr),
                yiaddr: Ipv4Address::new(ANY),
                siaddr: Ipv4Address::new(ANY),
                giaddr: Ipv4Address::new(self.giaddr),
                chaddr,
            }
            .write(&mut writer)
            .unwrap();
            wire::write_option(
                &mut writer,
                OptionCode::MESSAGE_TYPE,
                &[self.kind.encoding()],
            )
            .unwrap();
            for (code, data) in &self.options {
                wire::write_option(&mut writer, *code, data).unwrap();
            }
            wire::write_end(&mut writer).unwrap();
            writer.written()
        };
        message.truncate(length);
        message
    }

    fn frame(&self) -> Vec<u8> {
        // A frame comes from a station, whatever the message in it says.
        let from = match IndividualAddress::for_interface(Eui48::new(self.hardware.2)) {
            Ok(station) => station.get().octets(),
            Err(_) => CLIENT,
        };
        super::dhcp::udp_from(from, self.ciaddr, self.to, (68, 67), &self.message())
    }
}

/// A server's reply as it went out.
#[derive(Clone, Debug)]
struct Told {
    peer: [u8; 6],
    to: [u8; 4],
    message: Vec<u8>,
}

impl Told {
    /// The reply in `frame`, its headers and checksums checked; none in
    /// another frame.
    fn parse(frame: &[u8]) -> Option<Self> {
        let (ethernet, payload) = EthernetHeader::parse(frame).ok()?;
        if ethernet.ether_type != EtherType::IPV4 {
            return None;
        }
        assert_eq!(ethernet.source, Eui48::new(LOCAL));
        let ip = Ipv4Header::parse(payload).unwrap();
        assert!(Checksum::new().with(&payload[..20]).verifies());
        assert_eq!(ip.source().octets(), OUR_IP);
        assert!(payload.len() <= 576, "more than every client takes");
        let (udp, data) = UdpHeader::parse(ip.payload()).unwrap();
        assert_eq!((udp.ports.source, udp.ports.destination), (67, 68));
        assert!(
            Checksum::new()
                .with(&ipv4_pseudo_header(
                    ip.source(),
                    ip.destination(),
                    IpProtocol::UDP,
                    udp.length
                ))
                .with(ip.payload())
                .verifies()
        );
        Some(Self {
            peer: ethernet.destination.octets(),
            to: ip.destination().octets(),
            message: data.to_vec(),
        })
    }

    fn message(&self) -> DhcpMessage<'_> {
        DhcpMessage::parse(&self.message).unwrap()
    }

    fn kind(&self) -> MessageType {
        self.message().message_type().unwrap()
    }

    fn address(&self) -> [u8; 4] {
        self.message().fixed.yiaddr.octets()
    }

    fn option(&self, code: OptionCode) -> Option<Vec<u8>> {
        self.message().option(code).map(<[u8]>::to_vec)
    }

    fn lease(&self) -> Option<u32> {
        self.option(OptionCode::LEASE_TIME)
            .map(|data| u32::from_be_bytes(data.try_into().unwrap()))
    }

    /// What it says in one value: its kind, address and lease.
    fn says(&self) -> (MessageType, [u8; 4], Option<u32>) {
        (self.kind(), self.address(), self.lease())
    }
}

/// Every frame ready now, out through the port.
fn sent<B>(access: &mut Access<B>, now: Instant) -> Vec<Vec<u8>> {
    let mut passes = Passes::default();
    while let Some(demand) = access.poll_demand(now) {
        passes.one();
        access
            .transmit(now, demand.grant(), unproduced, |_| true, &())
            .unwrap();
    }
    core::mem::take(&mut access.port_mut().sent)
}

/// `ask` read at `now`: what the server told of it, and its replies.
fn ask<B>(access: &mut Access<B>, now: Instant, ask: &Ask) -> (Vec<NetEvent>, Vec<Told>) {
    let mut events = Dropped::default();
    access.input(now, &ask.frame(), &mut events);
    let told = sent(access, now)
        .iter()
        .filter_map(|frame| Told::parse(frame))
        .collect();
    (events.0, told)
}

/// The one reply to `message`, with nothing dropped.
fn reply<B>(access: &mut Access<B>, now: Instant, message: &Ask) -> Told {
    let (events, mut told) = ask(access, now, message);
    assert_eq!(events, []);
    assert_eq!(told.len(), 1, "{told:?}");
    told.remove(0)
}

/// No reply to `message`, and `event` told of it.
fn silent<B>(access: &mut Access<B>, now: Instant, message: &Ask, event: ServerEvent) {
    let (events, told) = ask(access, now, message);
    assert_eq!(events, [NetEvent::Leasing(event)]);
    assert!(told.is_empty(), "{told:?}");
}

/// `client` through a whole exchange: the address it was leased.
fn joins<B>(access: &mut Access<B>, now: Instant, client: [u8; 6]) -> [u8; 4] {
    let offer = reply(access, now, &Ask::discover(client));
    assert_eq!(offer.kind(), MessageType::Offer);
    let ack = reply(access, now, &Ask::select(client, offer.address()));
    assert_eq!(ack.says(), (MessageType::Ack, offer.address(), Some(LEASE)));
    ack.address()
}

const NAK: (MessageType, [u8; 4], Option<u32>) = (MessageType::Nak, ANY, None);

#[test]
fn a_client_is_offered_an_address_and_leased_it() {
    serve::<4>(terms(), |access| {
        let offer = reply(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(LEASE)));
        let ack = reply(access, at(5), &Ask::select(CLIENT, leased(0)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(0), Some(LEASE)));
        for told in [&offer, &ack] {
            let fixed = told.message().fixed;
            assert_eq!((fixed.op, fixed.hlen), (Op::Reply, 6));
            assert_eq!(fixed.xid, 0x1234_5678);
            assert_eq!(&fixed.chaddr[..6], &CLIENT);
            assert_eq!(fixed.ciaddr.octets(), ANY);
            assert_eq!(fixed.siaddr.octets(), ANY);
            for (code, data) in [
                (OptionCode::SERVER_IDENTIFIER, &OUR_IP),
                (OptionCode::SUBNET_MASK, &[255, 255, 255, 0]),
                (OptionCode::ROUTER, &OUR_IP),
                (OptionCode::DOMAIN_NAME_SERVER, &DNS),
            ] {
                assert_eq!(told.option(code).as_deref(), Some(&data[..]), "{code:?}");
            }
            // The client sent none, RFC 6842, 3.
            assert_eq!(told.option(OptionCode::CLIENT_IDENTIFIER), None);
        }
    });
}

/// RFC 2131, 4.1, row by row; no case asks ARP, and none writes a neighbor.
#[test]
fn a_reply_goes_where_its_client_can_hear_it() {
    let foreign = (HardwareType::new(32), 6, CLIENT);
    let group = (HardwareType::ETHERNET, 6, [3, 0, 0, 0, 0, 1]);
    let nameless = (HardwareType::ETHERNET, 0, [0; 6]);
    serve::<4>(terms(), |access| {
        // The flag clear: to the address offered, at the client's station.
        let offer = reply(access, at(0), &Ask::discover(CLIENT));
        assert_eq!((offer.to, offer.peer), (leased(0), CLIENT));
        // The flag set.
        let deaf = Ask {
            broadcast: true,
            ..Ask::discover(CLIENT)
        };
        let offer = reply(access, at(0), &deaf);
        assert_eq!((offer.to, offer.peer), (ALL, [0xFF; 6]));
        assert!(offer.message().fixed.flags.broadcast(), "Table 3");
        // No station a frame reaches: broadcast, whatever the flag.
        for (hardware, identifier) in [(foreign, 1), (group, 2), (nameless, 3)] {
            let unreachable = Ask {
                hardware,
                ..Ask::discover(CLIENT)
            }
            .with(OptionCode::CLIENT_IDENTIFIER, &[0, identifier]);
            let offer = reply(access, at(0), &unreachable);
            assert_eq!((offer.to, offer.peer), (ALL, [0xFF; 6]));
        }
        // A client with an address: there, the flag or not.
        let _ack = reply(access, at(0), &Ask::select(CLIENT, leased(0)));
        for broadcast in [false, true] {
            let renewing = Ask {
                broadcast,
                ..Ask::renew(CLIENT, leased(0))
            };
            let ack = reply(access, at(0), &renewing);
            assert_eq!((ack.to, ack.peer), (leased(0), CLIENT));
            assert_eq!(ack.message().fixed.ciaddr.octets(), leased(0));
        }
        // An OFFER goes there too, and says none of it, Table 3.
        let discover = Ask {
            ciaddr: leased(0),
            ..Ask::discover(CLIENT)
        };
        let offer = reply(access, at(0), &discover);
        assert_eq!((offer.to, offer.peer), (leased(0), CLIENT));
        assert_eq!(offer.message().fixed.ciaddr.octets(), ANY);
        // A NAK: to all, though the client named itself.
        let nak = reply(access, at(0), &Ask::verify(CLIENT, leased(3)));
        assert_eq!(nak.says(), NAK);
        assert_eq!((nak.to, nak.peer), (ALL, [0xFF; 6]));
        for code in [
            OptionCode::SUBNET_MASK,
            OptionCode::ROUTER,
            OptionCode::DOMAIN_NAME_SERVER,
        ] {
            assert_eq!(nak.option(code), None, "Table 3: {code:?}");
        }
        assert_eq!(
            nak.option(OptionCode::SERVER_IDENTIFIER).as_deref(),
            Some(&OUR_IP[..])
        );
    });
}

/// A datagram to a client the server just leased asks ARP as any other: a
/// lease is no neighbor's answer.
#[test]
fn a_lease_enters_no_neighbor() {
    serve::<4>(terms(), |access| {
        let address = joins(access, at(0), CLIENT);
        let socket = access.open(5000, best_effort()).unwrap();
        let block = filled(access.pool(), b"x");
        let remote = Remote {
            address: Ipv4Address::new(address),
            port: 7,
        };
        let _command = access.send(at(1), &socket, remote, block).unwrap();
        let demand = access.poll_demand(at(1)).unwrap();
        assert_eq!(demand.ready().peer, Eui48::BROADCAST, "an ARP request");
    });
}

#[test]
fn two_clients_get_two_addresses_and_the_third_none() {
    serve::<2>(terms(), |access| {
        assert_eq!(joins(access, at(0), CLIENT), leased(0));
        assert_eq!(joins(access, at(0), OTHER), leased(1));
        silent(access, at(0), &Ask::discover(THIRD), ServerEvent::Exhausted);
        let nak = reply(access, at(0), &Ask::select(THIRD, leased(0)));
        assert_eq!(nak.says(), NAK);
    });
}

/// RFC 2131, 4.2: the identifier names the client when there is one, whole
/// and as it came; else its hardware address does.
#[test]
fn a_client_is_its_identifier_else_its_hardware() {
    let named = |client, identifier: &[u8]| {
        Ask::discover(client).with(OptionCode::CLIENT_IDENTIFIER, identifier)
    };
    let mut long = vec![7; 255];
    serve::<8>(terms(), |access| {
        let first = reply(access, at(0), &named(CLIENT, &long));
        assert_eq!(first.address(), leased(0));
        assert_eq!(
            first.option(OptionCode::CLIENT_IDENTIFIER),
            Some(long.clone()),
            "RFC 6842, 3: unaltered"
        );
        // The same identifier from another station: the same client.
        assert_eq!(
            reply(access, at(0), &named(OTHER, &long)).address(),
            leased(0)
        );
        // One that differs in its last octet alone: another client.
        long[254] = 8;
        assert_eq!(
            reply(access, at(0), &named(CLIENT, &long)).address(),
            leased(1)
        );
        // A prefix of it: another client.
        assert_eq!(
            reply(access, at(0), &named(CLIENT, &long[..254])).address(),
            leased(2)
        );
        // The same station without an identifier: another client.
        assert_eq!(
            reply(access, at(0), &Ask::discover(CLIENT)).address(),
            leased(3)
        );
        // Another kind of hardware with the same octets: another client.
        let foreign = Ask {
            hardware: (HardwareType::new(32), 6, CLIENT),
            ..Ask::discover(CLIENT)
        };
        assert_eq!(reply(access, at(0), &foreign).address(), leased(4));
        // An identifier of the very octets a hardware address is kept in:
        // another client.
        let mut hardware = vec![1, 6];
        hardware.extend(CLIENT);
        hardware.resize(18, 0);
        assert_eq!(
            reply(access, at(0), &named(CLIENT, &hardware)).address(),
            leased(5)
        );
        // A NAK returns the identifier too, with a place and without.
        let mut verify = Ask::verify(CLIENT, [198, 51, 100, 1]);
        for identifier in [&long[..], &[0, 9]] {
            verify.options.truncate(1);
            let nak = reply(
                access,
                at(0),
                &verify
                    .clone()
                    .with(OptionCode::CLIENT_IDENTIFIER, identifier),
            );
            assert_eq!(nak.says(), NAK);
            assert_eq!(
                nak.option(OptionCode::CLIENT_IDENTIFIER).as_deref(),
                Some(identifier)
            );
        }
    });
}

/// RFC 2131, 4.3.1's order of choice.
#[test]
fn a_new_address_is_chosen_by_what_is_remembered_of_it() {
    serve::<3>(terms(), |access| {
        // The one asked for, when nothing holds it.
        let wish = Ask::discover(CLIENT).with(OptionCode::REQUESTED_ADDRESS, &leased(2));
        assert_eq!(reply(access, at(0), &wish).address(), leased(2));
        let _ack = reply(access, at(0), &Ask::select(CLIENT, leased(2)));
        // Held, outside the range or no address: another.
        for other in [&leased(2)[..], &[192, 0, 2, 99], &[192, 0, 2, 103], &[1]] {
            let wish = Ask::discover(OTHER).with(OptionCode::REQUESTED_ADDRESS, other);
            assert_eq!(reply(access, at(0), &wish).address(), leased(0));
        }
        let _ack = reply(access, at(0), &Ask::select(OTHER, leased(0)));
        // Both leases end, CLIENT's first. Each is still its client's.
        let _released = ask(access, secs(1), &Ask::release(CLIENT, leased(2)));
        let _released = ask(access, secs(2), &Ask::release(OTHER, leased(0)));
        let later = secs(100);
        assert_eq!(
            reply(access, later, &Ask::discover(OTHER)).address(),
            leased(0)
        );
        // A new client takes what nobody had, though it asks for another's.
        let wish = Ask::discover(THIRD).with(OptionCode::REQUESTED_ADDRESS, &leased(2));
        assert_eq!(reply(access, later, &wish).address(), leased(1));
        // With nothing else left, the one whose lease ended first.
        let fourth = [2, 0, 0, 0, 0, 0x54];
        assert_eq!(
            reply(access, later, &Ask::discover(fourth)).address(),
            leased(2)
        );
    });
}

#[test]
fn the_lease_that_ended_first_is_given_first() {
    serve::<3>(terms(), |access| {
        for client in [CLIENT, OTHER, THIRD] {
            let _address = joins(access, at(0), client);
        }
        for (second, client, index) in [(3, CLIENT, 0), (1, OTHER, 1), (2, THIRD, 2)] {
            let _released = ask(access, secs(second), &Ask::release(client, leased(index)));
        }
        for (new, index) in [(0x61, 1), (0x62, 2), (0x63, 0)] {
            let offer = reply(access, secs(60), &Ask::discover([2, 0, 0, 0, 0, new]));
            assert_eq!(offer.address(), leased(index));
        }
    });
}

/// An offer ends by itself, at its time and not before.
#[test]
fn an_offer_holds_its_address_for_its_time() {
    serve::<1>(terms(), |access| {
        let offer = reply(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(offer.address(), leased(0));
        let end = secs(OFFER);
        let before = Instant::from_micros(end.as_micros() - 1);
        silent(
            access,
            before,
            &Ask::discover(OTHER),
            ServerEvent::Exhausted,
        );
        assert_eq!(
            reply(access, end, &Ask::discover(OTHER)).address(),
            leased(0)
        );
        // Its first client came too late.
        assert_eq!(
            reply(access, end, &Ask::select(CLIENT, leased(0))).says(),
            NAK
        );
    });
}

/// A REQUEST for an offer that ended is served while the address is free.
#[test]
fn a_late_request_is_served_while_its_address_is_free() {
    serve::<2>(terms(), |access| {
        let _offer = reply(access, at(0), &Ask::discover(CLIENT));
        let ack = reply(access, secs(3600), &Ask::select(CLIENT, leased(0)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(0), Some(LEASE)));
        // Even from a client this server never heard, by our name.
        let ack = reply(access, secs(3600), &Ask::select(OTHER, leased(1)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(1), Some(LEASE)));
    });
}

/// RFC 2131, 4.3.1: a bound client's DISCOVER is offered what it has, for the
/// time left, and changes nothing; a repeated REQUEST is answered alike.
#[test]
fn a_bound_lease_stands_through_discovers_and_repeats() {
    serve::<2>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        let offer = reply(access, secs(100), &Ask::discover(CLIENT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(500)));
        let ack = reply(access, secs(101), &Ask::select(CLIENT, leased(0)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(0), Some(499)));
        // The lease ends when it was to end.
        let end = secs(LEASE + KEPT);
        let before = Instant::from_micros(end.as_micros() - 1);
        let steal = Ask::select(OTHER, leased(0));
        assert_eq!(reply(access, before, &steal).says(), NAK);
        assert_eq!(reply(access, end, &steal).kind(), MessageType::Ack);
    });
}

/// A client that asks for a time gets a whole lease: RFC 2131, 4.3.1 leaves
/// the server to select one.
#[test]
fn a_bound_client_that_asks_for_a_time_gets_a_whole_lease() {
    serve::<2>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        let asking = |message: Ask| message.with(OptionCode::LEASE_TIME, &[0, 0, 0x0F, 0]);
        let offer = reply(access, secs(100), &asking(Ask::discover(CLIENT)));
        assert_eq!(offer.lease(), Some(LEASE));
        let ack = reply(access, secs(100), &asking(Ask::select(CLIENT, leased(0))));
        assert_eq!(ack.lease(), Some(LEASE));
        let steal = Ask::select(OTHER, leased(0));
        let now = secs(100 + LEASE + KEPT - 1);
        assert_eq!(reply(access, now, &steal).says(), NAK, "it was extended");
    });
}

/// A lease with less than a second left is told as a whole one, never as
/// zero.
#[test]
fn the_last_second_of_a_lease_is_no_lease_of_zero() {
    serve::<1>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        let now = at(LEASE * 1000 - 500);
        let offer = reply(access, now, &Ask::discover(CLIENT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(LEASE)));
        let ack = reply(access, now, &Ask::select(CLIENT, leased(0)));
        assert_eq!(ack.lease(), Some(LEASE));
    });
}

/// RENEWING, REBINDING and INIT-REBOOT extend a lease, also one that ended
/// while nobody else took its address.
#[test]
fn a_client_keeps_its_lease_by_any_of_its_requests() {
    for message in [Ask::renew, Ask::rebind, Ask::verify] {
        serve::<1>(terms(), |access| {
            let _address = joins(access, at(0), CLIENT);
            for now in [secs(300), secs(5000)] {
                let ack = reply(access, now, &message(CLIENT, leased(0)));
                assert_eq!(ack.says(), (MessageType::Ack, leased(0), Some(LEASE)));
            }
            let steal = Ask::select(OTHER, leased(0));
            assert_eq!(
                reply(access, secs(5000 + LEASE), &steal).says(),
                NAK,
                "it counts from the last"
            );
        });
    }
}

/// RFC 2131, 4.3.2: what a client with a lease hears of another address.
#[test]
fn a_client_that_asks_for_another_address_than_its_own_is_refused() {
    serve::<2>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        for message in [
            Ask::select(CLIENT, leased(1)),
            Ask::verify(CLIENT, leased(1)),
            Ask::renew(CLIENT, leased(1)),
            // Another network, the network's own number and beyond the range.
            Ask::verify(CLIENT, [198, 51, 100, 9]),
            Ask::verify(CLIENT, [192, 0, 2, 0]),
            Ask::renew(CLIENT, [192, 0, 2, 200]),
        ] {
            assert_eq!(reply(access, at(1), &message).says(), NAK);
        }
        // Another server may have leased it, and hears this too.
        silent(
            access,
            at(1),
            &Ask::rebind(CLIENT, leased(1)),
            ServerEvent::NoRecord,
        );
        // Its own lease stands.
        assert_eq!(
            reply(access, at(2), &Ask::select(OTHER, leased(0))).says(),
            NAK
        );
    });
}

/// RFC 2131, 4.3.2: without a record a server that may not be alone stays
/// silent, but for a network that is not this one, and for what names it.
#[test]
fn a_server_among_others_answers_an_unknown_client_only_by_name() {
    serve::<4>(terms(), |access| {
        for address in [leased(0), [192, 0, 2, 200]] {
            for message in [Ask::verify, Ask::rebind] {
                silent(
                    access,
                    at(0),
                    &message(CLIENT, address),
                    ServerEvent::NoRecord,
                );
            }
        }
        // An offer is no record of a lease.
        let _offer = reply(access, at(0), &Ask::discover(CLIENT));
        silent(
            access,
            at(0),
            &Ask::verify(CLIENT, leased(0)),
            ServerEvent::NoRecord,
        );
        let wrong = Ask::verify(OTHER, [198, 51, 100, 9]);
        assert_eq!(reply(access, at(0), &wrong).says(), NAK);
        // By unicast to us: our lease, made before a reboot.
        let ack = reply(access, at(0), &Ask::renew(OTHER, leased(2)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(2), Some(LEASE)));
        assert_eq!(
            reply(access, at(0), &Ask::renew(THIRD, leased(2))).says(),
            NAK
        );
    });
}

/// Alone on its link, a server restores what its reboot lost.
#[test]
fn a_server_alone_restores_a_record_or_refuses_it() {
    for message in [Ask::verify, Ask::rebind] {
        serve::<4>(alone(), |access| {
            let ack = reply(access, at(0), &message(CLIENT, leased(2)));
            assert_eq!(ack.says(), (MessageType::Ack, leased(2), Some(LEASE)));
            // Held by another; by an offer to another; outside the range;
            // another network; the server's own.
            let _offer = reply(access, at(0), &Ask::discover(OTHER));
            for address in [
                leased(2),
                leased(0),
                [192, 0, 2, 200],
                [198, 51, 100, 9],
                OUR_IP,
            ] {
                let nak = reply(access, at(0), &message(THIRD, address));
                assert_eq!(nak.says(), NAK, "{address:?}");
            }
            // The lease restored is a lease: nobody else gets it.
            let steal = Ask::select(THIRD, leased(2));
            assert_eq!(reply(access, secs(LEASE), &steal).says(), NAK);
            // And its client has one: another address is refused.
            let nak = reply(access, at(1), &message(CLIENT, leased(3)));
            assert_eq!(nak.says(), NAK);
        });
    }
}

/// One client, one place, also when it goes from an offer to its old address.
#[test]
fn a_restored_client_gives_up_the_offer_it_had() {
    serve::<2>(alone(), |access| {
        assert_eq!(
            reply(access, at(0), &Ask::discover(CLIENT)).address(),
            leased(0)
        );
        let ack = reply(access, at(0), &Ask::verify(CLIENT, leased(1)));
        assert_eq!(ack.address(), leased(1));
        assert_eq!(joins(access, at(0), OTHER), leased(0), "it is free again");
        // Its own offer, taken so.
        let _released = ask(access, at(0), &Ask::release(OTHER, leased(0)));
        let _offer = reply(access, at(0), &Ask::discover(OTHER));
        let ack = reply(access, at(0), &Ask::verify(OTHER, leased(0)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(0), Some(LEASE)));
    });
}

/// RFC 2131, 3.1 (4): a client that selects another server declines our
/// offer; what it leased from us stays.
#[test]
fn a_client_that_selects_another_server_frees_our_offer_alone() {
    let elsewhere = |client| {
        Ask::new(MessageType::Request, client)
            .with(OptionCode::SERVER_IDENTIFIER, &[192, 0, 2, 9])
            .with(OptionCode::REQUESTED_ADDRESS, &leased(0))
    };
    serve::<1>(terms(), |access| {
        let _offer = reply(access, at(0), &Ask::discover(CLIENT));
        assert!(
            matches!(ask(access, at(1), &elsewhere(CLIENT)), (events, told)
            if events.is_empty() && told.is_empty())
        );
        assert_eq!(joins(access, at(2), OTHER), leased(0));
        let _nothing = ask(access, at(3), &elsewhere(OTHER));
        silent(
            access,
            at(4),
            &Ask::discover(CLIENT),
            ServerEvent::Exhausted,
        );
    });
}

/// RFC 2131, 4.3.3.
#[test]
fn a_declined_address_rests_for_its_time_and_is_told() {
    serve::<1>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        // Only its holder declines it, and only to us.
        for stranger in [
            Ask::decline(OTHER, leased(0)),
            Ask::decline(CLIENT, leased(1)),
            Ask::new(MessageType::Decline, CLIENT).with(OptionCode::REQUESTED_ADDRESS, &leased(0)),
            Ask::new(MessageType::Decline, CLIENT)
                .with(OptionCode::SERVER_IDENTIFIER, &[192, 0, 2, 9])
                .with(OptionCode::REQUESTED_ADDRESS, &leased(0)),
        ] {
            silent(access, at(1), &stranger, ServerEvent::Unexpected);
        }
        silent(
            access,
            secs(1),
            &Ask::decline(CLIENT, leased(0)),
            ServerEvent::Declined(Ipv4Address::new(leased(0))),
        );
        let end = secs(1 + DECLINED);
        let before = Instant::from_micros(end.as_micros() - 1);
        for client in [CLIENT, OTHER] {
            silent(
                access,
                before,
                &Ask::discover(client),
                ServerEvent::Exhausted,
            );
        }
        assert_eq!(joins(access, end, OTHER), leased(0));
    });
}

/// RFC 2131, 4.3.4.
#[test]
fn a_released_address_is_its_clients_until_another_needs_it() {
    serve::<1>(terms(), |access| {
        let _address = joins(access, at(0), CLIENT);
        for stranger in [
            Ask::release(OTHER, leased(0)),
            Ask::release(CLIENT, leased(1)),
        ] {
            silent(access, at(1), &stranger, ServerEvent::Unexpected);
        }
        let (events, told) = ask(access, secs(1), &Ask::release(CLIENT, leased(0)));
        assert!(events.is_empty() && told.is_empty(), "{events:?} {told:?}");
        // Kept from others for a while, and offered to its client at once.
        silent(
            access,
            secs(KEPT),
            &Ask::discover(OTHER),
            ServerEvent::Exhausted,
        );
        let offer = reply(access, secs(2), &Ask::discover(CLIENT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(LEASE)));
        let _released = ask(access, secs(3), &Ask::release(CLIENT, leased(0)));
        assert_eq!(joins(access, secs(60), OTHER), leased(0));
        // A release long after the end moves the end nowhere.
        let _released = ask(access, secs(5000), &Ask::release(OTHER, leased(0)));
        assert_eq!(joins(access, secs(5000), CLIENT), leased(0));
    });
}

/// RFC 2131, 4.3.5: the parameters, no lease, and nothing of the table.
#[test]
fn an_inform_is_told_the_parameters_alone() {
    let inform = |address| Ask {
        ciaddr: address,
        to: OUR_IP,
        ..Ask::new(MessageType::Inform, CLIENT)
    };
    serve::<1>(terms(), |access| {
        let own = [192, 0, 2, 9];
        let ack = reply(
            access,
            at(0),
            &inform(own).with(OptionCode::CLIENT_IDENTIFIER, &[0, 9]),
        );
        assert_eq!(ack.says(), (MessageType::Ack, ANY, None));
        assert_eq!((ack.to, ack.peer), (own, CLIENT));
        assert_eq!(
            ack.option(OptionCode::DOMAIN_NAME_SERVER).as_deref(),
            Some(&DNS[..])
        );
        assert_eq!(
            ack.option(OptionCode::CLIENT_IDENTIFIER).as_deref(),
            Some(&[0, 9][..])
        );
        for address in [ANY, [198, 51, 100, 9], [192, 0, 2, 0]] {
            silent(access, at(0), &inform(address), ServerEvent::Unexpected);
        }
        assert_eq!(joins(access, at(0), OTHER), leased(0), "nothing was taken");
    });
}

#[test]
fn what_is_no_request_to_this_server_is_told_and_changes_nothing() {
    let discover = || Ask::discover(CLIENT);
    let cases = [
        (
            Ask {
                op: Op::Reply,
                ..discover()
            },
            ServerEvent::NotRequest,
        ),
        (
            Ask {
                giaddr: [192, 0, 2, 9],
                ..discover()
            },
            ServerEvent::Relayed,
        ),
        (
            discover().with(OptionCode::OPTION_OVERLOAD, &[1]),
            ServerEvent::Options,
        ),
        // An identifier in two pieces, RFC 3396, 5: half of it is another's.
        (
            discover()
                .with(OptionCode::CLIENT_IDENTIFIER, &[0, 1])
                .with(OptionCode::CLIENT_IDENTIFIER, &[0, 2]),
            ServerEvent::Options,
        ),
        (
            discover().with(OptionCode::CLIENT_IDENTIFIER, &[1]),
            ServerEvent::Nobody,
        ),
        (
            Ask {
                hardware: (HardwareType::ETHERNET, 0, CLIENT),
                ..discover()
            },
            ServerEvent::Nobody,
        ),
        (
            Ask {
                hardware: (HardwareType::ETHERNET, 17, CLIENT),
                ..discover()
            },
            ServerEvent::Nobody,
        ),
        (
            Ask::new(MessageType::Offer, CLIENT),
            ServerEvent::Unexpected,
        ),
        (
            Ask::new(MessageType::Reserved(0), CLIENT),
            ServerEvent::Unexpected,
        ),
        // RFC 2131, Table 4: no state sends these.
        (
            Ask::new(MessageType::Request, CLIENT),
            ServerEvent::Unexpected,
        ),
        (
            Ask::new(MessageType::Request, CLIENT).with(OptionCode::SERVER_IDENTIFIER, &OUR_IP),
            ServerEvent::Unexpected,
        ),
        (
            Ask {
                ciaddr: leased(0),
                ..Ask::select(CLIENT, leased(0))
            },
            ServerEvent::Unexpected,
        ),
    ];
    serve::<1>(terms(), |access| {
        for (message, event) in &cases {
            silent(access, at(0), message, *event);
        }
        let mut short = discover().message();
        short.truncate(200);
        let mut events = Dropped::default();
        access.input(
            at(0),
            &super::dhcp::udp_from(CLIENT, ANY, ALL, (68, 67), &short),
            &mut events,
        );
        assert_eq!(
            events.0,
            [NetEvent::Leasing(ServerEvent::Malformed(
                DhcpError::Truncated
            ))]
        );
        assert_eq!(joins(access, at(0), OTHER), leased(0), "nothing was taken");
    });
}

/// The port is the server's: no socket opens on it, and none hears it.
#[test]
fn the_servers_port_is_no_sockets() {
    serve::<1>(terms(), |access| {
        assert_eq!(access.open(67, best_effort()), Err(OpenRefused::PortInUse));
    });
    world!(|stack| {
        let socket = stack.open(67, best_effort()).unwrap();
        stack.input(at(0), &Ask::discover(CLIENT).frame(), &mut ());
        assert!(stack.receive(&socket).unwrap().is_some());
    });
}

/// What the port refuses for now stays owed, one reply a client: its later
/// message is the one answered. Another client's reply waits beside it.
#[test]
fn a_reply_waits_for_the_port_and_a_later_one_takes_its_stead() {
    serve::<4>(terms(), |access| {
        access.port_mut().faults.inject(PortFault::Full);
        assert!(access.idle());
        let mut events = Dropped::default();
        access.input(at(0), &Ask::discover(CLIENT).frame(), &mut events);
        access.input(at(0), &Ask::discover(OTHER).frame(), &mut events);
        assert!(!access.idle());
        assert_eq!(
            access
                .transmit(
                    at(0),
                    access.poll_demand(at(0)).unwrap().grant(),
                    unproduced,
                    |_| true,
                    &()
                )
                .unwrap_err(),
            Unsent::NoBuffer
        );
        let old = access.poll_demand(at(0)).unwrap().grant();
        access.input(at(1), &Ask::select(CLIENT, leased(0)).frame(), &mut events);
        access.port_mut().faults.clear(PortFault::Full);
        assert_eq!(
            access
                .transmit(at(1), old, unproduced, |_| true, &())
                .unwrap_err(),
            Unsent::Stale,
            "the offer is owed no more"
        );
        let said: Vec<_> = sent(access, at(1))
            .iter()
            .filter_map(|frame| Told::parse(frame))
            .map(|told| told.says())
            .collect();
        assert_eq!(
            said,
            [
                (MessageType::Offer, leased(1), Some(LEASE)),
                (MessageType::Ack, leased(0), Some(LEASE)),
            ]
        );
        assert!(access.idle());
        assert_eq!(events.0, []);
    });
}

/// A reply the port refuses for good ends, with a place and without: the
/// client asks again and is answered.
#[test]
fn a_reply_refused_for_good_ends_and_a_repeat_is_answered() {
    serve::<2>(terms(), |access| {
        for message in [Ask::discover(CLIENT), Ask::verify(OTHER, [198, 51, 100, 9])] {
            access.port_mut().room = Some(0);
            access.input(at(0), &message.frame(), &mut ());
            let grant = access.poll_demand(at(0)).unwrap().grant();
            assert_eq!(
                access
                    .transmit(at(0), grant, unproduced, |_| true, &())
                    .unwrap_err(),
                Unsent::SlotTooShort
            );
            assert!(access.idle());
            access.port_mut().room = None;
            let _told = reply(access, at(1), &message);
        }
    });
}

/// The replies owed have a bound, and past it a client is told of, not
/// answered: its place is taken all the same, and its repeat is answered.
#[test]
fn replies_past_their_bound_are_told_and_asked_for_again() {
    serve::<12>(terms(), |access| {
        let client = |number| [2, 0, 0, 0, 1, number];
        let mut events = Dropped::default();
        for number in 0..8 {
            access.input(at(0), &Ask::discover(client(number)).frame(), &mut events);
        }
        assert_eq!(events.0, []);
        access.input(at(0), &Ask::discover(client(8)).frame(), &mut events);
        assert_eq!(events.0, [NetEvent::Leasing(ServerEvent::Busy)]);
        assert_eq!(sent(access, at(0)).len(), 8);
        let offer = reply(access, at(1), &Ask::discover(client(8)));
        assert_eq!(offer.address(), leased(8));
        // Without a place there is room for one.
        let stray = |number| Ask::verify(client(number), [198, 51, 100, 9]).frame();
        let mut events = Dropped::default();
        access.input(at(2), &stray(20), &mut events);
        assert_eq!(events.0, []);
        access.input(at(2), &stray(21), &mut events);
        assert_eq!(events.0, [NetEvent::Leasing(ServerEvent::Busy)]);
        assert_eq!(sent(access, at(2)).len(), 1);
        assert_eq!(
            reply(access, at(3), &Ask::verify(client(21), [198, 51, 100, 9])).says(),
            NAK
        );
    });
}

/// The walk of ready work lists the server's replies as the chain does, in
/// the order they were owed, a stray one among them.
#[test]
fn replies_are_listed_once_each_in_their_order() {
    serve::<4>(terms(), |access| {
        for message in [
            Ask::discover(CLIENT),
            Ask::verify(THIRD, [198, 51, 100, 9]),
            Ask::discover(OTHER),
        ] {
            access.input(at(0), &message.frame(), &mut ());
        }
        let walked: Vec<_> = finite(access.demands(at(0), &())).collect();
        let chained: Vec<_> = finite(access.demands_chain(at(0), &())).collect();
        assert_eq!(walked, chained);
        let peers: Vec<_> = walked.iter().map(|demand| demand.ready().peer).collect();
        assert_eq!(
            peers,
            [CLIENT, [0xFF; 6], OTHER].map(Eui48::new),
            "each its own way"
        );
        assert!(
            walked
                .iter()
                .all(|demand| demand.ready().class == Class::Control)
        );
    });
}

/// The leases outlive a core: the next one on the same table knows them, and
/// owes nothing the earlier one did.
#[test]
fn the_next_core_goes_on_with_the_leases() {
    let table = table::<2>(terms());
    with_local_network(|right| {
        let mut access = access(right, table.server());
        let _address = joins(&mut access, at(0), CLIENT);
        access.input(at(1), &Ask::discover(OTHER).frame(), &mut ());
        access.again();
        let mut next = access;
        assert!(next.idle(), "the offer is asked for again");
        assert_eq!(
            reply(&mut next, at(2), &Ask::select(OTHER, leased(0))).says(),
            NAK
        );
        let ack = reply(&mut next, at(2), &Ask::verify(CLIENT, leased(0)));
        assert_eq!(ack.address(), leased(0));
    });
}

/// The longest reply every client takes: three servers and the longest
/// identifier.
#[test]
fn the_longest_reply_is_whole() {
    let serving = Serving {
        servers: Servers::of([Ipv4Address::new(DNS); 3]),
        ..terms()
    };
    serve::<1>(serving, |access| {
        let identifier = [9; 255];
        let offer = reply(
            access,
            at(0),
            &Ask::discover(CLIENT).with(OptionCode::CLIENT_IDENTIFIER, &identifier),
        );
        assert_eq!(offer.message.len(), 539);
        assert_eq!(
            offer.option(OptionCode::DOMAIN_NAME_SERVER),
            Some([DNS; 3].concat())
        );
        assert_eq!(
            offer.option(OptionCode::CLIENT_IDENTIFIER).as_deref(),
            Some(&identifier[..])
        );
    });
}

/// What is not given is not told.
#[test]
fn a_network_without_a_router_or_servers_tells_none() {
    let serving = Serving {
        router: None,
        servers: Servers::default(),
        ..terms()
    };
    serve::<1>(serving, |access| {
        let offer = reply(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(offer.option(OptionCode::ROUTER), None);
        assert_eq!(offer.option(OptionCode::DOMAIN_NAME_SERVER), None);
        assert!(offer.option(OptionCode::SUBNET_MASK).is_some());
    });
}

#[test]
fn terms_that_cannot_be_served_are_refused() {
    let ip = |octets| Ipv4Address::new(octets);
    let refused = |serving| Terms::<4>::new(serving).unwrap_err();
    let on =
        |address, prefix| Ipv4::new(ip(address), PrefixLength::new(prefix).unwrap(), None).unwrap();
    assert!(Terms::<4>::new(terms()).is_ok());
    // The range: before the network, over its broadcast, past the numbers,
    // over the interface's own address, over the router's.
    for first in [
        [192, 0, 2, 0],
        [192, 0, 2, 252],
        [192, 0, 1, 254],
        [255, 255, 255, 254],
        [192, 0, 2, 1],
    ] {
        let serving = Serving {
            first: ip(first),
            ..terms()
        };
        assert_eq!(refused(serving), TermsRefused::Range, "{first:?}");
    }
    // Over its own address alone, with no router told.
    assert_eq!(
        refused(Serving {
            first: ip([192, 0, 2, 1]),
            router: None,
            ..terms()
        }),
        TermsRefused::Range
    );
    assert_eq!(
        refused(Serving {
            router: Some(ip(leased(3))),
            ..terms()
        }),
        TermsRefused::Range
    );
    assert!(
        Terms::<4>::new(Serving {
            router: Some(ip(leased(4))),
            ..terms()
        })
        .is_ok()
    );
    for router in [[198, 51, 100, 1], [192, 0, 2, 255]] {
        assert_eq!(
            refused(Serving {
                router: Some(ip(router)),
                ..terms()
            }),
            TermsRefused::Router
        );
    }
    assert_eq!(
        refused(Serving {
            address: on([192, 0, 2, 0], 24),
            ..terms()
        }),
        TermsRefused::Address
    );
    // RFC 2131, 3.3: all ones is infinity, which is no lease here.
    assert_eq!(LeaseTime::from_secs(0), None);
    assert_eq!(LeaseTime::from_secs(u32::MAX), None);
    assert!(LeaseTime::from_secs(u32::MAX - 1).is_some());
    let serves = |octets| ServingMtu::new(Mtu::new(octets).unwrap()).is_some();
    assert!(serves(576) && !serves(575));
}

/// A DISCOVER repeated after its lease's end offers the address again, and
/// keeps it from others no shorter than the end alone would.
#[test]
fn a_late_discover_frees_no_address_sooner() {
    let serving = Serving {
        offer: Duration::from_secs(5),
        ..terms()
    };
    serve::<1>(serving, |access| {
        let _address = joins(access, at(0), CLIENT);
        let offer = reply(access, secs(LEASE), &Ask::discover(CLIENT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(LEASE)));
        silent(
            access,
            secs(LEASE + KEPT - 1),
            &Ask::discover(OTHER),
            ServerEvent::Exhausted,
        );
        assert_eq!(joins(access, secs(LEASE + KEPT), OTHER), leased(0));
    });
}

/// What a server costs an interface that has none: nothing. And what it
/// costs one that has: the handle of its table.
#[test]
fn a_core_without_a_server_is_as_large_as_it_was() {
    type Without = Core<'static, LocalNetwork<'static>, SIZE, 2, 2, 2, 2>;
    type With = Core<'static, LocalNetwork<'static>, SIZE, 2, 2, 2, 2, (), Server<'static>>;
    assert_eq!(size_of::<NoServer>(), 0);
    assert!(size_of::<With>() <= size_of::<Without>() + 2 * size_of::<usize>());
    // The table is its composition's: the README's numbers.
    assert!(size_of::<LeasePlace>() <= 300);
    assert!(size_of::<LeaseTable<16>>() <= 16 * 300 + 1300);
}

/// What the server owes a client goes before the rest of a batch to another.
#[test]
fn an_offer_goes_before_the_rest_of_a_batch() {
    serve::<2>(alone(), |access| {
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        access.input(at(0), &request, &mut ());
        let _reply = sent(access, at(0));
        for port in [5000, 5001] {
            let socket = access.open(port, best_effort()).unwrap();
            for _ in 0..2 {
                let block = filled(access.pool(), b"batch");
                let command = access.send(at(0), &socket, peer(), block).unwrap();
                access.drop_observer(command);
            }
        }
        let discover = Ask::discover(CLIENT).frame();
        let sent = urgent_goes_first!(
            access,
            at(1),
            access.input(at(1), &discover, &mut ()),
            at(1)
        );
        assert_eq!(Told::parse(&sent).unwrap().kind(), MessageType::Offer);
    });
}
