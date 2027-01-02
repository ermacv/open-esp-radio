//! What came: a frame of the port's, to whom it is, and what it asks for.

use oer_protocols_ieee802_wire::{EtherType, Eui48, Eui48Kind, GroupAddress, IndividualAddress};
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::ip::IpProtocol;

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_network_contracts_ethernet::{
    CopiedFrame, CopyReason, EthernetFrameView, Holding,
};
use oer_protocols_network_wire::arp::{Arp, Operation};
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::dhcp;
use oer_protocols_network_wire::icmp::{self, Echo, Notice};
use oer_protocols_network_wire::ip::{Ipv4Header, Ipv4VersionIhl};
use oer_protocols_network_wire::tcp::{QuotedSegment, SegmentSize};
use oer_protocols_network_wire::transport::UdpHeader;

use crate::block::{Block, BlockRefused, Pool};
use crate::dhcp::server::{Cast, Serves};
use crate::dns::Looks;
use crate::echo::{IcmpDrop, Owed};
use crate::groups::Alert;
use crate::groups::Hears;
use crate::interface::is_unicast;
use crate::loans::Lender;
use crate::neighbor::{Learned, Look};
use crate::tcp::noted::Has;
use crate::tcp::table::{Hop, Reached, Stray, Streams, Told};
use crate::tcp::{Pair, Trouble};

use super::connections::text_within;
use super::sockets::{Arrival, Datagram, DatagramSize, Flow, Laid, Mode, Opened};
use super::{Core, NetEvent, Remote, Reply};

/// What `notice` says of a segment. SOURCE: RFC 9293, 3.9.2.2; RFC 1191, 5 for a
/// router that does not say how much its next hop takes: 576 octets are taken
/// then, and not a table of older routers' links.
fn trouble_of(notice: &Notice<'_>) -> Trouble {
    if notice.kind != icmp::MessageType::DestinationUnreachable {
        return Trouble::Lost;
    }
    match notice.code {
        icmp::IcmpCode::PROTOCOL_UNREACHABLE | icmp::IcmpCode::PORT_UNREACHABLE => Trouble::Refused,
        icmp::IcmpCode::FRAGMENTATION_NEEDED => Trouble::Narrow(match notice.next_hop_mtu {
            0 => SegmentSize::DEFAULT_IPV4,
            mtu => text_within(mtu),
        }),
        _ => Trouble::Lost,
    }
}

/// The word of a router or a host, by ICMP, that a datagram did not arrive (RFC
/// 1122, 4.1.3.3).
///
/// It is a hint: anyone on the way can write one, and the core keeps no list of
/// what it sent. So the core changes nothing by it, and whoever reads it compares
/// `remote` with whom it asked (RFC 8085, 5.2). It comes after the datagram's
/// command ended, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Undelivered {
    /// Where the datagram was sent.
    pub remote: Remote,
    pub why: WhyUndelivered,
}

/// What the word says of the datagram.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WhyUndelivered {
    /// The host is there, and nobody has the port, or it has no UDP.
    PortUnreachable,
    /// It was lost on the way. That is no proof that the next will be (RFC 1122,
    /// 3.2.2.1), nor that it will not: a prohibition is among these.
    Unreachable,
    /// The way takes no more than this in one datagram.
    TooLarge(DatagramSize),
}

/// What `notice` says of a datagram of `length` octets with its header. SOURCE:
/// RFC 1191, 3 and 5: a router that names no size is taken to mean 576 octets. A
/// size the datagram had already says only that it was lost.
fn why_undelivered(notice: &Notice<'_>, length: u16) -> WhyUndelivered {
    if notice.kind != icmp::MessageType::DestinationUnreachable {
        return WhyUndelivered::Unreachable;
    }
    match notice.code {
        icmp::IcmpCode::PROTOCOL_UNREACHABLE | icmp::IcmpCode::PORT_UNREACHABLE => {
            WhyUndelivered::PortUnreachable
        }
        icmp::IcmpCode::FRAGMENTATION_NEEDED => {
            let mtu = if notice.next_hop_mtu == 0 {
                576
            } else {
                notice.next_hop_mtu
            };
            let size = DatagramSize::within(mtu).max(DatagramSize::LEAST);
            if size.octets() < length.saturating_sub(8) {
                WhyUndelivered::TooLarge(size)
            } else {
                WhyUndelivered::Unreachable
            }
        }
        _ => WhyUndelivered::Unreachable,
    }
}

/// A datagram for a lending socket the core did not copy: its socket's
/// flow and where its data lies in the Ethernet payload of the frame, whose
/// buffer its holder lends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LendTo<B> {
    pub flow: Flow,
    pub lender: Lender<B>,
    pub remote: Remote,
    pub to: SentTo,
    pub data: core::ops::Range<usize>,
}

/// To whom a datagram was sent that a socket receives.
///
/// SOURCE: RFC 1122, 4.1.3.5: who receives one is told to which address it came.
///
/// It begins at a word and ends at one, so that it is copied by words, and what lies behind it in a block is where it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(align(4))]
pub enum SentTo {
    /// The interface's own address.
    Us,
    /// Every host of the network.
    Everybody,
    /// A group that the socket is in.
    Group(Ipv4Group),
}

/// How an open socket takes a datagram.
enum Receives<B> {
    Copied,
    Lent(Lender<B>),
}

/// A datagram for an open socket, its data still in the frame and its sum not made yet: nothing is learned from it
/// before that.
struct Arrived<'f, B, const SOCKETS: usize> {
    socket: Index<SOCKETS>,
    receives: Receives<B>,
    remote: Remote,
    to: SentTo,
    data: Unsummed<'f>,
}

/// A datagram's data whose checksum nobody has compared. Whoever takes the data compares it: as it lies, or as it is
/// copied, in one pass over it.
#[derive(Clone, Copy)]
struct Unsummed<'f> {
    data: &'f [u8],
    /// The sum of what stands before the data, the field among it. Its sender may have computed none (RFC 768, a
    /// field of zero).
    before: Option<Checksum>,
}

/// The sum of a datagram is wrong.
struct Damaged;

impl<'f> Unsummed<'f> {
    /// The data, where it lies.
    pub(super) fn read(self) -> Result<&'f [u8], Damaged> {
        match self.before {
            Some(before) if !before.with(self.data).verifies() => Err(Damaged),
            _ => Ok(self.data),
        }
    }

    /// The data into `block`, which holds nothing of use behind an error.
    fn copy<B, const SIZE: usize>(self, block: &mut Block<'_, B, SIZE>) -> Result<(), NetEvent> {
        let Some(before) = self.before else {
            return block.fill(self.data).map_err(|_| NetEvent::TooLong);
        };
        let sum = block
            .fill_summed(self.data, before)
            .map_err(|_| NetEvent::TooLong)?;
        if sum.verifies() {
            Ok(())
        } else {
            Err(NetEvent::Checksum)
        }
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// Take one received frame. Its octets are read here and copied only
    /// when delivered, so the port's buffer returns with the call.
    pub fn input(
        &mut self,
        now: Instant,
        frame: &[u8],
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let Ok((header, payload)) = EthernetHeader::parse(frame) else {
            report(events, || NetEvent::Malformed);
            return;
        };
        let view = EthernetFrameView {
            destination: header.destination,
            source: header.source,
            ether_type: header.ether_type,
            payload,
        };
        // A frame given as octets is no port's buffer: it is copied.
        if let Some(arrived) = self.arrived(now, view, pool, events) {
            self.copy_in(arrived, pool, events);
        }
    }

    /// As [`Self::input`], for a frame whose fields a port read apart from its
    /// payload, held as `holding` says. A datagram for a lending socket in a
    /// lendable buffer is not copied: the answer names its socket and where
    /// its data lies in the frame's payload, for its holder to lend.
    pub fn input_view(
        &mut self,
        now: Instant,
        frame: EthernetFrameView<'_>,
        holding: Holding,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Option<LendTo<B>> {
        let payload = frame.payload;
        let arrived = self.arrived(now, frame, pool, events)?;
        match (&arrived.receives, holding) {
            (Receives::Lent(lender), Holding::Lendable) => {
                let Ok(data) = arrived.data.read() else {
                    report(events, || NetEvent::Checksum);
                    return None;
                };
                // It lies inside `payload`, which the parse sliced.
                let at = data.as_ptr().addr().checked_sub(payload.as_ptr().addr());
                let Some((at, end)) = at.and_then(|at| Some((at, at.checked_add(data.len())?)))
                else {
                    report(events, || NetEvent::Malformed);
                    return None;
                };
                Some(LendTo {
                    flow: Flow::socket(arrived.socket.erased()),
                    lender: *lender,
                    remote: arrived.remote,
                    to: arrived.to,
                    data: at..end,
                })
            }
            (Receives::Lent(_), Holding::Copied(CopyReason::Pressure)) => {
                let read = arrived.data.read();
                report(events, || match read {
                    Ok(_) => NetEvent::PressureCopy,
                    Err(Damaged) => NetEvent::Checksum,
                });
                None
            }
            // The device's copy by the frame's form: into a block of the
            // socket's group, as a copying socket takes it.
            (Receives::Lent(_), Holding::Copied(CopyReason::Format)) | (Receives::Copied, _) => {
                self.copy_in(arrived, pool, events);
                None
            }
        }
    }

    /// As [`Self::input_view`], of a frame that a port copied into `block`, a block of `pool`: its
    /// payload is the block's first `length` octets. A datagram for a socket is the socket's as it
    /// lies there, with no further copy; for whatever else the frame was, the block goes home.
    #[inline(never)]
    pub fn input_block(
        &mut self,
        now: Instant,
        frame: CopiedFrame<Block<'m, B, SIZE>>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let CopiedFrame {
            destination,
            source,
            ether_type,
            length,
            place: mut block,
        } = frame;
        if block.narrow(0, length.octets()).is_err() {
            pool.give(block);
            report(events, || NetEvent::TooLong);
            return;
        }
        let payload = block.octets();
        let view = EthernetFrameView {
            destination,
            source,
            ether_type,
            payload,
        };
        let arrived = self.arrived(now, view, pool, events);
        let datagram = arrived.and_then(|arrived| {
            let Ok(data) = arrived.data.read() else {
                report(events, || NetEvent::Checksum);
                return None;
            };
            // It lies inside `payload`, which the parse sliced.
            let begins = data.as_ptr().addr().wrapping_sub(payload.as_ptr().addr());
            let from_to = (arrived.remote, arrived.to);
            Some((arrived.socket, from_to, begins, data.len()))
        });
        let Some((socket, from_to, begins, length)) = datagram else {
            pool.give(block);
            return;
        };
        let taken = self.receive_block(socket, from_to, block, (begins, length), pool);
        if let Err((block, refused)) = taken {
            pool.give(block);
            report(events, || refused);
        }
    }

    /// Hand `block` to `socket`, the datagram's data `length` octets from `begins` on.
    fn receive_block(
        &mut self,
        socket: Index<SOCKETS>,
        (remote, to): (Remote, SentTo),
        mut block: Block<'m, B, SIZE>,
        (begins, length): (usize, usize),
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<(), (Block<'m, B, SIZE>, NetEvent)> {
        let socket = socket.slot(&mut self.sockets);
        if socket.received.is_full() {
            return Err((block, NetEvent::ReceiveFull));
        }
        if block.narrow(begins, length).is_err() {
            return Err((block, NetEvent::Malformed));
        }
        if pool.regroup(&mut block, socket.group).is_err() {
            return Err((block, NetEvent::GroupLimit));
        }
        block.came(to);
        let datagram = Arrival::Datagram(Datagram { remote, block });
        match socket.received.push_back(datagram) {
            Err(Arrival::Datagram(datagram)) => Err((datagram.block, NetEvent::ReceiveFull)),
            Ok(()) | Err(Arrival::Undelivered(_)) => Ok(()),
        }
    }

    /// Take one received frame but a datagram for a socket, which comes back
    /// to be copied or lent.
    fn arrived<'f>(
        &mut self,
        now: Instant,
        frame: EthernetFrameView<'f>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Option<Arrived<'f, B, SOCKETS>> {
        if frame.destination != self.station.hardware && frame.destination != Eui48::BROADCAST {
            match frame.destination.kind() {
                Eui48Kind::Group(station) if self.for_a_group(station, &frame) => {}
                Eui48Kind::Group(_) | Eui48Kind::Individual(_) => return None,
            }
        }
        let ether_type = frame.ether_type;
        if ether_type == EtherType::ARP {
            self.input_arp(now, frame.payload, events);
            None
        } else if ether_type == EtherType::IPV4 {
            // Its answers go to the station that sent it.
            let Ok(from) = IndividualAddress::for_interface(frame.source) else {
                report(events, || NetEvent::Malformed);
                return None;
            };
            self.input_ipv4(now, from, frame.payload, pool, events)
        } else {
            None
        }
    }

    /// Whether `frame`, which came to the group `station`, has a datagram to a group of hosts, and somebody hears one
    /// that has this station address.
    ///
    /// SOURCE: RFC 1122, 3.3.6: a datagram that came to a group of stations is let go unless it is to a group of hosts.
    fn for_a_group(&self, station: GroupAddress, frame: &EthernetFrameView<'_>) -> bool {
        frame.ether_type == EtherType::IPV4
            && self.groups.listens_at(station) == Has::Something
            && Ipv4Header::parse(frame.payload)
                .is_ok_and(|packet| Ipv4Group::new(packet.destination()).is_some())
    }

    fn input_arp(&mut self, now: Instant, payload: &[u8], events: &mut impl EventSink<NetEvent>) {
        let packet = match Arp::parse(payload) {
            Ok(Some(packet)) => packet,
            Ok(None) => return,
            Err(_) => {
                report(events, || NetEvent::Malformed);
                return;
            }
        };
        // A neighbor is one station. Of a sender that says a group's address nothing is learned,
        // nothing is answered, and no lease hears it: what is sent to its address would go to
        // every member of the group (RFC 1812, 3.3.2, asks it of a router).
        let Ok(sender) = IndividualAddress::for_interface(packet.sender_hardware) else {
            report(events, || NetEvent::Malformed);
            return;
        };
        let for_us = self
            .address
            .ipv4()
            .is_some_and(|ipv4| packet.target_protocol == ipv4.address());
        let target = if for_us {
            crate::neighbor::ArpTarget::Us
        } else {
            crate::neighbor::ArpTarget::Other
        };
        // RFC 5227, 2.1.1 and RFC 2131, 4.4.1: a probe's sender has no address
        // yet and says 0.0.0.0, which names no neighbor.
        if packet.sender_protocol != Ipv4Address::UNSPECIFIED
            && self
                .neighbors
                .learn(now, packet.sender_protocol, sender, target)
                == Learned::Neighbor
        {
            self.neighbors_moved();
        }
        if let Some(server) = self.address.server_mut()
            && let Err(event) = server.heard(now, packet.sender_protocol, sender, &mut self.serial)
        {
            report(events, || NetEvent::Leasing(event));
        }
        if for_us && packet.operation == Operation::Request {
            let reply = Reply {
                serial: self.next_serial(),
                hardware: sender,
                address: packet.sender_protocol,
            };
            if self.replies.push(reply).is_err() {
                report(events, || NetEvent::ReplyDropped);
            }
        }
    }

    fn input_ipv4<'f>(
        &mut self,
        now: Instant,
        from: IndividualAddress,
        payload: &'f [u8],
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Option<Arrived<'f, B, SOCKETS>> {
        let Ok(packet) = Ipv4Header::parse(payload) else {
            report(events, || NetEvent::Malformed);
            return None;
        };
        let (source, destination) = (packet.source(), packet.destination());
        // The frame may have come to our station alone: an access point may send a group's so, to each of its own.
        let group = Ipv4Group::new(destination);
        let heard = group.is_some_and(|group| self.groups.any_hears(group) == Has::Something);
        let to_us = self
            .address
            .ipv4()
            .is_some_and(|ipv4| ipv4.address() == destination);
        let ours = heard || to_us || self.is_broadcast(destination);
        // RFC 2131, 2 and 4.1: before its address, a client takes what a
        // server unicasts to the address it offers; the client's own checks
        // decide.
        let leasing = group.is_none()
            && self.address.client().is_some()
            && packet.protocol() == IpProtocol::UDP;
        if !ours && !leasing {
            return None;
        }
        let intact = payload
            .first()
            .map(|first| usize::from(Ipv4VersionIhl::from_bytes([*first]).ihl()).saturating_mul(4))
            .and_then(|header| payload.get(..header))
            .is_some_and(|header| Checksum::new().with(header).verifies());
        if !intact {
            report(events, || NetEvent::Checksum);
            return None;
        }
        // RFC 1112, 7.2, and RFC 1122, 3.2.1.3: a datagram is from one host.
        if self.is_broadcast(source) || Ipv4Group::new(source).is_some() {
            report(events, || NetEvent::BadSource);
            return None;
        }
        let protocol = packet.protocol();
        let known = match protocol {
            IpProtocol::UDP | IpProtocol::ICMP => true,
            IpProtocol::TCP => self.tcp.places() != 0,
            // Where no socket hears a group, no router's query is for us.
            IpProtocol::IGMP => heard,
            _ => false,
        };
        if !known {
            return None;
        }
        if packet.is_fragment() {
            report(events, || NetEvent::Fragment);
            return None;
        }
        if protocol == IpProtocol::TCP {
            let own = self
                .usable(now)
                .is_some_and(|ipv4| ipv4.address() == destination);
            // MUST-57 and MUST-63: a segment is between two hosts.
            if own && is_unicast(source) {
                let mut reached = Reached {
                    now,
                    from,
                    source,
                    destination,
                    segment_size: self.segment_size(),
                    back: Hop::Unknown,
                    octets: packet.payload(),
                };
                self.input_tcp(&mut reached, pool, events);
            } else {
                report(events, || NetEvent::BadSource);
            }
            return None;
        }
        if protocol == IpProtocol::IGMP {
            let alert = if Ipv4Header::alerts_routers(payload) {
                Alert::Given
            } else {
                Alert::Missing
            };
            let message = packet.payload();
            self.input_query(now, (destination, alert), message, events);
            return None;
        }
        if protocol == IpProtocol::ICMP {
            self.input_icmp(now, source, destination, packet.payload(), pool, events);
            return None;
        }
        let datagram = packet.payload();
        let Ok((header, data)) = UdpHeader::parse(datagram) else {
            report(events, || NetEvent::Malformed);
            return None;
        };
        // Zero says that the sender computed none, RFC 768.
        let before = (header.checksum != 0).then(|| {
            ipv4_pseudo_header(source, destination, IpProtocol::UDP, header.length)
                .numbers(header.numbers())
        });
        let data = Unsummed { data, before };
        let port = header.ports.destination;
        let own = group.is_none()
            && ((self.address.client().is_some() && port == dhcp::CLIENT_PORT)
                || (self.address.server().is_some() && port == dhcp::SERVER_PORT));
        // Asked before the sockets: a question's port is drawn, and one may have it since.
        if self.names.awaits(source, header.ports) == Has::Something
            && self
                .address
                .ipv4()
                .is_some_and(|ipv4| ipv4.address() == destination)
        {
            let answered = match data.read() {
                Ok(message) => self
                    .names
                    .input(now, source, header.ports, message)
                    .map_err(NetEvent::Name),
                Err(Damaged) => Err(NetEvent::Checksum),
            };
            match answered {
                Ok(()) => self.names_go_on(now),
                Err(event) => report(events, || event),
            }
            return None;
        }
        let found = Index::<SOCKETS>::every()
            .zip(&self.sockets)
            .find_map(|(index, socket)| match &socket.opened {
                Opened::Open {
                    port: bound, mode, ..
                } if *bound == port
                    && ours
                    && !own
                    && group.is_none_or(|group| {
                        self.groups.hears(index.erased(), group) == Has::Something
                    }) =>
                {
                    Some((index, mode))
                }
                Opened::Open { .. } | Opened::Closed => None,
            });
        // A socket's is summed as it is taken.
        let receives = match found {
            Some((socket, Mode::Copy)) => Some((socket, Receives::Copied)),
            Some((socket, Mode::Lend(lender))) => Some((socket, Receives::Lent(*lender))),
            Some((_, Mode::SendOnly)) | None => None,
        };
        if let Some((socket, receives)) = receives {
            return Some(Arrived {
                socket,
                receives,
                remote: Remote {
                    address: source,
                    port: header.ports.source,
                },
                to: match group {
                    Some(group) => SentTo::Group(group),
                    None if to_us => SentTo::Us,
                    None => SentTo::Everybody,
                },
                data,
            });
        }
        let Ok(data) = data.read() else {
            report(events, || NetEvent::Checksum);
            return None;
        };
        if group.is_none() && self.address.client().is_some() && port == dhcp::CLIENT_PORT {
            if header.ports.source == dhcp::SERVER_PORT {
                self.input_dhcp(now, source, data, pool, events);
            } else {
                report(events, || NetEvent::NoSocket);
            }
            return None;
        }
        if !ours {
            return None;
        }
        if group.is_none()
            && port == dhcp::SERVER_PORT
            && let Some(server) = self.address.server_mut()
        {
            let cast = if server.ipv4().address() == destination {
                Cast::Unicast
            } else {
                Cast::Broadcast
            };
            if let Err(event) = server.input(now, cast, data, &mut self.serial) {
                report(events, || NetEvent::Leasing(event));
            }
            return None;
        }
        report(events, || match found {
            Some(_) => NetEvent::SendOnly,
            None => NetEvent::NoSocket,
        });
        None
    }

    /// A router's query of groups, or a word of another host to one.
    #[cold]
    #[inline(never)]
    fn input_query(
        &mut self,
        now: Instant,
        (destination, alert): (Ipv4Address, Alert),
        message: &[u8],
        events: &mut impl EventSink<NetEvent>,
    ) {
        if !Checksum::new().with(message).verifies() {
            report(events, || NetEvent::Checksum);
            return;
        }
        let read = self
            .groups
            .input(now, destination, alert, message, &mut self.serial);
        if let Err(why) = read {
            report(events, || NetEvent::Query(why));
        }
    }

    /// A TCP segment from another host to our own address.
    fn input_tcp(
        &mut self,
        reached: &mut Reached<'_>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let (ends, opens) = (self.tcp.ends(), self.tcp.opens());
        let mut input = self.tcp.input(reached, pool, &mut self.serial);
        if input == Err(Told::AsksHop) {
            // A handshake: only it asks where its answers go.
            reached.back = self.hop_to(reached.now, reached.source);
            input = self.tcp.input(reached, pool, &mut self.serial);
        }
        if self.tcp.opens() != opens
            && let Hop::Through(hop) = reached.back
        {
            // The connection keeps its neighbor from here on.
            self.resolve_for_data(reached.now, hop);
        }
        let ended = self.tcp.ends() != ends;
        if let Err(told) = input {
            report(events, || match told {
                Told::Malformed => NetEvent::Malformed,
                Told::Checksum => NetEvent::Checksum,
                Told::Lost(why) => NetEvent::TextLost(why),
                Told::AnswerDropped => NetEvent::ReplyDropped,
                Told::OpeningDropped | Told::AsksHop => NetEvent::OpeningDropped,
            });
        }
        if ended {
            self.neighbors_moved();
            self.forget_unneeded();
        }
    }

    /// The neighbor packets to `address` go through, if the table has an entry
    /// for it or can make one that is kept.
    fn hop_to(&self, now: Instant, address: Ipv4Address) -> Hop {
        let needs = self.data_needs();
        let dhcp = self.address.dhcp_hop();
        self.usable(now)
            .and_then(|ipv4| ipv4.next_hop(address))
            .filter(|hop| {
                self.data_may_resolve(*hop)
                    && self.neighbors.look(now, *hop, |at, kept| {
                        needs.keeps(Some(at), kept) || dhcp == Some(kept)
                    }) != Look::Full
            })
            .map_or(Hop::None, Hop::Through)
    }

    /// Copy `arrived` into a block of its socket's group.
    fn copy_in(
        &mut self,
        arrived: Arrived<'_, B, SOCKETS>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let socket = arrived.socket.slot(&mut self.sockets);
        if socket.received.is_full() {
            report(events, || NetEvent::ReceiveFull);
            return;
        }
        let mut block = match pool.take_as(socket.group) {
            Ok(block) => block,
            Err(refused) => {
                report(events, || match refused {
                    BlockRefused::NoneFree => NetEvent::NoBlock,
                    BlockRefused::GroupLimit => NetEvent::GroupLimit,
                });
                return;
            }
        };
        if let Err(refused) = arrived.data.copy(&mut block) {
            pool.give(block);
            report(events, || refused);
            return;
        }
        block.came(arrived.to);
        let datagram = Datagram {
            remote: arrived.remote,
            block,
        };
        if let Err(Arrival::Datagram(datagram)) =
            socket.received.push_back(Arrival::Datagram(datagram))
        {
            pool.give(datagram.block);
            report(events, || NetEvent::ReceiveFull);
        }
    }

    /// A server's message to the client port.
    fn input_dhcp(
        &mut self,
        now: Instant,
        source: Ipv4Address,
        message: &[u8],
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let before = self.address.ipv4();
        let Some(client) = self.address.client_mut() else {
            return;
        };
        let taken = client.input(now, source, message, &mut self.serial);
        match taken {
            Ok(()) => {
                self.configured();
                self.readdressed(before, pool, events);
                self.forget_unneeded();
            }
            Err(drop) => report(events, || NetEvent::Dhcp(drop)),
        }
    }

    /// An ICMP message to `destination`: an echo for this interface's
    /// address owes a reply, RFC 792 and RFC 1122, 3.2.2.6.
    fn input_icmp(
        &mut self,
        now: Instant,
        source: Ipv4Address,
        destination: Ipv4Address,
        message: &[u8],
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let done = match message
            .first()
            .copied()
            .map(icmp::MessageType::from_encoding)
        {
            Some(
                icmp::MessageType::DestinationUnreachable
                | icmp::MessageType::TimeExceeded
                | icmp::MessageType::ParameterProblem,
            ) => self.told_of_trouble(now, message, pool, events),
            _ => self.owe_echo(now, source, destination, message, pool),
        };
        if let Err(drop) = done {
            report(events, || NetEvent::Icmp(drop));
        }
    }

    /// `message` is about a packet of ours that did not arrive: the socket (RFC
    /// 1122, 4.1.3.3) or the connection (RFC 9293, 3.9.2.2, MUST-54) it is of
    /// hears so. Whoever sent it may be anyone on the way, so what it quotes is
    /// all there is to judge it by.
    fn told_of_trouble(
        &mut self,
        now: Instant,
        message: &[u8],
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Result<(), IcmpDrop> {
        if !Checksum::new().with(message).verifies() {
            return Err(IcmpDrop::Checksum);
        }
        let notice = Notice::parse(message).map_err(|_| IcmpDrop::Malformed)?;
        let quote = notice.quote;
        match quote.protocol {
            IpProtocol::UDP => return self.told_of_datagram(now, &notice, events),
            IpProtocol::TCP if self.tcp.places() != 0 => {}
            _ => return Err(IcmpDrop::Stray),
        }
        let segment = QuotedSegment::parse(quote.payload).ok_or(IcmpDrop::Malformed)?;
        let pair = Pair {
            local: quote.source,
            port: segment.ports.source,
            remote: Remote {
                address: quote.destination,
                port: segment.ports.destination,
            },
        };
        let ends = self.tcp.ends();
        let told = self
            .tcp
            .troubled(now, pair, segment.sequence, trouble_of(&notice), pool);
        if self.tcp.ends() != ends {
            self.neighbors_moved();
            self.forget_unneeded();
        }
        told.map_err(|Stray| IcmpDrop::Stray)
    }

    /// `notice` is about a datagram: the socket whose port sent it hears so.
    fn told_of_datagram(
        &mut self,
        now: Instant,
        notice: &Notice<'_>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Result<(), IcmpDrop> {
        let quote = notice.quote;
        let header = UdpHeader::parse_quoted(quote.payload).ok_or(IcmpDrop::Malformed)?;
        let ours = self
            .usable(now)
            .is_some_and(|ipv4| ipv4.address() == quote.source);
        // Nobody may send an error about what went to many (RFC 1122, 3.2.2).
        let to_one = is_unicast(quote.destination) && !self.is_broadcast(quote.destination);
        let socket = self
            .sockets
            .iter_mut()
            .find(|socket| socket.opened.port() == Some(header.ports.source))
            .filter(|_| ours && to_one)
            .ok_or(IcmpDrop::Stray)?;
        let word = Undelivered {
            remote: Remote {
                address: quote.destination,
                port: header.ports.destination,
            },
            why: why_undelivered(notice, header.length),
        };
        if socket.tell(word) == Laid::NoRoom {
            report(events, || NetEvent::ReceiveFull);
        }
        Ok(())
    }

    fn owe_echo(
        &mut self,
        now: Instant,
        source: Ipv4Address,
        destination: Ipv4Address,
        message: &[u8],
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<(), IcmpDrop> {
        let echo = Echo::parse(message).map_err(|_| IcmpDrop::Malformed)?;
        if !Checksum::new().with(message).verifies() {
            return Err(IcmpDrop::Checksum);
        }
        if echo.kind != icmp::MessageType::Echo {
            return Err(IcmpDrop::Other);
        }
        if echo.code != icmp::IcmpCode::ECHO {
            return Err(IcmpDrop::Malformed);
        }
        let ipv4 = self
            .usable(now)
            .filter(|ipv4| ipv4.address() == destination)
            .ok_or(IcmpDrop::Broadcast)?;
        if !is_unicast(source) {
            return Err(IcmpDrop::NoRoute);
        }
        if message.len() > SIZE {
            return Err(IcmpDrop::TooLong);
        }
        self.echoes.admits(now)?;
        let hop = ipv4.next_hop(source).ok_or(IcmpDrop::NoRoute)?;
        // The pool's last free block stays for data.
        if pool.free() <= 1 {
            return Err(IcmpDrop::NoBlock);
        }
        if self.resolve_for_data(now, hop) == Look::Full {
            return Err(IcmpDrop::NeighborsFull);
        }
        let mut block = pool.take().map_err(|_| IcmpDrop::NoBlock)?;
        if block.fill(message).is_err() {
            pool.give(block);
            self.forget_unneeded();
            return Err(IcmpDrop::TooLong);
        }
        let owed = Owed {
            serial: self.next_serial(),
            waits: self.waits(now),
            block,
            to: source,
            hop,
        };
        if let Err(owed) = self.echoes.push(owed) {
            pool.give(owed.block);
            self.forget_unneeded();
            return Err(IcmpDrop::Busy);
        }
        Ok(())
    }
}
