//! The core: sockets, frames in, work out.
//!
//! SOURCE: RFC 791 and RFC 1122 for IPv4; RFC 768 for UDP; RFC 826 for ARP;
//! RFC 2131 for DHCP (`dhcp`); RFC 792 for ICMP echo (`echo`).

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::IpProtocol;

use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length, RowIndex, copy};
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::ethernet::{self, EthernetHeader};
use oer_protocols_network_contracts_ethernet::{
    CopiedFrame, CopyReason, EthernetFrameView, Filled, Holding, LinkSnapshot, LinkState, Reaches,
};
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::dhcp;
use oer_protocols_network_wire::dns::{Name, NoAnswer, Question};
use oer_protocols_network_wire::icmp::{self, Echo, Notice};
use oer_protocols_network_wire::ip::{
    DsField, Dscp, IPV4_HEADER_LEN, Ipv4Fields, Ipv4Header, Ipv4VersionIhl,
};
use oer_protocols_network_wire::tcp::{self, QuotedSegment, SegmentSize, Span};
use oer_protocols_network_wire::transport::{Ports, UDP_HEADER_LEN, UdpHeader};
use oer_protocols_network_wire::udp_frame::UdpFrameTemplate;

use crate::block::{Block, BlockRefused, CoreBrand, Group, Pool, Tag};
use crate::dhcp::server::{Cast, Due, DueFrame, NoServer, ServerEvent, ServerReply, Serves};
use crate::dhcp::{Client, Destination, DhcpDrop, DhcpState, Lease, Outgoing, Servers};
use crate::diagnostics::{Count, counted};
use crate::dns::{Around, Asker, Looked, Looks, Names, NoNames};
use crate::echo::{Echoes, IcmpDrop, Owed};
use crate::interface::{Addressing, Interface, Ipv4, Station, is_unicast};
use crate::loans::{Lender, LoansRefused, NotLent};
use crate::neighbor::{Holds, Learned, Look, NeighborWrites, Neighbors};
use crate::payload::Payload;
use crate::places::{
    By, Command, Declared, Places, Protection, Running, Sending, Swept, ToldEnd, Vacant, Verdict,
    Waits, Whose,
};
use crate::serial::{Serial, Serials};
use crate::tcp::connection::{Cut, Works};
use crate::tcp::noted::Has;
use crate::tcp::table::{
    Carries, Goes, Hop, NoTcp, Reached, SegmentShort, Stray, Streams, Told, Wanted, Which,
};
use crate::tcp::{
    Accepted, ConnectRefused, ConnectionId, ConnectionOptions, Connects, Dropped, End,
    ListenOptions, ListenRefused, ListenerId, NoBlock, NotEnded, Pair, Progress, Read, Stored,
    Trouble, WindowBlocks, WriteRefused,
};
use oer_protocols_network_contracts_ethernet::Slot;

/// RFC 1122, 3.2.1.7: a default time to live large enough for the Internet.
///
/// DEPARTURE: RFC 9293, 3.9.2 (MUST-49), has a segment's configurable. Here it
/// is this number for whatever goes: 64 is what hosts have, nobody asks for
/// another, and each composition would have a field more to fill. The owner's
/// word, 2027-01-02.
const TIME_TO_LIVE: u8 = 64;
/// Headers before a datagram's data.
const HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN + UDP_HEADER_LEN;
/// An ARP frame.
const ARP_FRAME: usize = ethernet::HEADER_LEN + arp::PACKET_LEN;
/// Ethernet and IPv4 headers: an echo reply's, and a segment's.
const IP_HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN;
/// What control work and a default socket carry.
const BEST_EFFORT: Dscp = Dscp::from_field(oer_portable_values_bounded::bits::U8::constant::<0>());

/// A peer's address and port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Remote {
    pub address: Ipv4Address,
    pub port: u16,
}

/// One piece of work. A serial never comes back, so a grant names this work
/// and no later work in its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Work {
    Reply {
        serial: Serial,
    },
    Request {
        neighbor: RowIndex,
        serial: Serial,
    },
    Datagram {
        socket: RowIndex,
        place: RowIndex,
        serial: Serial,
        /// While what its demand found of the next hop holds: none for a
        /// broadcast. The station address found goes with the grant.
        found: Option<Holds>,
    },
    /// The DHCP client's owed message.
    Dhcp {
        serial: Serial,
    },
    /// What the DHCP server owes: a reply, or a probe's request.
    Leasing {
        serial: Serial,
    },
    /// An echo reply owed.
    Echo {
        serial: Serial,
        /// As a datagram's.
        found: Holds,
    },
    /// A question for the addresses of a name.
    Question {
        serial: Serial,
        /// As a datagram's.
        found: Holds,
    },
    /// A segment of a connection, or an answer to one of no connection.
    Segment {
        which: Which,
        /// As a datagram's; an answer goes to the station it was asked from.
        found: Option<Holds>,
    },
}

/// Work that is ready, before any frame of it exists. Its grant sends to the
/// station address the core found, so what its reader sees cannot be
/// changed:
///
/// ```compile_fail,E0616
/// # use oer_protocols_network_core::Demand;
/// fn retarget<B>(demand: &mut Demand<B>) {
///     demand.peer = [0x02; 6];
/// }
/// ```
#[derive(Debug, Eq, PartialEq)]
pub struct Demand<B> {
    work: Work,
    /// The station address it was found for: another is other work.
    peer: Eui48,
    dscp: Dscp,
    brand: Tag<B>,
}

impl<B> Demand<B> {
    /// What is known of it.
    pub const fn ready(&self) -> Ready {
        let flow = self.flow();
        Ready {
            class: match flow {
                Some(_) => Class::Data,
                None => Class::Control,
            },
            peer: self.peer,
            flow,
            dscp: self.dscp,
        }
    }

    /// The station that its frame goes to, and the DSCP that its header has.
    pub(crate) const fn goes_to(&self) -> (Eui48, Dscp) {
        (self.peer, self.dscp)
    }

    /// Whose data it carries: a socket's or a connection's; none of control work.
    pub(crate) const fn flow(&self) -> Option<Flow> {
        match self.work {
            Work::Datagram { socket, .. } => Some(Flow::socket(socket)),
            Work::Segment {
                which:
                    Which::Of {
                        place,
                        cut: Cut::Piece(_),
                        ..
                    },
                ..
            } => Some(Flow(FlowOf::Connection(place))),
            Work::Segment { .. }
            | Work::Reply { .. }
            | Work::Request { .. }
            | Work::Dhcp { .. }
            | Work::Leasing { .. }
            | Work::Echo { .. }
            | Work::Question { .. } => None,
        }
    }

    /// Choose this work.
    pub const fn grant(self) -> Grant<B> {
        Grant(self)
    }
}

/// What kind of work a frame is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// The network's own, which keeps it working.
    Control,
    /// An application's.
    Data,
}

/// What is known of work that is ready, before any frame of it exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ready {
    pub class: Class,
    /// The next hop's station address, whose budget this work spends.
    pub peer: Eui48,
    /// Whose it is; control work is the network's.
    pub flow: Option<Flow>,
    /// Its priority.
    pub dscp: Dscp,
}

/// The right to send one piece of work, and no other: the demand that was chosen.
#[derive(Debug, Eq, PartialEq)]
pub struct Grant<B>(Demand<B>);

impl<B> Grant<B> {
    /// The work, as it was found.
    pub(crate) const fn demand(&self) -> &Demand<B> {
        &self.0
    }

    /// The station that its frame goes to, and the DSCP that its header has.
    pub(crate) const fn goes_to(&self) -> (Eui48, Dscp) {
        self.0.goes_to()
    }

    /// Whose data it carries.
    pub(crate) const fn flow(&self) -> Option<Flow> {
        self.0.flow()
    }

    /// The socket and the place of a datagram; none of other work.
    pub(crate) const fn datagram(&self) -> Option<(RowIndex, RowIndex)> {
        match self.0.work {
            Work::Datagram { socket, place, .. } => Some((socket, place)),
            _ => None,
        }
    }
}

/// A frame ready to write, as values: any but a datagram's, which is written from its place
/// ([`Core::write_datagram`]).
#[derive(Debug)]
pub(crate) enum Frame<'a, R> {
    Arp([u8; ARP_FRAME]),
    /// The DHCP client's message, written in the slot after its headers,
    /// the UDP checksum last.
    Dhcp {
        headers: UdpHeaders,
        message: Outgoing,
    },
    /// The DHCP server's reply, written as the client's message is.
    Leasing {
        headers: UdpHeaders,
        reply: R,
    },
    /// A question for the addresses of a name, written as the client's message is.
    Question {
        headers: UdpHeaders,
        question: Question<'a>,
    },
    /// An echo reply: the request's identity and data under a new header.
    Echo {
        headers: [u8; IP_HEADERS],
        reply: [u8; icmp::ECHO_HEADER_LEN],
        data: &'a [u8],
    },
}

/// Where a datagram's data is.
enum Data<'a, T> {
    /// In the block of its command.
    Stored(&'a [u8]),
    /// Its producer's, who has the tag.
    Produced(T),
}

/// Whether a link of the port came or went since it was looked at last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkNews {
    AsBefore,
    Changed,
}

/// One accepted work, unique for its brand's life: no two open works share
/// it, and a place's next work has another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkId {
    serial: Serial,
    place: RowIndex,
}

impl WorkId {
    /// The command place it runs in, among the `CREDITS` of its socket. Its serial tells it from the place's other
    /// works.
    pub fn place<const CREDITS: usize>(self) -> Index<CREDITS> {
        self.place.within()
    }
}

/// Why a producer did not fill a work's data. The work ends
/// [`Outcome::Declined`]: it did not go out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Declined {
    /// The data the work was declared for is gone or was overwritten: its
    /// source moved on.
    Stale,
    /// The producer cannot write its data into the region it was lent.
    Unwritable,
}

/// Why the core's own fill of a slot failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FillFailed {
    /// The room a port gave does not hold the frame.
    SlotTooShort,
    /// The producer declined to fill a declared work.
    Declined(Declined),
}

impl<R: ServerReply + Copy> Frame<'_, R> {
    pub(crate) fn length(&self) -> usize {
        match self {
            Self::Arp(frame) => frame.len(),
            Self::Dhcp { message, .. } => HEADERS.saturating_add(message.length().get()),
            Self::Leasing { reply, .. } => HEADERS.saturating_add(reply.length().get()),
            Self::Question { question, .. } => HEADERS.saturating_add(question.length().get()),
            Self::Echo {
                headers,
                reply,
                data,
            } => headers
                .len()
                .saturating_add(reply.len())
                .saturating_add(data.len()),
        }
    }

    /// Write the frame into `slot`.
    pub(crate) fn write(&self, room: &mut Slot<'_>) -> Result<(), FillFailed> {
        let slot = room.octets();
        match self {
            // Control frames are rare beside data: their writes stay apart
            // from a segment's own path.
            Self::Arp(frame) => write_arp(slot, frame),
            Self::Dhcp { headers, message } => {
                write_message(slot, headers, message.length().get(), |writer| {
                    message.write(writer)
                })
            }
            Self::Leasing { headers, reply } => {
                write_message(slot, headers, reply.length().get(), |writer| {
                    reply.write(writer)
                })
            }
            Self::Question { headers, question } => {
                write_message(slot, headers, question.length().get(), |writer| {
                    question.write(writer)
                })
            }
            Self::Echo {
                headers,
                reply,
                data,
            } => write_echo(slot, headers, *reply, data),
        }
    }
}

/// Write an ARP frame into `slot`.
#[cold]
#[inline(never)]
fn write_arp(slot: &mut [u8], frame: &[u8; ARP_FRAME]) -> Result<(), FillFailed> {
    Writer::new(slot)
        .write(frame)
        .map_err(|_| FillFailed::SlotTooShort)
}

/// Write a message of the network's own, of `length` octets, into `slot` behind its headers,
/// the UDP checksum last.
#[cold]
#[inline(never)]
fn write_message(
    slot: &mut [u8],
    headers: &UdpHeaders,
    length: usize,
    write: impl FnOnce(&mut Writer<'_>) -> Result<(), oer_portable_values_wire::Error>,
) -> Result<(), FillFailed> {
    let (head, rest, sum) = headers.open(slot)?;
    let data = rest.get_mut(..length).ok_or(FillFailed::SlotTooShort)?;
    write(&mut Writer::new(data)).map_err(|_| FillFailed::SlotTooShort)?;
    UdpFrameTemplate::close(head, sum.with(data));
    Ok(())
}

/// Write an echo reply into `slot`: the request's identity and data under
/// new headers.
#[cold]
#[inline(never)]
fn write_echo(
    slot: &mut [u8],
    headers: &[u8; IP_HEADERS],
    reply: [u8; icmp::ECHO_HEADER_LEN],
    data: &[u8],
) -> Result<(), FillFailed> {
    let (network, rest) = slot
        .split_first_chunk_mut()
        .ok_or(FillFailed::SlotTooShort)?;
    *network = *headers;
    let (echo, rest) = rest
        .split_first_chunk_mut()
        .ok_or(FillFailed::SlotTooShort)?;
    *echo = reply;
    let place = rest.get_mut(..data.len()).ok_or(FillFailed::SlotTooShort)?;
    copy(place, data);
    Ok(())
}

/// The headers of a UDP datagram of the network's own: a template made for this frame alone, the length of its
/// data, and its identification.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UdpHeaders {
    template: UdpFrameTemplate,
    length: DatagramSize,
    identification: u16,
}

impl UdpHeaders {
    /// The headers of these fields, for a datagram of `length` octets of data.
    fn new(ethernet: &EthernetHeader, ip: &Ipv4Fields, ports: Ports, length: DatagramSize) -> Self {
        Self {
            template: UdpFrameTemplate::new(ethernet, ip, ports),
            length,
            identification: ip.identification,
        }
    }

    /// See [`open_headers`].
    fn open<'s>(&self, slot: &'s mut [u8]) -> Result<OpenHeaders<'s>, FillFailed> {
        open_headers(slot, &self.template, self.length, self.identification)
    }
}

/// The headers' region of a frame, whose UDP checksum [`UdpFrameTemplate::close`] writes last, the data's region
/// behind it, and the sum that the UDP checksum starts from.
type OpenHeaders<'s> = (&'s mut [u8; HEADERS], &'s mut [u8], Checksum);

/// Write the headers of a datagram of `length` octets of data, numbered `identification`, at the front of `slot`:
/// `template`'s octets once, and the fields that vary in place.
fn open_headers<'s>(
    slot: &'s mut [u8],
    template: &UdpFrameTemplate,
    length: DatagramSize,
    identification: u16,
) -> Result<OpenHeaders<'s>, FillFailed> {
    let (head, rest) = slot
        .split_first_chunk_mut::<HEADERS>()
        .ok_or(FillFailed::SlotTooShort)?;
    let sum = template
        .write(head, usize::from(length.octets()), identification)
        // No packet is too short for a datagram's size.
        .map_err(|_| FillFailed::SlotTooShort)?;
    Ok((head, rest, sum))
}

/// What a socket's datagram to one remote shares with the next to it: its
/// next hop, the look that found the neighbor's station address, and its
/// headers' template. It holds while the interface's address version and
/// that look hold and the remote is the same; the socket's port and marking
/// stay for the socket's life, which made it. A datagram it serves skips
/// the route, the neighbor table and the headers' assembly; one it does not
/// serve takes them and prepares the next.
#[derive(Clone, Copy, Debug)]
struct Prepared<const NEIGHBORS: usize> {
    remote: Remote,
    version: u32,
    hop: Option<Ipv4Address>,
    /// The neighbor's entry; none for a broadcast.
    through: Option<Index<NEIGHBORS>>,
    /// The look and the station address it found; none for a broadcast.
    found: Option<(Holds, Eui48)>,
    template: UdpFrameTemplate,
}

/// Where a socket's next datagrams go: to `remote` through `hop`.
struct Through<const NEIGHBORS: usize> {
    remote: Remote,
    /// The address in use, by its changes.
    version: u32,
    /// None for a broadcast, with its entry.
    hop: Option<(Ipv4Address, Index<NEIGHBORS>)>,
    /// The station, its address and the socket's port.
    from: (Eui48, Ipv4Address, u16),
    services: DsField,
}

impl<const NEIGHBORS: usize> Through<NEIGHBORS> {
    /// What those datagrams have in common, for as long as the neighbor's entry holds; none where it has none any more.
    fn prepare(
        &self,
        now: Instant,
        neighbors: &Neighbors<NEIGHBORS>,
    ) -> Option<Prepared<NEIGHBORS>> {
        let Self {
            remote,
            version,
            hop,
            from: (hardware, source, port),
            services,
        } = *self;
        let found = match hop {
            Some((_, at)) => {
                let found = neighbors.at(now, at)?;
                Some((found.holds(), found.hardware.get()))
            }
            None => None,
        };
        let ethernet = EthernetHeader {
            destination: found.map_or(Eui48::BROADCAST, |(_, peer)| peer),
            source: hardware,
            ether_type: EtherType::IPV4,
        };
        let ip = Ipv4Fields {
            services,
            total_length: 0,
            identification: 0,
            time_to_live: TIME_TO_LIVE,
            protocol: IpProtocol::UDP,
            source,
            destination: remote.address,
        };
        let ports = Ports {
            source: port,
            destination: remote.port,
        };
        Some(Prepared::new(
            remote, version, hop, found, &ethernet, &ip, ports,
        ))
    }
}

impl<const NEIGHBORS: usize> Prepared<NEIGHBORS> {
    fn new(
        remote: Remote,
        version: u32,
        hop: Option<(Ipv4Address, Index<NEIGHBORS>)>,
        found: Option<(Holds, Eui48)>,
        ethernet: &EthernetHeader,
        ip: &Ipv4Fields,
        ports: Ports,
    ) -> Self {
        Self {
            remote,
            version,
            hop: hop.map(|(hop, _)| hop),
            through: hop.map(|(_, at)| at),
            found,
            template: UdpFrameTemplate::new(ethernet, ip, ports),
        }
    }

    /// Whether this serves a datagram to `remote` now. Under the same address of the interface it goes through the same
    /// neighbor: a change of that ends whatever was accepted before.
    fn serves(
        &self,
        remote: Remote,
        version: u32,
        neighbors: &Neighbors<NEIGHBORS>,
        now: Instant,
    ) -> bool {
        self.remote == remote
            && self.version == version
            && self
                .found
                .is_none_or(|(holds, _)| neighbors.holds_still(&holds, now))
    }
}

/// What a socket's last datagrams prepared for the next to the same remotes, each by the last bits of its address: as many
/// as there are neighbors. One that is not there, or serves no more, is made anew and takes its place, so nothing is refused
/// for want of one.
#[derive(Debug)]
struct Remembered<const NEIGHBORS: usize>([Kept<NEIGHBORS>; NEIGHBORS]);

/// `Nothing` is a zero octet, as an empty place of [`Places`] is, and so the table is written where it stays.
#[derive(Debug)]
#[repr(u8)]
enum Kept<const NEIGHBORS: usize> {
    Nothing,
    Is(Prepared<NEIGHBORS>),
}

impl<const NEIGHBORS: usize> Remembered<NEIGHBORS> {
    const fn nothing() -> Self {
        Self([const { Kept::Nothing }; NEIGHBORS])
    }

    fn forget(&mut self) {
        for place in &mut self.0 {
            *place = Kept::Nothing;
        }
    }

    fn place(remote: Remote) -> Index<NEIGHBORS> {
        let [.., last] = remote.address.octets();
        Index::residue(last.into())
    }

    fn of(&self, remote: Remote) -> Option<&Prepared<NEIGHBORS>> {
        match Self::place(remote).entry(&self.0) {
            Kept::Nothing => None,
            Kept::Is(prepared) => Some(prepared),
        }
    }

    fn keep(&mut self, prepared: Prepared<NEIGHBORS>) {
        *Self::place(prepared.remote).slot(&mut self.0) = Kept::Is(prepared);
    }
}

/// A socket. Its handle is not a copy: closing consumes it.
#[derive(Debug, Eq, PartialEq)]
pub struct SocketId<B> {
    /// Its place among the core's; `serial` is that of the socket opened there.
    index: RowIndex,
    serial: Serial,
    brand: Tag<B>,
}

/// A socket that a core is made with ([`CoreBrand::socket`]).
#[derive(Debug)]
pub struct FirstSocket<B> {
    serial: Serial,
    port: u16,
    dscp: Dscp,
    group: Group<B>,
}

impl<B, N> CoreBrand<B, N> {
    /// The socket that this brand's core will be made with, whose datagrams carry `dscp` and whose
    /// received ones count toward `group`. It is open once the core is made with it
    /// ([`NetworkOwner::with_first`](crate::NetworkOwner::with_first)); without, its handle is
    /// stale.
    pub const fn socket(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
    ) -> (FirstSocket<B>, SocketId<B>) {
        let serial = self.serial.next();
        let first = FirstSocket {
            serial,
            port,
            dscp,
            group,
        };
        let id = SocketId {
            index: Index::<1>::FIRST.erased(),
            serial,
            brand: PhantomData,
        };
        (first, id)
    }
}

/// Whose work or datagram it is among a core's: a socket's or a connection's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Flow(FlowOf);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FlowOf {
    Socket(RowIndex),
    Connection(RowIndex),
}

impl Flow {
    const fn socket(index: RowIndex) -> Self {
        Self(FlowOf::Socket(index))
    }
}

impl<B> SocketId<B> {
    /// The flow this socket's work carries.
    pub const fn flow(&self) -> Flow {
        Flow::socket(self.index)
    }

    /// Where this socket's ends are told ([`Core::next_end`]): it outlives
    /// the handle's close, for the ends of what the socket ran.
    pub const fn ends(&self) -> Ends<B> {
        Ends {
            index: self.index,
            serial: self.serial,
            brand: PhantomData,
        }
    }
}

/// Where one socket's ended commands are told, for as long as the socket
/// holds its place in the core: a socket opened again there later is
/// another, and this tells none of its ends.
#[derive(Debug, Eq, PartialEq)]
pub struct Ends<B> {
    index: RowIndex,
    serial: Serial,
    brand: Tag<B>,
}

impl<B> Clone for Ends<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for Ends<B> {}

/// A datagram accepted and not yet taken by the port, which only this can
/// evict. What the port took, an application's blocks and a socket's received
/// data are never here.
#[derive(Debug, Eq, PartialEq)]
pub struct Queued<B> {
    /// Its socket's place.
    socket: RowIndex,
    /// What its block counts toward, which need not be its socket's.
    pub group: Group<B>,
    /// When it was accepted.
    pub since: Instant,
    place: RowIndex,
    serial: Serial,
    brand: Tag<B>,
}

impl<B> Queued<B> {
    /// Its socket's flow.
    pub const fn flow(&self) -> Flow {
        Flow::socket(self.socket)
    }
}

/// A work that ended with its frame, which the port took.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Went<T, const CREDITS: usize> {
    pub work: WorkId,
    /// Its socket's.
    pub flow: Flow,
    pub whose: Whose<T, CREDITS>,
}

/// An end that a socket is told of ([`Core::next_end`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SocketEnd<T, const CREDITS: usize> {
    /// A work's, which the port did not take.
    Work {
        work: WorkId,
        whose: Whose<T, CREDITS>,
        outcome: Outcome,
    },
    /// The socket's close, behind the ends of all its works.
    Closed,
}

/// How a command ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The port accepted the datagram. This says nothing of delivery.
    Accepted,
    /// No neighbor answered for the datagram's next hop, or no link of the port reaches it.
    Unreachable,
    /// The socket closed before the port accepted it.
    Closed,
    /// The core's run ended before the port accepted it.
    Retired,
    /// The stack took it back before the port accepted it.
    Evicted(Eviction),
    /// This frame, or the neighbor request it waited for, fits no buffer of the port. It did
    /// not go out.
    Rejected,
    /// Its producer declined to fill it, or its source moved on before the
    /// port took it. It did not go out.
    Declined,
    /// The interface's address changed or went before the port took it: it
    /// was accepted for another address, and did not go out.
    Readdressed,
    /// It waited for its [`Age`](crate::Age) and no buffer of the port came for it. It did not go
    /// out.
    Expired,
}

/// Why accepted work was taken back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Eviction {
    /// Others wait for memory that this was holding.
    MemoryPressure,
}

/// Whether the data a declared work's tag names is still its producer's to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TagState {
    Current,
    /// Its place was taken by other data, or it was withdrawn.
    Stale,
}

/// What [`Core::evict`] did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a datagram that was gone gave no block back"]
pub enum Evicted {
    /// Its block is in the pool again.
    TakenBack,
    /// It ended or went before: nothing changed.
    NotQueued,
}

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

/// The largest text of a segment in a packet of `mtu` octets (RFC 9293, 3.7.1):
/// less the two headers, their options never counted.
fn text_within(mtu: u16) -> SegmentSize {
    const HEADERS: usize = IPV4_HEADER_LEN + tcp::HEADER_LEN;
    SegmentSize::nearest(Span::up_to(usize::from(mtu).saturating_sub(HEADERS)))
}

/// A datagram that was received.
#[derive(Debug)]
pub struct Datagram<'m, B, const SIZE: usize> {
    pub remote: Remote,
    pub block: Block<'m, B, SIZE>,
}

/// What a socket receives.
#[derive(Debug)]
pub enum Arrival<'m, B, const SIZE: usize> {
    Datagram(Datagram<'m, B, SIZE>),
    /// A datagram this socket sent did not arrive.
    Undelivered(Undelivered),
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

/// The most data that any datagram has: the longest packet (RFC 791, 3.1), less the two headers.
const LONGEST_DATA: usize = u16::MAX as usize - IPV4_HEADER_LEN - UDP_HEADER_LEN;

/// The octets of data in a datagram.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DatagramSize(u16);

impl DatagramSize {
    /// What a packet of 68 octets carries, the least a link takes. SOURCE: RFC
    /// 1191, 3: no estimate of a path below 68.
    pub const LEAST: Self = Self::within(68);

    /// `octets`, or `None` for more than any datagram has.
    #[must_use]
    pub const fn new(octets: usize) -> Option<Self> {
        match Length::<LONGEST_DATA>::new(octets) {
            Ok(octets) => Some(Self(octets.to_u16())),
            Err(_) => None,
        }
    }

    /// What a memory of `ROOM` octets holds. One that may hold more than a datagram has does not
    /// build.
    pub(crate) const fn of<const ROOM: usize>(octets: Length<ROOM>) -> Self {
        const {
            if ROOM > LONGEST_DATA {
                panic!("a datagram's data has as many octets as a packet has room for");
            }
        }
        Self(octets.to_u16())
    }

    /// The most in a packet of `mtu` octets: less the two headers.
    const fn within(mtu: u16) -> Self {
        Self(mtu.saturating_sub(28))
    }

    /// The octets.
    #[must_use]
    pub const fn octets(self) -> u16 {
        self.0
    }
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

/// Why a socket did not open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenRefused {
    /// Every socket is in use, until one closes.
    NoSocket,
    /// Another socket holds the port, until it closes.
    PortInUse,
    /// The receive loans' account refused the lending socket's credit.
    Loans(LoansRefused),
}

/// The socket ended. A final refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaleSocket;

/// Why a datagram was not accepted, before anything moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendRefusal {
    /// A final refusal.
    Stale,
    /// Every place of the socket runs a command, until one ends and its result is read.
    NoPlace,
    /// Longer than the interface's MTU. A final refusal.
    TooLong,
    /// No route leads there, or it is neither a host's address nor a broadcast
    /// of the interface: a group's, a loopback's, a network's number. A final
    /// refusal for this configuration.
    NoRoute,
    /// Every neighbor entry is asked for or holds a neighbor a datagram
    /// needs, until one answers, gives up or that datagram ends.
    NeighborsFull,
    /// The interface has no address, until one is leased: the address
    /// version ([`Core::address_version`]) moves then.
    NoAddress,
}

/// A datagram for a lending socket the core did not copy: its socket's
/// flow and where its data lies in the Ethernet payload of the frame, whose
/// buffer its holder lends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LendTo<B> {
    pub flow: Flow,
    pub lender: Lender<B>,
    pub remote: Remote,
    pub data: core::ops::Range<usize>,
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
    fn read(self) -> Result<&'f [u8], Damaged> {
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

/// How a socket takes what it receives.
#[derive(Debug)]
enum Mode<B> {
    /// Copied into blocks.
    Copy,
    /// Lent in the port's buffers, by this place in the account.
    Lend(Lender<B>),
    /// Nothing: it only sends.
    SendOnly,
}

/// Whether a socket is open, and what it has then. A socket being closed
/// keeps its slot, not its port.
#[derive(Debug)]
enum Opened<B> {
    Closed,
    Open {
        /// The bound port.
        port: u16,
        mode: Mode<B>,
    },
}

impl<B> Opened<B> {
    const fn port(&self) -> Option<u16> {
        match self {
            Self::Closed => None,
            Self::Open { port, .. } => Some(*port),
        }
    }
}

/// A refused datagram with its block.
#[derive(Debug)]
pub struct SendRefused<'m, B, const SIZE: usize> {
    pub reason: SendRefusal,
    pub block: Block<'m, B, SIZE>,
}

/// What the core dropped, for a sink that counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetEvent {
    /// A frame that is not what it claims.
    Malformed,
    /// An IPv4 or UDP checksum failed.
    Checksum,
    /// No socket holds the port.
    NoSocket,
    /// The socket's receive queue is full: a datagram was dropped, or a word
    /// that would have taken the place of one.
    ReceiveFull,
    /// No block for a received datagram.
    NoBlock,
    /// A socket's group is at its limit, so a received datagram was dropped.
    GroupLimit,
    /// A received datagram longer than a block.
    TooLong,
    /// A fragment, which this core does not reassemble.
    Fragment,
    /// A source address no host may have, RFC 1122, 3.2.1.3.
    BadSource,
    /// The replies owed are at their bound; the peer asks again.
    ReplyDropped,
    /// A datagram for a send-only socket's port, dropped before any block.
    SendOnly,
    /// A lending socket's datagram got no loan, for this reason: its buffer
    /// went back to the port.
    NotLent(NotLent),
    /// A lending socket's datagram the device had copied by pressure, not
    /// by its form: a lending socket takes no such copy.
    PressureCopy,
    /// A lending socket's lane had no room for a lent datagram: its buffer
    /// went back to the port.
    LentLaneFull,
    /// A server's DHCP message the client did not take.
    Dhcp(DhcpDrop),
    /// What the DHCP server tells of a client's message.
    Leasing(ServerEvent),
    /// A datagram from a server of names, to the port that a question went from, that is no answer to it.
    Name(NoAnswer),
    /// An ICMP message that got no reply.
    Icmp(IcmpDrop),
    /// A connection's text was not kept; its peer sends it again.
    TextLost(Dropped),
    /// A stranger's handshake was given up for want of room: its SYN, or an
    /// older one's record in its place.
    OpeningDropped,
}

/// End every datagram that waits for `address` as `outcome`, its block home.
fn end_waiting<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
>(
    sockets: &mut [Occupied<'m, Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>],
    address: Ipv4Address,
    outcome: Outcome,
    pool: &mut Pool<'m, B, SIZE>,
) {
    for socket in sockets {
        socket.places.end_through(address, outcome, pool);
    }
}

/// What data protects in the neighbor table: the neighbors of datagrams, of
/// echo replies and of connections.
struct DataNeeds<
    's,
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    X,
    N,
> {
    sockets: [&'s [Occupied<'m, Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>]; 2],
    /// The places of the socket that is written beside this, which is not among those.
    apart: Option<&'s Places<'m, B, SIZE, CREDITS, NEIGHBORS, T>>,
    echoes: &'s Echoes<'m, B, SIZE>,
    connections: &'s X,
    names: &'s N,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>
{
    /// Whether something goes through `address`, whose entry is `at`, now or later: a connection
    /// keeps its neighbor's entry for as long as it lasts.
    fn keeps(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        self.packets(at, address) || self.streams(address, |_| true)
    }

    /// Whether something waits to go through `address`, whose entry is `at`: a connection at rest
    /// asks for nobody.
    fn asks(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        self.packets(at, address) || self.streams(address, |works| works == Works::Now)
    }

    /// Of the datagrams each protects the entry that it goes through, so without one there is none.
    fn packets(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        let of_a_socket = at.is_some_and(|at| {
            let sockets = self.sockets.iter().copied().flatten();
            self.apart.is_some_and(|places| places.needs(at))
                || sockets.into_iter().any(|it| it.places.needs(at))
        });
        of_a_socket || self.echoes.needs(address) || self.names.needs(address) == Has::Something
    }

    fn streams(&self, address: Ipv4Address, counts: impl Fn(Works) -> bool) -> bool {
        (0..self.connections.places())
            .filter_map(|nth| self.connections.hop(self.connections.place(nth)?))
            .any(|(hop, works)| hop == address && counts(works))
    }
}

/// [`Core::data_may_resolve`], of what the core has.
fn may_resolve<
    'm,
    B,
    S: Serves,
    const NEIGHBORS: usize,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
>(
    address: &Address<S>,
    neighbors: &Neighbors<NEIGHBORS>,
    needs: &DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>,
    hop: Ipv4Address,
) -> bool {
    if address.client().is_none() || needs.keeps(neighbors.place_of(hop), hop) {
        return true;
    }
    neighbors.count(|at, address| needs.keeps(Some(at), address)) < NEIGHBORS.saturating_sub(1)
}

/// [`Core::resolve_for_data`], of what the core has.
fn resolve<
    'm,
    B,
    S: Serves,
    const NEIGHBORS: usize,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
>(
    address: &Address<S>,
    (neighbors, serial): (&mut Neighbors<NEIGHBORS>, &mut Serials),
    needs: &DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>,
    (now, hop): (Instant, Ipv4Address),
) -> Look<NEIGHBORS> {
    if !may_resolve(address, neighbors, needs, hop) {
        return Look::Full;
    }
    let dhcp = address.dhcp_hop();
    neighbors.resolve(now, hop, serial.next(), |at, address| {
        needs.keeps(Some(at), address) || dhcp == Some(address)
    })
}

/// The interface's address, and who holds it.
#[derive(Debug)]
enum Address<S> {
    /// Its owner's.
    Given(Ipv4),
    /// Its owner's, beside the server that leases others of its network.
    Serving(S),
    /// The DHCP client's, once it has a lease.
    Dhcp(Client),
}

impl<S: Serves> Address<S> {
    /// The limited broadcast address, or the network's own.
    fn is_broadcast(&self, address: Ipv4Address) -> bool {
        address == Ipv4Address::BROADCAST
            || self
                .ipv4()
                .is_some_and(|ipv4| ipv4.is_directed_broadcast(address))
    }

    /// The address in use.
    fn ipv4(&self) -> Option<Ipv4> {
        match self {
            Self::Given(ipv4) => Some(*ipv4),
            Self::Serving(server) => Some(*server.ipv4()),
            Self::Dhcp(client) => client.lease().map(|lease| lease.ipv4),
        }
    }

    const fn client(&self) -> Option<&Client> {
        match self {
            Self::Given(_) | Self::Serving(_) => None,
            Self::Dhcp(client) => Some(client),
        }
    }

    const fn client_mut(&mut self) -> Option<&mut Client> {
        match self {
            Self::Given(_) | Self::Serving(_) => None,
            Self::Dhcp(client) => Some(client),
        }
    }

    const fn server(&self) -> Option<&S> {
        match self {
            Self::Given(_) | Self::Dhcp(_) => None,
            Self::Serving(server) => Some(server),
        }
    }

    const fn server_mut(&mut self) -> Option<&mut S> {
        match self {
            Self::Given(_) | Self::Dhcp(_) => None,
            Self::Serving(server) => Some(server),
        }
    }

    /// The neighbor the DHCP client's owed unicast goes through.
    fn dhcp_hop(&self) -> Option<Ipv4Address> {
        let client = self.client()?;
        client.owed()?;
        match client.destination() {
            Destination::Broadcast => None,
            Destination::Server(server) => self.ipv4()?.next_hop(server),
        }
    }
}

/// How an interface's address is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressState {
    /// Given by its owner.
    Given(Ipv4),
    /// Leased by the DHCP client, which stands here.
    Dhcp(DhcpState),
}

/// What a socket's sends meet: the interface's address and how it is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Configuration {
    pub address: AddressState,
    /// Moves at every change of the address in use.
    pub version: u32,
    /// The port's link as the core last observed it: an application that
    /// waits for an address over an up link, or for that link's loss, reads
    /// both from one publication.
    pub link: LinkSnapshot,
}

impl Configuration {
    /// The address in use, if any.
    pub fn ipv4(&self) -> Option<Ipv4> {
        match self.address {
            AddressState::Given(ipv4) => Some(ipv4),
            AddressState::Dhcp(state) => state.lease().map(|lease| lease.ipv4),
        }
    }

    /// The lease that holds the address, with a DHCP client.
    pub fn lease(&self) -> Option<Lease> {
        match self.address {
            AddressState::Given(_) => None,
            AddressState::Dhcp(state) => state.lease().copied(),
        }
    }
}

/// A socket slot's openings: none yet, or the number of its last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Opening {
    Never,
    Last(Serial),
}

#[derive(Debug)]
struct Socket<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
> {
    /// Its last opening, kept after a close for its ends and its results.
    serial: Opening,
    opened: Opened<B>,
    dscp: Dscp,
    /// What its received data counts toward.
    group: Group<B>,
    /// Its commands' places, the close's among them: held from the
    /// socket's creation, so a close always has a place.
    places: Places<'m, B, SIZE, CREDITS, NEIGHBORS, T>,
    remembered: Remembered<NEIGHBORS>,
    received: heapless::Deque<Arrival<'m, B, SIZE>, RECEIVED>,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
> Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>
{
    const fn new() -> Self {
        Self {
            serial: Opening::Never,
            opened: Opened::Closed,
            dscp: BEST_EFFORT,
            group: Group::shared(),
            places: Places::new(),
            remembered: Remembered::nothing(),
            received: heapless::Deque::new(),
        }
    }

    /// The one that a core is made with is open. It is opened where it lies: a place filled with one of two whole sockets
    /// has the chosen one built on the stack.
    fn opens(
        &mut self,
        FirstSocket {
            serial,
            port,
            dscp,
            group,
        }: FirstSocket<B>,
    ) {
        self.serial = Opening::Last(serial);
        self.opened = Opened::Open {
            port,
            mode: Mode::Copy,
        };
        self.dscp = dscp;
        self.group = group;
    }

    /// As a new one's: nobody has it, and nothing of its last holder is in it.
    fn begins(&mut self) {
        self.serial = Opening::Never;
        self.opened = Opened::Closed;
        self.places.begins();
        self.remembered.forget();
        self.received.clear();
    }

    fn in_use(&self) -> bool {
        matches!(self.opened, Opened::Open { .. }) || !self.places.idle()
    }

    /// Lay `word` behind what waits. A word is a hint and a datagram is data, so
    /// it goes into an empty queue, or where another place stays free beside it;
    /// and one equal to a word that waits is not laid twice.
    fn tell(&mut self, word: Undelivered) -> Laid {
        if self
            .received
            .iter()
            .any(|waits| matches!(waits, Arrival::Undelivered(waits) if *waits == word))
        {
            return Laid::Waits;
        }
        let free = RECEIVED.saturating_sub(self.received.len());
        if free < 2 && !self.received.is_empty() {
            return Laid::NoRoom;
        }
        match self.received.push_back(Arrival::Undelivered(word)) {
            Ok(()) => Laid::Waits,
            Err(_) => Laid::NoRoom,
        }
    }
}

/// Whether a word lies where its reader finds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Laid {
    /// It does, or an equal one did before.
    Waits,
    /// It would have cost a datagram its place.
    NoRoom,
}

/// A free place of an open socket that a datagram may run in, and the neighbor it goes through.
struct Admitted<'s, 'm, B, const SIZE: usize, const CREDITS: usize, const NEIGHBORS: usize, T> {
    places: &'s mut Places<'m, B, SIZE, CREDITS, NEIGHBORS, T>,
    vacant: Vacant<CREDITS>,
    /// With its entry.
    hop: Option<(Ipv4Address, Index<NEIGHBORS>)>,
    serial: &'s mut Serials,
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, const NEIGHBORS: usize, T: Copy>
    Admitted<'_, 'm, B, SIZE, CREDITS, NEIGHBORS, T>
{
    /// Run what `run` makes in the place that was found free.
    fn start(
        self,
        run: impl FnOnce(Option<Ipv4Address>) -> Command<'m, B, SIZE, CREDITS, T>,
    ) -> WorkId {
        let Self {
            places,
            vacant,
            hop,
            serial,
        } = self;
        let serial = serial.next();
        let place = vacant.number().erased();
        let through = hop.map_or(By::Broadcast, |(_, at)| By::Neighbor(at));
        let hop = hop.map(|(hop, _)| hop);
        places.start(vacant, serial, run(hop), through);
        WorkId { serial, place }
    }
}

/// A reply owed to an asker.
#[derive(Clone, Copy, Debug)]
struct Reply {
    serial: Serial,
    hardware: IndividualAddress,
    address: Ipv4Address,
}

/// Where the sockets of a [`Core`] lie, its neighbors and the replies that it owes: each is made in its place and stays there,
/// so no core moves one, however many there are.
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct CoreRoom<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T = (),
> {
    sockets: [MaybeUninit<Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>; SOCKETS],
    neighbors: MaybeUninit<Neighbors<NEIGHBORS>>,
    replies: MaybeUninit<Replies<NEIGHBORS>>,
}

/// The replies owed, oldest first. Bounded by the table: an asker past it
/// asks again.
type Replies<const NEIGHBORS: usize> = heapless::Vec<Reply, NEIGHBORS>;

impl<
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
> CoreRoom<'_, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>
{
    /// With nobody in it.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            sockets: [const { MaybeUninit::uninit() }; SOCKETS],
            neighbors: MaybeUninit::uninit(),
            replies: MaybeUninit::uninit(),
        }
    }
}

impl<
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
> Default for CoreRoom<'_, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>
{
    fn default() -> Self {
        Self::uninit()
    }
}

/// The room of a core of these numbers, for its life.
pub(crate) type RoomOf<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
> = &'m mut CoreRoom<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>;

/// The owner of the network state.
#[derive(Debug)]
pub struct Core<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T = (),
    S = NoServer,
    X = NoTcp,
    N = NoNames,
> {
    station: Station,
    /// These three lie in their places of the [`CoreRoom`], which goes with this.
    neighbors: Occupied<'m, Neighbors<NEIGHBORS>>,
    replies: Occupied<'m, Replies<NEIGHBORS>>,
    sockets: [Occupied<'m, Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>; SOCKETS],
    /// Where the next look for a datagram starts, so sockets take turns: every
    /// end at publication, a commit or a reject, moves it past its socket.
    cursor: usize,
    identification: u16,
    /// How often a socket's datagrams were prepared.
    #[cfg(test)]
    prepares: usize,
    /// The counter of the brand's numbers.
    serial: Serials,
    /// Moves whenever a neighbor entry may have become free for a new send:
    /// see [`Self::neighbors_changed`].
    neighbor_changes: u32,
    address: Address<S>,
    /// Moves at every change of the address in use.
    version: u32,
    /// Moves at every change of [`Self::configuration`].
    configuration_changes: u32,
    echoes: Echoes<'m, B, SIZE>,
    /// Its connections, or nothing.
    tcp: X,
    /// The questions of its askers, or nothing.
    names: N,
    /// The port's link, as last observed.
    link: LinkSnapshot,
    brand: Tag<B>,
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
    N: Looks,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, NoTcp, N>
{
    /// The core of `brand` without connections: as [`Self::with_tcp`].
    pub fn new(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N>,
        interface: Interface<S>,
    ) -> Self {
        Self::with_tcp(room, brand, interface, NoTcp)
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
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N>
{
    const FITS: () = {
        if SOCKETS > 255 || CREDITS >= 255 || NEIGHBORS > 255 {
            panic!("sockets, places and neighbors are numbered in one octet");
        }
        if SIZE < ARP_FRAME {
            panic!("a block holds at least an ARP frame");
        }
    };

    /// The core of `brand`, whose connections are `tcp`'s. An interface whose
    /// address DHCP leases has none until a server grants one, and its client
    /// starts at the first link up.
    #[inline(always)]
    pub fn with_tcp(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N>,
        interface: Interface<S>,
        tcp: X,
    ) -> Self {
        Self::made(room, brand, interface, tcp, None)
    }

    /// [`Self::with_tcp`], with a socket that is open from here on.
    #[inline(always)]
    pub(crate) fn with_first(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N>,
        interface: Interface<S>,
        tcp: X,
        first: FirstSocket<B>,
    ) -> Self {
        const {
            if SOCKETS == 0 {
                panic!("a core that is made with a socket has a place for it");
            }
        };
        Self::made(room, brand, interface, tcp, Some(first))
    }

    #[inline(always)]
    fn made(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N>,
        interface: Interface<S>,
        tcp: X,
        first: Option<FirstSocket<B>>,
    ) -> Self {
        const { Self::FITS };
        let Interface {
            station,
            addressing,
        } = interface;
        let address = match addressing {
            Addressing::Static(ipv4) => Address::Given(ipv4),
            // As at `begins`: what the server owed before is not sent.
            Addressing::Serving(mut server) => {
                server.rest();
                Address::Serving(server)
            }
            Addressing::Dhcp { seed } => {
                Address::Dhcp(Client::new(station.hardware, station.mtu, seed))
            }
        };
        let mut first = first.into_iter();
        // What `begins` leaves, part for part, which a test holds. It is no call of it: a core that
        // was called once is built on the stack and moved into its place.
        Self {
            station,
            neighbors: Occupied::fill(&mut room.neighbors, const { Neighbors::new() }),
            replies: Occupied::fill(&mut room.replies, heapless::Vec::new()),
            sockets: room.sockets.each_mut().map(|place| {
                let mut socket = Occupied::fill(place, Socket::new());
                if let Some(first) = first.next() {
                    socket.opens(first);
                }
                socket
            }),
            cursor: 0,
            identification: 0,
            #[cfg(test)]
            prepares: 0,
            serial: brand.serial,
            neighbor_changes: 0,
            address,
            version: 0,
            configuration_changes: 0,
            echoes: Echoes::new(),
            tcp,
            names: brand.names,
            link: LinkSnapshot::DOWN,
            brand: brand.brand,
        }
    }

    /// All that [`Self::begins`] resets, to be compared: the numbers that go on are not in it.
    #[cfg(test)]
    pub(crate) fn begun(&self) -> impl core::fmt::Debug + '_
    where
        B: core::fmt::Debug,
        T: core::fmt::Debug,
    {
        (
            &self.sockets,
            (self.neighbors.entries(), &self.replies, &self.echoes),
            (self.cursor, self.link, &self.address),
        )
    }

    /// What every run begins from, the first and one behind an [end](Self::ends): nothing is
    /// open, asked for or known, the link is down, and an address that DHCP leases is asked for
    /// anew. What a DHCP server leased stays leased, and what it owed is not sent: its clients
    /// asked again since. The numbers go on, so an old handle names nothing here.
    pub fn begins(&mut self) {
        for socket in &mut self.sockets {
            socket.begins();
        }
        self.neighbors.forget();
        self.replies.clear();
        self.echoes.begins();
        self.cursor = 0;
        self.link = LinkSnapshot::DOWN;
        let leased = self.address.ipv4().is_some();
        match &mut self.address {
            Address::Given(_) => {}
            Address::Serving(server) => server.rest(),
            Address::Dhcp(client) => {
                client.begins();
                if leased {
                    self.version = self.version.wrapping_add(1);
                }
            }
        }
    }

    /// The interface's address now, how it is held, and its version.
    pub fn configuration(&self) -> Configuration {
        Configuration {
            address: match &self.address {
                Address::Given(ipv4) => AddressState::Given(*ipv4),
                Address::Serving(server) => AddressState::Given(*server.ipv4()),
                Address::Dhcp(client) => AddressState::Dhcp(client.state()),
            },
            version: self.version,
            link: self.link,
        }
    }

    /// A wrapping count that moves whenever [`Self::configuration`] may have
    /// changed: an address, a lease's times, the client's state, the link.
    pub const fn configuration_changes(&self) -> u32 {
        self.configuration_changes
    }

    /// A wrapping count that moves whenever the interface's address, prefix
    /// or gateway changes, or the address goes: work accepted under an
    /// earlier one ends [`Outcome::Readdressed`].
    pub const fn address_version(&self) -> u32 {
        self.version
    }

    fn configured(&mut self) {
        self.configuration_changes = self.configuration_changes.wrapping_add(1);
    }

    /// The address in use was `before`. Another now moves the version: every
    /// running datagram and echo reply ends [`Outcome::Readdressed`] with its
    /// block home, every neighbor and owed ARP reply is forgotten, as they
    /// were for the old network, and sockets stay open: they hold a port on
    /// the interface, not an address.
    fn readdressed(
        &mut self,
        before: Option<Ipv4>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        if self.address.ipv4() == before {
            return;
        }
        self.version = self.version.wrapping_add(1);
        for socket in &mut self.sockets {
            socket.places.end_all(Outcome::Readdressed, pool);
        }
        self.echoes.take_all(|owed| {
            pool.give(owed.block);
            report(events, || NetEvent::Icmp(IcmpDrop::Readdressed));
        });
        self.neighbors.forget();
        if let Some(ipv4) = self.address.ipv4() {
            self.tcp.readdressed(&ipv4, pool);
        }
        self.names.readdressed();
        self.replies.clear();
        self.neighbors_moved();
    }

    /// The port's link at `now`. A link that comes up anew, at another
    /// epoch, may be another network's: it starts the DHCP client's next
    /// exchange, and nobody is known to be where they were, the router
    /// neither, though its address may be the same there. What waits for a
    /// neighbor asks for it once more, and ends as ever if nobody answers.
    /// One that goes down stops the client's messages until it is up.
    ///
    /// It says whether a link of the port came or went, this one or a client's of an access point.
    pub fn link(&mut self, now: Instant, link: LinkSnapshot) -> LinkNews {
        let news = self.link_news(link);
        let was = core::mem::replace(&mut self.link, link);
        if (link.state, link.epoch) == (was.state, was.epoch) {
            return news;
        }
        if link.state == LinkState::Up {
            self.neighbors.on_another_link(now);
            self.replies.clear();
            self.neighbors_moved();
        }
        if let Some(client) = self.address.client_mut() {
            match link.state {
                LinkState::Up => client.link_up(now, link.epoch, &mut self.serial),
                LinkState::Down => client.link_down(),
            }
            // The message that it owed is gone with the link, and its server's neighbor is
            // asked for it no more.
            self.forget_unneeded();
        }
        self.configured();
        news
    }

    /// Whether `link` says of a link that came or went since [`Self::link`].
    pub(crate) fn link_news(&self, link: LinkSnapshot) -> LinkNews {
        if link == self.link {
            LinkNews::AsBefore
        } else {
            LinkNews::Changed
        }
    }

    /// The address a send may use at `now`: none past its lease's end, even
    /// before a tick has taken it away, RFC 2131, 4.4.5.
    fn usable(&self, now: Instant) -> Option<Ipv4> {
        self.address.ipv4().filter(|_| {
            !self
                .address
                .client()
                .is_some_and(|client| client.expired(now))
        })
    }

    /// The address a frame goes out from: 0 before the interface has one.
    fn source(&self) -> Ipv4Address {
        self.address
            .ipv4()
            .map_or(Ipv4Address::UNSPECIFIED, |ipv4| ipv4.address())
    }

    /// The limited broadcast address, or the network's own.
    fn is_broadcast(&self, address: Ipv4Address) -> bool {
        self.address.is_broadcast(address)
    }

    /// Whether data may protect `hop`'s neighbor entry: with a DHCP client,
    /// data and echo replies protect at most all entries but one, so a
    /// renewal always finds one, RFC 2131, 4.4.5's unicast. What counts is
    /// the protection a send acquires, not the entry's presence: an entry
    /// data protects already stays its own, cached or expired, and one that
    /// is merely cached costs a place like any other.
    fn data_may_resolve(&self, hop: Ipv4Address) -> bool {
        may_resolve(&self.address, &self.neighbors, &self.data_needs(), hop)
    }

    const fn data_needs(
        &self,
    ) -> DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N> {
        DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        }
    }

    /// The largest text of a segment that fits the interface.
    fn segment_size(&self) -> SegmentSize {
        text_within(self.station.mtu.octets())
    }

    /// Go on with the questions of names at `now`: one that waited for an address begins, and one whose server had its time
    /// is the next server's. Each asks for its neighbor as a datagram does.
    #[inline(always)]
    fn names_go_on(&mut self, now: Instant) {
        if N::PLACES == Has::Something {
            self.questions_go_on(now);
        }
    }

    /// See [`Self::names_go_on`]: apart from the turn's own path.
    #[inline(never)]
    fn questions_go_on(&mut self, now: Instant) {
        let ipv4 = self.usable(now);
        let sockets = &self.sockets;
        let mut around = Around {
            ipv4,
            leased: self.address.client().map(|client| {
                let lease = client.lease();
                lease.map_or(Servers::NONE, |lease| lease.dns)
            }),
            serials: &mut self.serial,
        };
        self.names.go_on(now, &mut around, |port| {
            sockets
                .iter()
                .any(|socket| socket.opened.port() == Some(port))
        });
        let mut owed = self.names.owed_after(None);
        while let Some(question) = owed {
            // A full table leaves it unasked for, and the next server's turn comes in its time.
            let _: Look<NEIGHBORS> = self.resolve_for_data(now, question.hop);
            owed = self.names.owed_after(Some(question.serial));
        }
    }

    /// Resolve `hop` for data, within the control reserve.
    fn resolve_for_data(&mut self, now: Instant, hop: Ipv4Address) -> Look<NEIGHBORS> {
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        let resolving = (&mut *self.neighbors, &mut self.serial);
        resolve(&self.address, resolving, &needs, (now, hop))
    }

    fn next_serial(&mut self) -> Serial {
        self.serial.next()
    }

    /// Open a socket on `port`, whose datagrams carry `dscp`.
    ///
    /// # Errors
    /// [`OpenRefused`]: every socket is in use, or the port is held.
    pub fn open(&mut self, port: u16, dscp: Dscp) -> Result<SocketId<B>, OpenRefused> {
        self.open_in(port, dscp, Group::shared())
    }

    /// Open a socket on `port`, whose received data counts toward `group`.
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open_in(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
    ) -> Result<SocketId<B>, OpenRefused> {
        self.open_socket(port, dscp, group, || Ok(Mode::Copy))
    }

    /// Open a socket on `port` that receives in the port's own buffers, with
    /// a credit of `credit` loans in `pool`'s account: each datagram in a
    /// lendable buffer is lent to it ([`Self::input_view`] says so) rather
    /// than copied, one the device copied for its form goes into a block of
    /// `group`, and one it copied by pressure is dropped. Its close takes the
    /// credit back; what it holds counts until it returns.
    ///
    /// # Errors
    /// [`OpenRefused`]; [`OpenRefused::Loans`] when the account refuses the
    /// credit. A refusal changes nothing.
    pub fn open_lending(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        credit: usize,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<SocketId<B>, OpenRefused> {
        self.open_socket(port, dscp, group, || {
            let lender = pool.loans().grant(credit).map_err(OpenRefused::Loans)?;
            Ok(Mode::Lend(lender))
        })
    }

    /// Open a send-only socket on `port`, whose work a local producer
    /// declares ([`Self::declare`]): a datagram for its port is dropped
    /// before any block is taken.
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open_local(&mut self, port: u16, dscp: Dscp) -> Result<SocketId<B>, OpenRefused> {
        self.open_socket(port, dscp, Group::shared(), || Ok(Mode::SendOnly))
    }

    fn open_socket(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        admit: impl FnOnce() -> Result<Mode<B>, OpenRefused>,
    ) -> Result<SocketId<B>, OpenRefused> {
        // The server takes what comes to its port before any socket.
        let served = self.address.server().is_some() && port == dhcp::SERVER_PORT;
        if served
            || self
                .sockets
                .iter()
                .any(|socket| socket.opened.port() == Some(port))
        {
            return Err(OpenRefused::PortInUse);
        }
        // A refusal below skips a serial, which only has to be new.
        let serial = self.next_serial();
        let index = Index::<SOCKETS>::every()
            .find(|index| !index.entry(&self.sockets).in_use())
            .ok_or(OpenRefused::NoSocket)?;
        // The last refusal: nothing is written before it.
        let mode = admit()?;
        let socket = index.slot(&mut self.sockets);
        socket.serial = Opening::Last(serial);
        socket.opened = Opened::Open { port, mode };
        socket.remembered.forget();
        socket.dscp = dscp;
        socket.group = group;
        Ok(SocketId {
            index: index.erased(),
            serial,
            brand: PhantomData,
        })
    }

    fn socket_mut(
        &mut self,
        index: RowIndex,
        serial: Serial,
    ) -> Option<&mut Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>> {
        Some(&mut **index.within().slot(&mut self.sockets))
            .filter(|socket| socket.serial == Opening::Last(serial))
    }

    /// Commit `block` as a datagram to `remote`. This is the acceptance
    /// point: a refusal returns the block and moved nothing, and after it
    /// the block is the core's until the datagram's end. That is told once, with `credit`: by the publication
    /// whose frame its port took, or by [`Self::next_end`].
    ///
    /// # Errors
    /// [`SendRefused`], with the block.
    pub fn send(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        block: Block<'m, B, SIZE>,
        credit: Index<CREDITS>,
    ) -> Result<WorkId, SendRefused<'m, B, SIZE>> {
        let length = DatagramSize::of(block.length());
        let waits = self.waits(now);
        match self.admit(now, socket, remote, length) {
            Ok(admitted) => Ok(admitted.start(|hop| {
                Command::Sending(Sending {
                    remote,
                    block,
                    waits,
                    hop,
                    credit,
                })
            })),
            Err(reason) => Err(SendRefused { reason, block }),
        }
    }

    /// Declare `length` octets to `remote` that a local producer fills when
    /// the port gives them room, its data named by the producer's `tag`. This
    /// is the acceptance point: it takes a command place as [`Self::send`]
    /// does, with the same refusals, and no block. A refusal moved nothing;
    /// after it the work has one outcome, given with its tag once: by
    /// [`Self::next_end`] or by the publication its port took. Its place is its one record.
    ///
    /// # Errors
    /// [`SendRefusal`].
    pub fn declare(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        length: DatagramSize,
        tag: T,
    ) -> Result<WorkId, SendRefusal> {
        let waits = self.waits(now);
        let admitted = self.admit(now, socket, remote, length)?;
        Ok(admitted.start(|hop| {
            Command::Declared(Declared {
                remote,
                length,
                waits,
                hop,
                tag,
            })
        }))
    }

    /// Admit a datagram of `length` octets on `socket` to `remote`: its free
    /// place and the neighbor it goes through, asked for if unknown.
    fn admit(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        length: DatagramSize,
    ) -> Result<Admitted<'_, 'm, B, SIZE, CREDITS, NEIGHBORS, T>, SendRefusal> {
        if length > DatagramSize::within(self.station.mtu.octets()) {
            return Err(SendRefusal::TooLong);
        }
        let usable = self.usable(now);
        // The socket is written beside the others, which are read, so it is looked for once.
        let (open, sockets) = socket.index.within().apart(&mut self.sockets);
        let Socket {
            serial: opening,
            opened,
            dscp,
            places,
            remembered,
            ..
        } = &mut **open;
        let Opened::Open { port, .. } = opened else {
            return Err(SendRefusal::Stale);
        };
        if *opening != Opening::Last(socket.serial) {
            return Err(SendRefusal::Stale);
        }
        let vacant = places.vacant().ok_or(SendRefusal::NoPlace)?;
        let ipv4 = usable.ok_or(SendRefusal::NoAddress)?;
        let needs = DataNeeds {
            sockets,
            apart: Some(&*places),
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        // What the last datagram to this remote prepared holds: its route
        // and its neighbor are this one's, and the neighbor is known, so a
        // resolve takes nothing. Only the data's share of the table is
        // asked again, the same as a resolve asks it, unless no DHCP client
        // keeps a reserve or this socket's own work already needs it.
        let hop = if let Some(prepared) = remembered.of(remote)
            && prepared.serves(remote, self.version, &self.neighbors, now)
        {
            let hop = prepared.hop.zip(prepared.through);
            let reserved = self.address.client().is_some()
                && hop.is_some_and(|(hop, at)| {
                    !places.needs(at) && !may_resolve(&self.address, &self.neighbors, &needs, hop)
                });
            if reserved {
                return Err(SendRefusal::NeighborsFull);
            }
            hop
        } else {
            let (hop, known) = if self.address.is_broadcast(remote.address) {
                (None, true)
            } else {
                let hop = ipv4.next_hop(remote.address).ok_or(SendRefusal::NoRoute)?;
                let resolving = (&mut *self.neighbors, &mut self.serial);
                match resolve(&self.address, resolving, &needs, (now, hop)) {
                    Look::Full => return Err(SendRefusal::NeighborsFull),
                    Look::Known(at) => (Some((hop, at)), true),
                    Look::Asking(at) | Look::Room(at) => (Some((hop, at)), false),
                }
            };
            if known {
                let through = Through {
                    remote,
                    version: self.version,
                    hop,
                    from: (self.station.hardware, ipv4.address(), *port),
                    services: dscp.field(),
                };
                if let Some(made) = through.prepare(now, &self.neighbors) {
                    remembered.keep(made);
                    #[cfg(test)]
                    {
                        self.prepares = self.prepares.wrapping_add(1);
                    }
                }
            }
            hop
        };
        Ok(Admitted {
            places,
            vacant,
            hop,
            serial: &mut self.serial,
        })
    }

    /// How often a socket's datagrams were prepared.
    #[cfg(test)]
    pub(crate) const fn prepares(&self) -> usize {
        self.prepares
    }

    /// Something that may have freed a neighbor entry for a new send.
    fn neighbors_moved(&mut self) {
        self.neighbor_changes = self.neighbor_changes.wrapping_add(1);
    }

    /// A wrapping count that moves whenever a neighbor entry may have become
    /// free for a new send: an ARP answer, an entry asked for again past its
    /// life, a resolution given up or refused, and every end of running work
    /// that held a neighbor (a commit, a reject, a decline, a withdrawal, a
    /// close, an eviction, `Unreachable`, an echo reply's end, a connection's
    /// end, an address change). A waiter for
    /// [`SendRefusal::NeighborsFull`] keeps the value it saw; reading it
    /// resets nothing.
    pub const fn neighbors_changed(&self) -> u32 {
        self.neighbor_changes
    }

    /// End [`Outcome::Declined`] every work declared on `socket` whose tag
    /// `state` says is stale, before any port saw it: its source moved on.
    /// How many ended.
    pub fn withdraw_declared(
        &mut self,
        socket: &SocketId<B>,
        mut state: impl FnMut(&T) -> TagState,
    ) -> usize {
        let Some(open) = self.socket_mut(socket.index, socket.serial) else {
            return 0;
        };
        let Swept { ended, protection } = open.places.each(|command| match command {
            Command::Declared(declared) if state(&declared.tag) == TagState::Stale => {
                Verdict::Ends(Outcome::Declined)
            }
            Command::Declared(_) | Command::Sending(_) => Verdict::Stays,
        });
        if protection == Protection::Ended {
            self.neighbors_moved();
        }
        if ended != 0 {
            self.forget_unneeded();
        }
        ended
    }

    fn forget_unneeded(&mut self) {
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        let dhcp = self.address.dhcp_hop();
        self.neighbors
            .forget_unneeded(|at, address| needs.keeps(Some(at), address) || dhcp == Some(address));
    }

    /// The next of `ends`' socket's works to end since this last told it, oldest
    /// end first, with what named it, and its close behind them: each end is told
    /// once, and its place frees. A work whose frame the port took is not among
    /// them: its end came with the publication ([`Went`]). A socket reopened in
    /// the same place is another, and the ends of an earlier one tell it
    /// nothing. `count` hears each end told ([`Count::told`]).
    pub fn next_end<C: Count + ?Sized>(
        &mut self,
        ends: &Ends<B>,
        count: &C,
    ) -> Option<SocketEnd<T, CREDITS>> {
        let end = self.socket_mut(ends.index, ends.serial)?.places.tell()?;
        counted(count, Count::told);
        Some(match end {
            ToldEnd::Work(place, serial, whose, outcome) => SocketEnd::Work {
                work: WorkId {
                    serial,
                    place: place.erased(),
                },
                whose,
                outcome,
            },
            ToldEnd::Closed => SocketEnd::Closed,
        })
    }

    /// Every datagram [`Self::evict`] can take back.
    pub fn queued(&self) -> impl Iterator<Item = Queued<B>> + '_ {
        let brand = self.brand;
        Index::<SOCKETS>::every()
            .zip(self.sockets.iter())
            .flat_map(move |(index, socket)| {
                socket.places.running().filter_map(move |(place, running)| {
                    let Command::Sending(sending) = &running.command else {
                        return None;
                    };
                    Some(Queued {
                        socket: index.erased(),
                        group: sending.block.group(),
                        since: sending.waits.since,
                        place: place.erased(),
                        serial: running.serial,
                        brand,
                    })
                })
            })
    }

    /// Take `queued` back: its block returns to `pool`, and its command ends
    /// [`Outcome::Evicted`].
    pub fn evict(
        &mut self,
        queued: Queued<B>,
        eviction: Eviction,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Evicted {
        let places = &mut queued.socket.within().slot(&mut self.sockets).places;
        let (at, serial) = (queued.place, queued.serial);
        let stored = |(_, running): (_, &Running<'_, _, SIZE, CREDITS, _>)| {
            matches!(running.command, Command::Sending(_))
        };
        if !places.of(at, serial).is_some_and(stored) {
            return Evicted::NotQueued;
        }
        if places.end(at, serial, Outcome::Evicted(eviction), pool) == Some(Protection::Ended) {
            self.neighbors_moved();
        }
        self.forget_unneeded();
        Evicted::TakenBack
    }

    /// The next arrival of `socket`: a datagram, whose block is the caller's and
    /// goes back to the pool by [`Pool::give`], or a word of one that it sent.
    ///
    /// # Errors
    /// [`StaleSocket`]: a final refusal.
    pub fn receive(
        &mut self,
        socket: &SocketId<B>,
    ) -> Result<Option<Arrival<'m, B, SIZE>>, StaleSocket> {
        let open = self
            .socket_mut(socket.index, socket.serial)
            .ok_or(StaleSocket)?;
        Ok(open.received.pop_front())
    }

    /// The next word for `socket`, which receives no datagrams: a local
    /// producer's. Another's datagram stays where it is.
    pub fn next_undelivered(&mut self, socket: &SocketId<B>) -> Option<Undelivered> {
        let received = &mut self.socket_mut(socket.index, socket.serial)?.received;
        let Some(Arrival::Undelivered(word)) = received.front() else {
            return None;
        };
        let word = *word;
        received.pop_front();
        Some(word)
    }

    /// Close `socket`, from a place held for this since its creation: a full
    /// command queue never stands in its way. Received datagrams go back to
    /// `pool` and waiting datagrams end `Closed`.
    ///
    /// # Errors
    /// [`StaleSocket`]: a final refusal.
    pub fn close(
        &mut self,
        socket: SocketId<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<(), StaleSocket> {
        let open = self
            .socket_mut(socket.index, socket.serial)
            .filter(|open| matches!(open.opened, Opened::Open { .. }))
            .ok_or(StaleSocket)?;
        let was = core::mem::replace(&mut open.opened, Opened::Closed);
        if let Opened::Open {
            mode: Mode::Lend(lender),
            ..
        } = was
        {
            pool.loans().revoke(lender);
        }
        while let Some(arrival) = open.received.pop_front() {
            if let Arrival::Datagram(datagram) = arrival {
                pool.give(datagram.block);
            }
        }
        let released = open.places.protects();
        open.places.end_all(Outcome::Closed, pool);
        open.places.close();
        if released {
            self.neighbors_moved();
        }
        self.forget_unneeded();
        Ok(())
    }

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
            Some((arrived.socket, arrived.remote, begins, data.len()))
        });
        let Some((socket, remote, begins, length)) = datagram else {
            pool.give(block);
            return;
        };
        let taken = self.receive_block(socket, remote, block, (begins, length), pool);
        if let Err((block, refused)) = taken {
            pool.give(block);
            report(events, || refused);
        }
    }

    /// Hand `block` to `socket`, the datagram's data `length` octets from `begins` on.
    fn receive_block(
        &mut self,
        socket: Index<SOCKETS>,
        remote: Remote,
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
            return None;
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
        let ours = self
            .address
            .ipv4()
            .is_some_and(|ipv4| ipv4.address() == destination)
            || self.is_broadcast(destination);
        // RFC 2131, 2 and 4.1: before its address, a client takes what a
        // server unicasts to the address it offers; the client's own checks
        // decide.
        let leasing = self.address.client().is_some() && packet.protocol() == IpProtocol::UDP;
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
        if self.is_broadcast(source) {
            report(events, || NetEvent::BadSource);
            return None;
        }
        let protocol = packet.protocol();
        let known = match protocol {
            IpProtocol::UDP | IpProtocol::ICMP => true,
            IpProtocol::TCP => self.tcp.places() != 0,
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
        let own = (self.address.client().is_some() && port == dhcp::CLIENT_PORT)
            || (self.address.server().is_some() && port == dhcp::SERVER_PORT);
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
                } if *bound == port && ours && !own => Some((index, mode)),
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
                data,
            });
        }
        let Ok(data) = data.read() else {
            report(events, || NetEvent::Checksum);
            return None;
        };
        if self.address.client().is_some() && port == dhcp::CLIENT_PORT {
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
        if port == dhcp::SERVER_PORT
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

    /// Advance to `now`: ask again for neighbors that expired under a waiting
    /// datagram, and end what waited for one that never answered. This comes
    /// first at every time [`Self::poll_deadline`] names, and before
    /// [`Self::demands`] at a later `now`: an address past its life is no work
    /// until this has asked for it again.
    ///
    /// The DHCP client's times come here too: a lease past its end goes, and
    /// the work that waited on its address ends [`Outcome::Readdressed`].
    pub fn tick(
        &mut self,
        now: Instant,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let due = self.address.client().and_then(Client::deadline);
        if due.is_some_and(|due| now >= due) {
            self.tick_dhcp(now, pool, events);
        }
        if let Some(server) = self.address.server_mut() {
            server.tick(now, &mut self.serial, |event| {
                report(events, || NetEvent::Leasing(event));
            });
        }
        let segment_size = self.segment_size();
        let ends = self.tcp.ends();
        self.tcp.tick(now, segment_size, pool);
        if self.tcp.ends() != ends {
            self.neighbors_moved();
            self.forget_unneeded();
        }
        let mut changes = self.neighbor_changes;
        let dhcp = self.address.dhcp_hop();
        // Most of the time nobody's time came, which one walk of the table says.
        let is_due = self.neighbors.is_due(now);
        // An expired neighbor some work still needs is asked again.
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        for at in Index::every().take_while(|_| is_due) {
            if let Some(address) = self.neighbors.expired(now, at)
                && (needs.asks(Some(at), address) || dhcp == Some(address))
            {
                self.neighbors.reask(now, at, address, self.serial.next());
                changes = changes.wrapping_add(1);
            }
        }
        // A renewal's neighbor that is neither known nor asked for is asked
        // for: the reserve keeps an entry for it. So is a connection's, whose
        // last question nobody answered: its own patience ends it, no
        // neighbor's.
        let streams = (0..self.tcp.places()).filter_map(|nth| {
            let place = needs.connections.place(nth)?;
            let (hop, works) = needs.connections.hop(place)?;
            (works == Works::Now).then_some(hop)
        });
        for hop in dhcp.into_iter().chain(streams) {
            if !self.neighbors.holds(hop) {
                let serial = self.serial.next();
                self.neighbors.ask(now, hop, serial, |at, address| {
                    needs.keeps(Some(at), address) || address == hop
                });
            }
        }
        let sockets = &mut self.sockets;
        let echoes = &mut self.echoes;
        let tcp = &mut self.tcp;
        let names = &mut self.names;
        let mut client = self.address.client_mut();
        if is_due {
            self.neighbors.tick(now, |address| {
                end_waiting(sockets, address, Outcome::Unreachable, pool);
                tcp.unreachable(address, pool);
                names.unreachable(now, address);
                echoes.take_through(address, |owed| {
                    pool.give(owed.block);
                    report(events, || NetEvent::Icmp(IcmpDrop::Unreachable));
                });
                // The server's neighbor never answered: the renewal never went,
                // so it counts as refused, and its next try comes at its time.
                if dhcp == Some(address)
                    && let Some(client) = client.as_deref_mut()
                    && let Some(owed) = client.owed()
                {
                    client.refused(now, owed);
                }
                changes = changes.wrapping_add(1);
            });
        }
        self.neighbor_changes = changes;
        self.names_go_on(now);
    }

    /// The DHCP client's part of [`Self::tick`], once a time of its own has come: rare, and
    /// apart from the turn's own path. Whatever else moves the client (a server's message, the
    /// link, what became of its own) settles what follows where it is heard.
    #[cold]
    #[inline(never)]
    fn tick_dhcp(
        &mut self,
        now: Instant,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let address = self.address.ipv4();
        let Some(client) = self.address.client_mut() else {
            return;
        };
        let before = client.state();
        client.tick(now, &mut self.serial);
        let moved = client.state() != before;
        if moved {
            self.configured();
        }
        self.readdressed(address, pool, events);
        self.forget_unneeded();
    }

    /// How long a work accepted at `now` may wait.
    const fn waits(&self, now: Instant) -> Waits {
        Waits {
            since: now,
            patience: self.station.age.get(),
        }
    }

    /// End what waited too long ([`Age`](crate::Age)) at `now`. `sleeps` says of a station for how
    /// long it may sleep before it takes a frame ([`FramePort::sleeps`]), and is asked of a work
    /// alone whose age is over.
    ///
    /// Rare, and apart from the turn's own path.
    ///
    /// [`FramePort::sleeps`]: oer_protocols_network_contracts_ethernet::FramePort::sleeps
    #[cold]
    #[inline(never)]
    pub(crate) fn expire(
        &mut self,
        now: Instant,
        sleeps: impl Fn(Eui48) -> Duration,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let age = self.station.age.get();
        let neighbors = &self.neighbors;
        // The age begins as a sleeper wakes: what was accepted right behind its last beacon would
        // else end with the beacon that tells it. A broadcast, and a neighbor that is not known,
        // wait for nobody who sleeps.
        let patience = |hop: Option<Ipv4Address>| {
            let known = hop.and_then(|hop| neighbors.find(now, hop));
            known.map_or(age, |found| {
                age.saturating_add(sleeps(found.hardware.get()))
            })
        };
        let mut ended = Protection::NoneHeld;
        for socket in &mut self.sockets {
            let swept = socket.places.each(|command| {
                let waits = command.waits();
                if waits.until() > now {
                    // Every work behind one that waits for nobody was accepted later.
                    return if waits.patience == age {
                        Verdict::Last
                    } else {
                        Verdict::Stays
                    };
                }
                let patience = patience(command.hop());
                if (Waits { patience, ..waits }).until() > now {
                    command.be_patient(patience);
                    return Verdict::Stays;
                }
                Verdict::Ends(Outcome::Expired)
            });
            if swept.ended != 0 {
                pool.take_home();
            }
            if swept.protection == Protection::Ended {
                ended = Protection::Ended;
            }
        }
        self.echoes.expire(
            now,
            |hop| patience(Some(hop)),
            |owed| {
                pool.give(owed.block);
                report(events, || NetEvent::Icmp(IcmpDrop::Expired));
            },
        );
        if ended == Protection::Ended {
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// When the first work's time is over, as far as it is known ([`Self::expire`]).
    ///
    /// A socket's works run in the order they were accepted, so the first of them that waits for
    /// nobody who sleeps is the first of those: the look ends there.
    pub(crate) fn oldest(&self) -> Option<Instant> {
        let age = self.station.age.get();
        let works = self.sockets.iter().filter_map(|socket| {
            let mut first = None;
            for (_, running) in socket.places.running() {
                let waits = running.command.waits();
                let until = waits.until();
                first = Some(first.map_or(until, |first: Instant| first.min(until)));
                if waits.patience == age {
                    break;
                }
            }
            first
        });
        works.chain(self.echoes.deadline()).min()
    }

    /// When [`Self::tick`] or [`Self::expire`] has work: a work's age, a request's time, the end of the life
    /// of a neighbor a datagram, a reply or a connection's segment needs, a
    /// DHCP time, or a connection's. Nothing else
    /// makes demand appear.
    pub fn poll_deadline(&self) -> Option<Instant> {
        let needs = self.data_needs();
        let dhcp = self.address.dhcp_hop();
        let neighbors = self
            .neighbors
            .deadline(|at, address| needs.asks(Some(at), address) || dhcp == Some(address));
        let client = self.address.client().and_then(Client::deadline);
        let server = self.address.server().and_then(|server| server.deadline());
        let tcp = self.tcp.deadline();
        let names = self.names.deadline();
        [neighbors, client, server, tcp, names, self.oldest()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Whether certainly no work is ready, as [`Self::demands`] would find
    /// none: no ARP reply, echo reply or DHCP message is owed, no socket's
    /// running chain has a head, and no neighbor entry owes a request. Those
    /// are every source the list takes its work from, each read in its own
    /// state; the walk of the running chains visits no place for it. The
    /// neighbor table comes last, a look at each of its `NEIGHBORS` entries.
    /// `false` says only that work may be ready.
    pub fn idle(&self) -> bool {
        self.control() == Has::Nothing && self.sockets.iter().all(|socket| !socket.places.runs())
    }

    /// Whether control work may be there: whose sources hold nothing has certainly none. A connection's
    /// acknowledgement is control and its text is not, so one that has something may have it.
    fn control(&self) -> Has {
        let none = self.replies.is_empty()
            && self.echoes.none()
            && self.names.owed_after(None).is_none()
            && self.address.client().and_then(Client::owed).is_none()
            && self
                .address
                .server()
                .is_none_or(|server| server.due_after(None).is_none())
            && self.tcp.any() == Has::Nothing
            && self.tcp.answer(0).is_none()
            && !self.neighbors.owes_request();
        if none { Has::Nothing } else { Has::Something }
    }

    /// Every piece of work ready now, with no frame built: control first,
    /// then datagrams from the socket whose turn it is. Publishing takes the
    /// first; a direct interface takes [`Self::poll_demand`]. `count`
    /// hears each running place the walk of the sockets' running chains
    /// visits ([`Count::walked`]), ready or not, on every pass a caller makes.
    pub fn demands<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> Demands<'s, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N> {
        Demands {
            core: self,
            now,
            count,
            // Asked once, and not source by source: a run of datagrams has none before each of its frames.
            at: match self.control() {
                Has::Something => DemandAt::Replies(0),
                Has::Nothing => DemandAt::DATAGRAMS,
            },
            whom: Whom::Anybody,
        }
    }

    /// [`Self::demands`] by a walk of every source whatever its notes say, each connection asked for its segment:
    /// the reference a test compares it with.
    #[cfg(test)]
    pub(crate) fn demands_chain<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> impl Iterator<Item = Demand<B>> + 's {
        let brand = self.brand;
        let replies = self.replies.iter().map(move |reply| Demand {
            peer: reply.hardware.get(),
            dscp: BEST_EFFORT,
            work: Work::Reply {
                serial: reply.serial,
            },
            brand,
        });
        let requests = self.neighbors.owed_requests().map(move |owed| Demand {
            peer: Eui48::BROADCAST,
            dscp: BEST_EFFORT,
            work: Work::Request {
                neighbor: owed.index.erased(),
                serial: owed.serial,
            },
            brand,
        });
        let dhcp = self
            .address
            .client()
            .and_then(|client| {
                let serial = client.owed()?;
                let peer = self.dhcp_peer(now, client)?;
                client.message(now, serial)?;
                Some((serial, peer))
            })
            .into_iter()
            .map(move |(serial, peer)| Demand {
                peer,
                dscp: BEST_EFFORT,
                work: Work::Dhcp { serial },
                brand,
            });
        let leasing = self
            .address
            .server()
            .into_iter()
            .flat_map(|server| {
                core::iter::successors(server.due_after(None), |due| {
                    server.due_after(Some(due.serial))
                })
            })
            .map(move |due| Demand {
                peer: leasing_peer(&due),
                dscp: BEST_EFFORT,
                work: Work::Leasing { serial: due.serial },
                brand,
            });
        let echoes = self.echoes.iter().filter_map(move |owed| {
            let found = self.neighbors.find(now, owed.hop)?;
            let peer = found.hardware.get();
            Some(Demand {
                peer,
                dscp: BEST_EFFORT,
                work: Work::Echo {
                    serial: owed.serial,
                    found: found.holds(),
                },
                brand,
            })
        });
        let questions = core::iter::successors(self.names.owed_after(None), |owed| {
            self.names.owed_after(Some(owed.serial))
        })
        .filter_map(move |owed| {
            let found = self.neighbors.find(now, owed.hop)?;
            Some(Demand {
                peer: found.hardware.get(),
                dscp: BEST_EFFORT,
                work: Work::Question {
                    serial: owed.serial,
                    found: found.holds(),
                },
                brand,
            })
        });
        let answers = (0..)
            .map_while(|nth| self.tcp.answer(nth))
            .map(move |(which, peer)| Demand {
                peer: peer.get(),
                dscp: BEST_EFFORT,
                work: Work::Segment { which, found: None },
                brand,
            });
        let connections = self.connections();
        let of = move |nth, carries| {
            self.tcp
                .place(nth)
                .and_then(|place| self.segment_demand(now, place, carries))
        };
        let acknowledgements = (0..connections).filter_map(move |nth| of(nth, Carries::Control));
        let flows = SOCKETS + connections;
        let datagrams = (0..flows)
            .map(move |offset| (self.cursor.wrapping_add(offset)) % flows)
            .flat_map(move |flow| {
                let text = flow
                    .checked_sub(SOCKETS)
                    .and_then(|nth| of(nth, Carries::Text));
                let socket = Index::<SOCKETS>::new(flow).ok();
                let of_the_socket = socket.into_iter().flat_map(move |index| {
                    let socket = index.entry(&self.sockets);
                    socket
                        .places
                        .running()
                        .filter_map(move |(number, running)| {
                            counted(count, Count::walked);
                            {
                                let through = socket.places.way(number.erased())?;
                                self.datagram_demand(now, index, socket, (number, through), running)
                            }
                        })
                });
                text.into_iter().chain(of_the_socket)
            });
        replies
            .chain(requests)
            .chain(dhcp)
            .chain(leasing)
            .chain(echoes)
            .chain(questions)
            .chain(answers)
            .chain(acknowledgements)
            .chain(datagrams)
    }

    /// Whether [`Self::demands`] lists what the walk of every source does, in its order.
    #[cfg(test)]
    pub(crate) fn walks_alike(&self, now: Instant) -> bool {
        let of = |demand: Demand<B>| (demand.ready(), demand.work);
        self.demands(now, &())
            .map(of)
            .eq(self.demands_chain(now, &()).map(of))
    }

    /// The station address the client's owed message goes to.
    fn dhcp_peer(&self, now: Instant, client: &Client) -> Option<Eui48> {
        match client.destination() {
            Destination::Broadcast => Some(Eui48::BROADCAST),
            Destination::Server(server) => {
                let hop = self.address.ipv4()?.next_hop(server)?;
                Some(self.neighbors.hardware(now, hop)?.get())
            }
        }
    }

    fn datagram_demand(
        &self,
        now: Instant,
        index: Index<SOCKETS>,
        socket: &Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>,
        (number, through): (Index<CREDITS>, By<NEIGHBORS>),
        running: &Running<'m, B, SIZE, CREDITS, T>,
    ) -> Option<Demand<B>> {
        let Running { serial, command } = running;
        let remote = command.remote();
        let found = match (through, socket.remembered.of(remote)) {
            (By::Broadcast, _) => None,
            // What its socket prepared still holds: no look at the table.
            (By::Neighbor(_), Some(prepared))
                if prepared.serves(remote, self.version, &self.neighbors, now) =>
            {
                prepared.found
            }
            (By::Neighbor(at), _) => {
                let found = self.neighbors.at(now, at)?;
                Some((found.holds(), found.hardware.get()))
            }
        };
        let peer = found.map_or(Eui48::BROADCAST, |(_, peer)| peer);
        Some(Demand {
            peer,
            dscp: socket.dscp,
            work: Work::Datagram {
                socket: index.erased(),
                place: number.erased(),
                serial: *serial,
                found: found.map(|(holds, _)| holds),
            },
            brand: self.brand,
        })
    }

    /// The work `work` of `socket` among [`Self::demands`]; `None`: it is not ready, or no more.
    pub(crate) fn demand_of(
        &self,
        now: Instant,
        socket: &SocketId<B>,
        work: WorkId,
    ) -> Option<Demand<B>> {
        let index: Index<SOCKETS> = socket.index.within();
        let of = index.entry(&self.sockets);
        let (number, running) = of.places.of(work.place, work.serial)?;
        let through = of.places.way(work.place)?;
        self.datagram_demand(now, index, of, (number, through), running)
    }

    /// The writes of its neighbors until now.
    pub(crate) fn neighbor_writes(&self) -> NeighborWrites {
        self.neighbors.writes()
    }

    /// How many places the connections have.
    fn connections(&self) -> usize {
        self.tcp.places()
    }

    /// What the connection at `place` would send, if it carries `carries`,
    /// its neighbor is known and our address is its own.
    fn segment_demand(&self, now: Instant, place: RowIndex, carries: Carries) -> Option<Demand<B>> {
        let due = self.tcp.due(place, carries)?;
        if self.usable(now)?.address() != due.local {
            return None;
        }
        let found = self.neighbors.find(now, due.hop)?;
        Some(Demand {
            peer: found.hardware.get(),
            dscp: due.dscp,
            work: Work::Segment {
                which: due.which,
                found: Some(found.holds()),
            },
            brand: self.brand,
        })
    }

    /// Write the frame of `grant` into `slot`; `None` if the work is no longer that one.
    ///
    /// # Errors
    /// [`FillFailed`]: the slot holds no frame, and the work is as it was.
    #[inline(never)]
    pub(crate) fn write_frame(
        &self,
        now: Instant,
        grant: &Grant<B>,
        slot: &mut Slot<'_>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
    ) -> Option<Result<Filled, FillFailed>> {
        if let Work::Datagram {
            socket,
            place,
            serial,
            found,
        } = &grant.0.work
        {
            let (at, to) = ((*socket, *place, *serial), (grant.0.peer, found.as_ref()));
            return self.write_datagram(now, at, to, slot, produce);
        }
        if let Work::Segment { which, found } = &grant.0.work {
            return self.write_segment(now, *which, (grant.0.peer, found.as_ref()), slot);
        }
        let frame = self.frame(now, grant)?;
        let length = frame.length();
        let written = frame.write(slot);
        Some(written.and_then(|()| slot.filled(length).ok_or(FillFailed::SlotTooShort)))
    }

    /// How many frames the source of `grant`'s work has, that one among them: the commands that run in
    /// its socket, the segments that its connection could send. The other sources are not counted, nor
    /// is it looked whom each goes to: it is a hint ([`More`](oer_protocols_network_contracts_ethernet::More)).
    pub(crate) fn source_of(&self, grant: &Grant<B>) -> u8 {
        match grant.0.work {
            Work::Datagram { socket, .. } => {
                let runs = socket
                    .within::<SOCKETS>()
                    .entry(&self.sockets)
                    .places
                    .count_running();
                u8::try_from(runs).unwrap_or(u8::MAX)
            }
            Work::Segment { which, .. } => self.tcp.segments(which),
            Work::Reply { .. }
            | Work::Request { .. }
            | Work::Dhcp { .. }
            | Work::Leasing { .. }
            | Work::Echo { .. }
            | Work::Question { .. } => 1,
        }
    }

    /// [`Self::source_of`] for a buffer that reaches the one station that `grant` goes to, or groups alone: of a socket's
    /// commands those through the same neighbor's entry, or the broadcasts. And whether all that the source has goes there.
    pub(crate) fn waits_as(&self, grant: &Grant<B>) -> (u8, Alike) {
        let Some((socket, place)) = grant.datagram() else {
            return (self.source_of(grant), Alike::All);
        };
        let places = &socket.within::<SOCKETS>().entry(&self.sockets).places;
        let runs = places.count_running();
        // One that ended between two of them is counted in both.
        let waits = places.waits(place).min(runs);
        let alike = if waits == runs {
            Alike::All
        } else {
            Alike::Some
        };
        (u8::try_from(waits).unwrap_or(u8::MAX), alike)
    }

    /// Whether `flow`'s socket has nothing that runs, so that what comes to it next may be for anybody.
    pub(crate) fn rests(&self, flow: Flow) -> Alike {
        let socket = self.sockets.iter().zip(Index::<SOCKETS>::every());
        let runs = socket
            .filter(|(_, at)| Flow::socket(at.erased()) == flow)
            .any(|(socket, _)| socket.places.runs());
        if runs { Alike::Some } else { Alike::All }
    }

    /// The neighbor's entry that `grant`'s datagram goes through, if it is one.
    pub(crate) fn way(&self, grant: &Grant<B>) -> Option<Index<NEIGHBORS>> {
        let (socket, place) = grant.datagram()?;
        let socket = socket.within::<SOCKETS>().entry(&self.sockets);
        match socket.places.way(place)? {
            By::Neighbor(at) => Some(at),
            By::Broadcast => None,
        }
    }

    /// Leave in `next` the first of [`Self::demands`] that `goes`, or nothing: of a socket's datagrams those alone are
    /// walked that a buffer that `reaches` one station may take, `near` by, the neighbor's entry that the last went
    /// through. It is written where it stays: a grant is the longest of what goes round here. The walk has a frame of its
    /// own, which whoever writes a frame beside it does not carry.
    #[inline(never)]
    pub(crate) fn first<C: Count + ?Sized>(
        &self,
        now: Instant,
        (reaches, near): (Reaches, Option<Index<NEIGHBORS>>),
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
        next: &mut Option<Grant<B>>,
    ) {
        // That says too that no connection has anything.
        if self.control() == Has::Nothing
            && self.first_datagram(now, (reaches, near), &goes, count, next) == Walked::Whole
        {
            return;
        }
        let mut walk = self.demands(now, count);
        if let Reaches::Station(station) = reaches {
            walk.only_to(station, near);
        }
        loop {
            walk.step(next);
            if next.as_ref().is_none_or(|next| goes(next.demand())) {
                return;
            }
        }
    }

    /// [`Self::first`] where nothing but datagrams can be ready: no source is asked that has nothing. Without an entry `near`
    /// by which a buffer's one station is known, or with nothing of its there, it is no whole walk: another entry may be
    /// that station's.
    fn first_datagram<C: Count + ?Sized>(
        &self,
        now: Instant,
        (reaches, near): (Reaches, Option<Index<NEIGHBORS>>),
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
        next: &mut Option<Grant<B>>,
    ) -> Walked {
        let through = match reaches {
            Reaches::Everyone => None,
            // The broadcasts.
            Reaches::Groups => Some(By::Broadcast),
            Reaches::Station(station) => {
                let is_its = |at: &Index<NEIGHBORS>| {
                    let found = self.neighbors.at(now, *at);
                    found.is_some_and(|found| found.hardware.get() == station)
                };
                let Some(at) = near.filter(is_its) else {
                    return Walked::InPart;
                };
                Some(By::Neighbor(at))
            }
        };
        // The cursor's turn among the sockets; one that stands at a connection is at the first of them.
        let flows = SOCKETS.saturating_add(self.connections());
        let turn = self.cursor.checked_rem(flows).unwrap_or(0);
        let first = Index::<SOCKETS>::new(turn).unwrap_or(Index::FIRST);
        let mut index = first;
        loop {
            let socket = index.entry(&self.sockets);
            let mut at = None;
            loop {
                let here = match through {
                    Some(through) => socket.places.through(through, at),
                    None => socket.places.running_at(at),
                };
                let Some((place, running, behind)) = here else {
                    break;
                };
                counted(count, Count::walked);
                if let Some(demand) = self.datagram_demand(now, index, socket, place, running)
                    && goes(&demand)
                {
                    *next = Some(Grant(demand));
                    return Walked::Whole;
                }
                if behind.is_none() {
                    break;
                }
                at = behind;
            }
            index = index.next().unwrap_or(Index::FIRST);
            if index == first {
                break;
            }
        }
        if let Some(By::Neighbor(_)) = through {
            return Walked::InPart;
        }
        *next = None;
        Walked::Whole
    }

    /// The next ready work, and the next socket's turn. A direct interface
    /// grants this at once; a port without a buffer leaves it ready.
    pub fn poll_demand(&self, now: Instant) -> Option<Demand<B>> {
        self.demands(now, &()).next()
    }

    /// The granted work as a frame, while it still is that work: another
    /// neighbor address, a later reply or a retired command is `None`. Only
    /// [`NetworkOwner`](crate::NetworkOwner) reaches this, so the port's
    /// answer is always committed.
    pub(crate) fn frame(&self, now: Instant, grant: &Grant<B>) -> Option<Frame<'_, S::Reply<'_>>> {
        match grant.0.work {
            Work::Reply { serial } => {
                let reply = self.replies.iter().find(|reply| reply.serial == serial)?;
                self.arp_frame(
                    Operation::Reply,
                    reply.hardware.get(),
                    reply.hardware.get(),
                    reply.address,
                )
            }
            Work::Request { neighbor, serial } => {
                let owed = self
                    .neighbors
                    .owed_request_from(neighbor.within())
                    .filter(|owed| owed.serial == serial)?;
                self.arp_frame(
                    Operation::Request,
                    Eui48::BROADCAST,
                    Eui48::ZERO,
                    owed.address,
                )
            }
            // They are written from their places.
            Work::Datagram { .. } | Work::Segment { .. } => None,
            Work::Dhcp { serial } => self.dhcp_frame(now, serial, grant.0.peer),
            Work::Leasing { serial } => self.leasing_frame(serial),
            Work::Echo { serial, found } => self.echo_frame(now, serial, grant.0.peer, &found),
            Work::Question { serial, found } => {
                self.question_frame(now, serial, grant.0.peer, &found)
            }
        }
    }

    /// Write the segment `which` names for `peer` from where it lies, while its connection would still send that one, its
    /// neighbor is still there, and our address is its own: the headers and the text each once, in their places.
    fn write_segment(
        &self,
        now: Instant,
        which: Which,
        (peer, found): (Eui48, Option<&Holds>),
        slot: &mut Slot<'_>,
    ) -> Option<Result<Filled, FillFailed>> {
        let Some((head, rest)) = slot.octets().split_first_chunk_mut::<IP_HEADERS>() else {
            return Some(Err(FillFailed::SlotTooShort));
        };
        let may = |goes: &Goes| {
            let reaches = goes.through.is_none_or(|(through, _)| {
                self.next_hop(now, Some(through), found, peer) == Some(peer)
            });
            reaches
                && self
                    .usable(now)
                    .is_some_and(|ipv4| ipv4.address() == goes.pair.local)
        };
        let (goes, length) = match self
            .tcp
            .write_segment(which, self.segment_size(), rest, may)?
        {
            Ok(written) => written,
            Err(SegmentShort) => return Some(Err(FillFailed::SlotTooShort)),
        };
        self.ip_headers(
            peer,
            (goes.pair.local, goes.pair.remote.address),
            (
                IpProtocol::TCP,
                goes.through.map_or(BEST_EFFORT, |(_, dscp)| dscp),
            ),
            length.get(),
            &mut Writer::new(head),
        )?;
        let length = IP_HEADERS.saturating_add(length.get());
        Some(slot.filled(length).ok_or(FillFailed::SlotTooShort))
    }

    /// Ethernet and IPv4 headers to `peer`, between two addresses, of a
    /// protocol and a priority, carrying `length` octets.
    fn ip_headers(
        &self,
        peer: Eui48,
        (source, destination): (Ipv4Address, Ipv4Address),
        (protocol, dscp): (IpProtocol, Dscp),
        length: usize,
        writer: &mut Writer<'_>,
    ) -> Option<()> {
        EthernetHeader {
            destination: peer,
            source: self.station.hardware,
            ether_type: EtherType::IPV4,
        }
        .write(writer)
        .ok()?;
        writer
            .write(
                &Ipv4Fields {
                    services: dscp.field(),
                    total_length: u16::try_from(IPV4_HEADER_LEN.saturating_add(length)).ok()?,
                    identification: self.identification,
                    time_to_live: TIME_TO_LIVE,
                    protocol,
                    source,
                    destination,
                }
                .to_bytes(),
            )
            .ok()
    }

    #[cold]
    #[inline(never)]
    fn dhcp_frame(
        &self,
        now: Instant,
        serial: Serial,
        peer: Eui48,
    ) -> Option<Frame<'_, S::Reply<'_>>> {
        let client = self.address.client()?;
        if self.dhcp_peer(now, client)? != peer {
            return None;
        }
        let message = client.message(now, serial)?;
        let headers = UdpHeaders::new(
            &EthernetHeader {
                destination: peer,
                source: self.station.hardware,
                ether_type: EtherType::IPV4,
            },
            &Ipv4Fields {
                services: BEST_EFFORT.field(),
                total_length: 0,
                identification: self.identification,
                time_to_live: TIME_TO_LIVE,
                protocol: IpProtocol::UDP,
                source: message.source,
                destination: message.destination,
            },
            Ports {
                source: dhcp::CLIENT_PORT,
                destination: dhcp::SERVER_PORT,
            },
            DatagramSize::of(message.length()),
        );
        Some(Frame::Dhcp { headers, message })
    }

    /// What the server owes under `serial`. What it says and where it goes were
    /// settled when it was owed, so its grant cannot name another station.
    #[cold]
    #[inline(never)]
    fn leasing_frame(&self, serial: Serial) -> Option<Frame<'_, S::Reply<'_>>> {
        let server = self.address.server()?;
        if let Some(address) = server.asks(serial) {
            return self.arp_frame(Operation::Request, Eui48::BROADCAST, Eui48::ZERO, address);
        }
        let reply = server.reply(serial)?;
        let way = reply.route();
        let headers = UdpHeaders::new(
            &EthernetHeader {
                destination: way.peer,
                source: self.station.hardware,
                ether_type: EtherType::IPV4,
            },
            &Ipv4Fields {
                services: BEST_EFFORT.field(),
                total_length: 0,
                identification: self.identification,
                time_to_live: TIME_TO_LIVE,
                protocol: IpProtocol::UDP,
                source: reply.source(),
                destination: way.destination,
            },
            Ports {
                source: dhcp::SERVER_PORT,
                destination: dhcp::CLIENT_PORT,
            },
            DatagramSize::of(reply.length()),
        );
        Some(Frame::Leasing { headers, reply })
    }

    #[cold]
    #[inline(never)]
    fn echo_frame(
        &self,
        now: Instant,
        serial: Serial,
        peer: Eui48,
        found: &Holds,
    ) -> Option<Frame<'_, S::Reply<'_>>> {
        let owed = self.echoes.get(serial)?;
        if self.next_hop(now, Some(owed.hop), Some(found), peer)? != peer {
            return None;
        }
        let request = Echo::parse(owed.block.octets()).ok()?;
        let mut headers = [0; IP_HEADERS];
        self.ip_headers(
            peer,
            (self.usable(now)?.address(), owed.to),
            (IpProtocol::ICMP, BEST_EFFORT),
            owed.block.octets().len(),
            &mut Writer::new(&mut headers),
        )?;
        Some(Frame::Echo {
            headers,
            reply: request.header(icmp::MessageType::EchoReply),
            data: request.data,
        })
    }

    #[cold]
    #[inline(never)]
    fn question_frame(
        &self,
        now: Instant,
        serial: Serial,
        peer: Eui48,
        found: &Holds,
    ) -> Option<Frame<'_, S::Reply<'_>>> {
        let goes = self.names.goes(serial)?;
        if self.next_hop(now, Some(goes.hop), Some(found), peer)? != peer {
            return None;
        }
        let headers = UdpHeaders::new(
            &EthernetHeader {
                destination: peer,
                source: self.station.hardware,
                ether_type: EtherType::IPV4,
            },
            &Ipv4Fields {
                services: BEST_EFFORT.field(),
                total_length: 0,
                identification: self.identification,
                time_to_live: TIME_TO_LIVE,
                protocol: IpProtocol::UDP,
                source: self.usable(now)?.address(),
                destination: goes.server,
            },
            goes.ports,
            DatagramSize::of(goes.question.length()),
        );
        Some(Frame::Question {
            headers,
            question: goes.question,
        })
    }

    #[cold]
    #[inline(never)]
    fn arp_frame(
        &self,
        operation: Operation,
        destination: Eui48,
        target_hardware: Eui48,
        target_protocol: Ipv4Address,
    ) -> Option<Frame<'_, S::Reply<'_>>> {
        let mut frame = [0; ARP_FRAME];
        let (head, rest) = frame.split_at_mut_checked(ethernet::HEADER_LEN)?;
        EthernetHeader {
            destination,
            source: self.station.hardware,
            ether_type: EtherType::ARP,
        }
        .write(&mut Writer::new(head))
        .ok()?;
        Arp {
            operation,
            sender_hardware: self.station.hardware,
            sender_protocol: self.source(),
            target_hardware,
            target_protocol,
        }
        .write(rest)
        .ok()?;
        Some(Frame::Arp(frame))
    }

    /// The station address of `hop`, none for a broadcast: what the demand
    /// `found` while that holds, else a new look at the table.
    fn next_hop(
        &self,
        now: Instant,
        hop: Option<Ipv4Address>,
        found: Option<&Holds>,
        peer: Eui48,
    ) -> Option<Eui48> {
        let Some(hop) = hop else {
            return Some(Eui48::BROADCAST);
        };
        match found {
            // What was found holds: it found `peer`.
            Some(found) if self.neighbors.holds_still(found, now) => Some(peer),
            _ => Some(self.neighbors.hardware(now, hop)?.get()),
        }
    }

    /// Write the frame of `serial`'s datagram from where it lies: the headers from what its socket prepared, and
    /// its data behind them, each octet once. A stored datagram's data is copied and summed in one pass. A
    /// declared work's is `produce`'s to write in place, through a [`Payload`] that sums it as it is written; it
    /// is called for no other. A producer that leaves part of its data unwritten declines
    /// ([`Declined::Unwritable`]): no octet an earlier use of the slot left goes out. The UDP checksum goes last.
    fn write_datagram(
        &self,
        now: Instant,
        (socket, place, serial): (RowIndex, RowIndex, Serial),
        (peer, found): (Eui48, Option<&Holds>),
        room: &mut Slot<'_>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
    ) -> Option<Result<Filled, FillFailed>> {
        // No frame leaves from an address past its lease's end.
        let source = self.usable(now)?.address();
        let open = socket.within().entry(&self.sockets);
        // A socket being closed has no port: its running work sends nothing.
        open.opened.port()?;
        let (_, Running { command, .. }) = open.places.of(place, serial)?;
        let (remote, hop) = (command.remote(), command.hop());
        let (length, data) = match command {
            Command::Sending(sending) => (
                DatagramSize::of(sending.block.length()),
                Data::Stored(sending.block.octets()),
            ),
            Command::Declared(declared) => (declared.length, Data::Produced(declared.tag)),
        };
        let own;
        let template = match open.remembered.of(remote) {
            // Prepared for this remote, and it holds: its headers.
            Some(prepared) if prepared.serves(remote, self.version, &self.neighbors, now) => {
                let next_hop = prepared
                    .found
                    .map_or(Eui48::BROADCAST, |(_, hardware)| hardware);
                if next_hop != peer {
                    return None;
                }
                &prepared.template
            }
            _ => {
                own = self.datagram_template(now, open, (remote, hop), source, (peer, found))?;
                &own
            }
        };
        let written = open_headers(room.octets(), template, length, self.identification).and_then(
            |(head, rest, sum)| {
                let sum = match data {
                    Data::Stored(octets) => sum
                        .copied(octets, rest)
                        .map_err(|_| FillFailed::SlotTooShort)?,
                    Data::Produced(tag) => {
                        let data = rest
                            .get_mut(..usize::from(length.octets()))
                            .ok_or(FillFailed::SlotTooShort)?;
                        let mut payload = Payload::new(data, sum);
                        produce(WorkId { serial, place }, tag, &mut payload)
                            .map_err(FillFailed::Declined)?;
                        payload
                            .finish()
                            .ok_or(FillFailed::Declined(Declined::Unwritable))?
                    }
                };
                UdpFrameTemplate::close(head, sum);
                Ok(())
            },
        );
        let length = HEADERS.saturating_add(usize::from(length.octets()));
        Some(written.and_then(|()| room.filled(length).ok_or(FillFailed::SlotTooShort)))
    }

    /// The headers' template of a datagram of `open`'s to
    /// `remote` through `hop`, from `source`, for a frame to `peer`: none
    /// when the neighbor's station address is not `peer` now.
    #[cold]
    #[inline(never)]
    fn datagram_template(
        &self,
        now: Instant,
        open: &Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>,
        (remote, hop): (Remote, Option<Ipv4Address>),
        source: Ipv4Address,
        (peer, found): (Eui48, Option<&Holds>),
    ) -> Option<UdpFrameTemplate> {
        let source_port = open.opened.port()?;
        let next_hop = self.next_hop(now, hop, found, peer)?;
        if next_hop != peer {
            return None;
        }
        Some(UdpFrameTemplate::new(
            &EthernetHeader {
                destination: next_hop,
                source: self.station.hardware,
                ether_type: EtherType::IPV4,
            },
            &Ipv4Fields {
                services: open.dscp.field(),
                total_length: 0,
                identification: self.identification,
                time_to_live: TIME_TO_LIVE,
                protocol: IpProtocol::UDP,
                source,
                destination: remote.address,
            },
            Ports {
                source: source_port,
                destination: remote.port,
            },
        ))
    }

    /// `grant`'s frame cannot go, since it fits no buffer or no link reaches its station:
    /// its work ends, a datagram as `outcome`, and nothing offers it again. As a commit, this end moves
    /// the next socket's turn past a datagram's socket.
    pub(crate) fn reject(
        &mut self,
        now: Instant,
        grant: &Grant<B>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) {
        match grant.0.work {
            Work::Reply { serial } => {
                self.replies.retain(|reply| reply.serial != serial);
            }
            // No request left: what waits for this neighbor has its answer, and
            // nothing was accepted to wait for.
            Work::Request { neighbor, serial } => {
                if let Some(address) = self.neighbors.request_refused(neighbor, serial) {
                    end_waiting(&mut self.sockets, address, outcome, pool);
                    self.echoes
                        .take_through(address, |owed| pool.give(owed.block));
                    self.tcp.unreachable(address, pool);
                    self.names.unreachable(now, address);
                    if self.address.dhcp_hop() == Some(address)
                        && let Some(client) = self.address.client_mut()
                        && let Some(owed) = client.owed()
                    {
                        client.refused(now, owed);
                    }
                    self.neighbors_moved();
                }
            }
            Work::Datagram { .. } => self.end_published(grant, outcome, pool),
            Work::Dhcp { serial, .. } => {
                if let Some(client) = self.address.client_mut() {
                    client.refused(now, serial);
                }
                self.forget_unneeded();
            }
            Work::Leasing { serial } => {
                if let Some(server) = self.address.server_mut() {
                    server.refused(serial);
                }
            }
            Work::Echo { serial, .. } => self.end_echo(serial, pool),
            Work::Question { serial, .. } => {
                self.names.refused(now, serial);
                self.names_go_on(now);
            }
            Work::Segment { which, .. } => {
                self.turn_past(which);
                self.tcp.refused(now, which);
            }
        }
    }

    /// The turn after a connection's segment is the next one's.
    fn turn_past(&mut self, which: Which) {
        if let Which::Of { place, .. } = which {
            self.cursor = SOCKETS
                .saturating_add(self.tcp.before(place))
                .wrapping_add(1);
        }
    }

    /// The echo reply of `serial` ends at its publication, taken or refused
    /// for good: its block goes home, and the neighbor it protected may serve
    /// a new send, which [`Self::neighbors_changed`] tells.
    #[cold]
    #[inline(never)]
    fn end_echo(&mut self, serial: Serial, pool: &mut Pool<'m, B, SIZE>) {
        if let Some(owed) = self.echoes.take(serial) {
            pool.give(owed.block);
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// The port took the client's message of `serial`: its next try comes at
    /// its time.
    #[cold]
    #[inline(never)]
    fn dhcp_sent(&mut self, now: Instant, serial: Serial) {
        if let Some(client) = self.address.client_mut() {
            client.sent(now, serial);
        }
        self.forget_unneeded();
    }

    /// `grant`'s producer declined its fill: the work ends
    /// [`Outcome::Declined`], and, as a reject, the next socket's turn moves
    /// past its socket. Only a declared work's frame has a producer's fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn decline(&mut self, grant: &Grant<B>, pool: &mut Pool<'m, B, SIZE>) {
        self.end_published(grant, Outcome::Declined, pool);
    }

    /// End `grant`'s datagram as `outcome` at its publication, which moves
    /// the next socket's turn past its socket.
    fn end_published(&mut self, grant: &Grant<B>, outcome: Outcome, pool: &mut Pool<'m, B, SIZE>) {
        let Work::Datagram {
            socket,
            place,
            serial,
            ..
        } = grant.0.work
        else {
            return;
        };
        let index = socket.within::<SOCKETS>();
        self.cursor = index.get().wrapping_add(1);
        let places = &mut index.slot(&mut self.sockets).places;
        if places.end(place, serial, outcome, pool) == Some(Protection::Ended) {
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// The granted work's frame was written: it is the port's from now on. A
    /// datagram ends `Accepted` here, its place free, and comes back with what
    /// named it: its one end, told at once.
    pub(crate) fn commit(
        &mut self,
        now: Instant,
        grant: &Grant<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Option<Went<T, CREDITS>> {
        match grant.0.work {
            Work::Reply { serial } => {
                self.replies.retain(|reply| reply.serial != serial);
            }
            Work::Request { neighbor, serial } => {
                self.neighbors.request_accepted(neighbor, serial, now);
            }
            Work::Dhcp { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.dhcp_sent(now, serial);
            }
            Work::Leasing { serial } => {
                self.identification = self.identification.wrapping_add(1);
                if let Some(server) = self.address.server_mut() {
                    server.went(now, serial);
                }
            }
            Work::Echo { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.end_echo(serial, pool);
            }
            Work::Question { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.names.went(now, serial);
                self.forget_unneeded();
            }
            Work::Segment { which, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.turn_past(which);
                // Written or not, the port has it: what did not go is what
                // the air lost, and its timer sends it again.
                self.tcp.went(now, which);
                self.forget_unneeded();
            }
            Work::Datagram {
                socket,
                place,
                serial,
                ..
            } => {
                let index = socket.within::<SOCKETS>();
                self.cursor = index.get().wrapping_add(1);
                self.identification = self.identification.wrapping_add(1);
                let places = &mut index.slot(&mut self.sockets).places;
                let (protection, whose) = places.accepted(place, serial, pool)?;
                if protection == Protection::Ended {
                    self.neighbors_moved();
                }
                return Some(Went {
                    work: WorkId { serial, place },
                    flow: Flow::socket(socket),
                    whose,
                });
            }
        }
        None
    }

    /// End all that this core runs: every socket closes and every running command ends
    /// [`Outcome::Retired`], each connection [`Ending::Retired`](crate::Ending), and every block it
    /// holds returns to `pool`. A result stays with its command's holder, as at any end, and a
    /// connection's end waits in the table for its own, until [`Self::begins`]. What applications
    /// hold stays out ([`Pool::outstanding`]) and returns whenever they give it.
    pub fn ends(&mut self, pool: &mut Pool<'m, B, SIZE>) {
        // Loans outlive this: what is out stays owed, to this pool.
        pool.loans().reinstall();
        for socket in &mut self.sockets {
            socket.opened = Opened::Closed;
            while let Some(arrival) = socket.received.pop_front() {
                if let Arrival::Datagram(datagram) = arrival {
                    pool.give(datagram.block);
                }
            }
            socket.places.end_all(Outcome::Retired, pool);
        }
        self.echoes.take_all(|owed| pool.give(owed.block));
        self.tcp.retire(pool);
        self.names.retire();
        // The link is down, and a leased address gone, for whoever reads them.
        self.configured();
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
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, &'m mut Names<'m, B>>
{
    /// Ask for the addresses of `name`, for `asker`: what it asked before is given up. The
    /// question is accepted here, and waits where the interface has no address yet. Its end comes
    /// by [`Self::looked`], once.
    pub fn look_up(&mut self, now: Instant, asker: &Asker<B>, name: Name<'_>) {
        self.names.ask(asker, name);
        self.names_go_on(now);
    }

    /// How the question of `asker` ended; `None`: it did not yet, or that was taken.
    pub fn looked(&mut self, asker: &Asker<B>) -> Option<Looked> {
        self.names.take(asker)
    }

    /// Nobody waits for what `asker` asked. An answer to it is a datagram for nobody.
    pub fn look_no_more(&mut self, asker: &Asker<B>) {
        self.names.give_up(asker);
        self.forget_unneeded();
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
    X: Connects<'m, B, SIZE>,
    N: Looks,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N>
{
    /// Open a connection to `remote`: its SYN is owed, and
    /// [`Self::progress`] says when the handshake ended. It keeps its next
    /// hop's neighbor entry for its life, and `window` is the most a peer may
    /// have under way.
    ///
    /// # Errors
    /// [`ConnectRefused`]: nothing moved.
    pub fn connect(
        &mut self,
        now: Instant,
        remote: Remote,
        options: ConnectionOptions,
        window: WindowBlocks,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<ConnectionId<B>, ConnectRefused> {
        let ipv4 = self.usable(now).ok_or(ConnectRefused::NoAddress)?;
        // MUST-46; port 0 is nobody's.
        if !is_unicast(remote.address)
            || self.is_broadcast(remote.address)
            || remote.address == ipv4.address()
            || remote.port == 0
        {
            return Err(ConnectRefused::NotAHost);
        }
        let hop = ipv4
            .next_hop(remote.address)
            .ok_or(ConnectRefused::NoRoute)?;
        let place = self.tcp.vacant()?;
        if self.resolve_for_data(now, hop) == Look::Full {
            return Err(ConnectRefused::NeighborsFull);
        }
        let serial = self.next_serial();
        let wanted = Wanted {
            local: ipv4.address(),
            remote,
            hop,
            options,
            window,
        };
        Ok(self.tcp.open(now, place, wanted, serial, pool))
    }

    /// Listen on `port`: a peer's SYN there begins a handshake, which holds no
    /// place, no block and no neighbor, and a peer that ends it has its
    /// connection. Each handshake has a place free for its end, so none is
    /// refused at it.
    ///
    /// # Errors
    /// [`ListenRefused`]: nothing moved.
    pub fn listen(
        &mut self,
        port: u16,
        options: ListenOptions,
    ) -> Result<ListenerId<B>, ListenRefused> {
        let serial = self.next_serial();
        self.tcp.listen(port, options, serial)
    }

    /// The oldest connection of `id`'s port that nobody was given yet: it is
    /// the caller's from here on, and its window may grow to `window`; one
    /// that is less than [`ListenOptions::window`] changes nothing. One that
    /// ended before is not told.
    pub fn accept(
        &mut self,
        id: &ListenerId<B>,
        window: WindowBlocks,
        pool: &Pool<'m, B, SIZE>,
    ) -> Option<Accepted<B>> {
        let segment = self.segment_size();
        self.tcp.accept(id, window, segment, pool)
    }

    /// Listen no more: the port's handshakes are forgotten, and the
    /// connections nobody was given are reset. Those that were given go on.
    pub fn unlisten(
        &mut self,
        now: Instant,
        id: ListenerId<B>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let neighbors = &self.neighbors;
        let told = self.tcp.unlisten(
            id,
            |hop| neighbors.hardware(now, hop),
            &mut self.serial,
            pool,
        );
        if told.is_err() {
            report(events, || NetEvent::ReplyDropped);
        }
        self.neighbors_moved();
        self.forget_unneeded();
    }

    /// Give `block` to the stream of `id`, behind what it has. This is the
    /// acceptance point: from here on the block is the connection's until its
    /// octets are acknowledged or it ends, and [`Progress`] says how many
    /// are.
    ///
    /// # Errors
    /// [`WriteRefused`], with the block.
    pub fn write(
        &mut self,
        now: Instant,
        id: &ConnectionId<B>,
        block: Block<'m, B, SIZE>,
    ) -> Result<(), WriteRefused<'m, B, SIZE>> {
        self.tcp.write(now, id, block)
    }

    /// The next text of `id`, in a block that goes back to the pool by
    /// [`Pool::give`].
    ///
    /// # Errors
    /// [`NoBlock`]: there is text, and it needs a block that the pool has not: the
    /// next read after one came back has it.
    pub fn read(
        &mut self,
        id: &ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<Read<'m, B, SIZE>, NoBlock> {
        let segment_size = self.segment_size();
        self.tcp.read(id, segment_size, pool)
    }

    /// The application sends no more on `id`: a FIN goes behind what it
    /// gave. Reading goes on until the peer's own.
    pub fn finish(&mut self, now: Instant, id: &ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) {
        self.tcp.finish(now, id, pool);
        self.forget_unneeded();
    }

    /// End `id` now: its blocks go home, its place is free, and its peer is
    /// told by a RST; if too many answers wait, its next segment is. An end
    /// that came before is given as it was.
    pub fn abort(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> End {
        let neighbors = &self.neighbors;
        let (end, told) = self.tcp.abort(
            id,
            |hop| neighbors.hardware(now, hop),
            &mut self.serial,
            pool,
        );
        self.neighbors_moved();
        self.forget_unneeded();
        if told.is_err() {
            report(events, || NetEvent::ReplyDropped);
        }
        end
    }

    /// How `id` stands.
    pub fn progress(&self, id: &ConnectionId<B>) -> Progress {
        self.tcp.progress(id)
    }

    /// The blocks a connection holds of what it was given, and what it
    /// received that nobody read yet.
    pub fn stored(&self, id: &ConnectionId<B>) -> Stored {
        self.tcp.stored(id)
    }

    /// See [`NetworkOwner::leave`](crate::NetworkOwner::leave).
    pub(crate) fn leave(&mut self, id: ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) -> End {
        self.tcp.leave(id, pool)
    }

    /// The end of `id`, once it ended: its place is free. What it received and
    /// nobody read goes home.
    ///
    /// # Errors
    /// [`NotEnded`], with the connection.
    pub fn take_end(
        &mut self,
        id: ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<End, NotEnded<B>> {
        self.tcp.take_end(id, pool)
    }
}

/// The station that the frame of `due` goes to.
const fn leasing_peer(due: &Due) -> Eui48 {
    match due.frame {
        DueFrame::Reply { peer } => peer,
        DueFrame::Probe => Eui48::BROADCAST,
    }
}

/// Where a walk of the ready work stands: each source in turn, each read in
/// its own state, so the walk holds a few indices and no adapters.
#[derive(Clone, Copy, Debug)]
enum DemandAt<const CREDITS: usize, const NEIGHBORS: usize> {
    /// The next ARP reply owed, by its place in the list.
    Replies(usize),
    /// The next neighbor entry to look at for an owed request.
    Requests(Option<Index<NEIGHBORS>>),
    /// The DHCP client's owed message.
    Dhcp,
    /// The DHCP server's next reply owed after this serial (`None`: the
    /// oldest).
    Leasing(Option<Serial>),
    /// The next echo reply owed after this serial (`None`: the oldest).
    Echoes(Option<Serial>),
    /// The next answer to a stranger, by its place in the list.
    /// The questions of names, from behind this serial on.
    Questions(Option<Serial>),
    Answers(usize),
    /// The next connection to look at for a handshake or an acknowledgement.
    Acknowledgements(Option<RowIndex>),
    /// The `offset`-th from the core's cursor among the sockets and, behind
    /// them, the connections: a socket at running place `at` (`None`: its
    /// chain's head is next), or a connection's next text.
    Datagrams {
        offset: usize,
        at: Option<Index<CREDITS>>,
    },
    /// The first of each neighbor's in the socket `offset`, from the entry `from` on and then the first broadcast, but
    /// for those through `but`, of which one was told.
    Ways {
        offset: usize,
        from: By<NEIGHBORS>,
        but: By<NEIGHBORS>,
    },
    Done,
}

/// Whose datagrams a walk visits in a socket.
#[derive(Clone, Copy, Debug)]
enum Whom<const NEIGHBORS: usize> {
    /// Everybody's, the oldest first.
    Anybody,
    /// One station's: those through its entry of the neighbor table `at`, in every socket, and then those through the
    /// next entry by which it is known, until that is `first` again.
    Station {
        station: Eui48,
        first: Index<NEIGHBORS>,
        at: Index<NEIGHBORS>,
    },
    /// Of a station that no entry knows: nobody's.
    Nobody,
}

/// How much of the ready work a look went over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Walked {
    /// All that there may be, or up to what it found.
    Whole,
    InPart,
}

/// Whether what comes to a source next is for the same buffer as what it has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Alike {
    /// All that it has is.
    All,
    /// It has something for another.
    Some,
}

impl<const CREDITS: usize, const NEIGHBORS: usize> DemandAt<CREDITS, NEIGHBORS> {
    /// The first of the sockets and the connections.
    const DATAGRAMS: Self = Self::Datagrams {
        offset: 0,
        at: None,
    };
}

/// Every piece of work ready now, as [`Core::demands`] walks it: control
/// first (ARP replies, requests, the DHCP client's message, the DHCP
/// server's replies, echo replies, questions of names), then
/// datagrams from the socket whose turn it is.
pub struct Demands<
    's,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    C: ?Sized,
    S,
    X,
    N,
> {
    core: &'s Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N>,
    now: Instant,
    count: &'s C,
    at: DemandAt<CREDITS, NEIGHBORS>,
    whom: Whom<NEIGHBORS>,
}

// A walk holds references and indices: a copy of one goes on from where it
// stood, with no bound on what it walks.
impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    C: ?Sized,
    S,
    X,
    N,
> Clone for Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N>
{
    fn clone(&self) -> Self {
        Self {
            core: self.core,
            now: self.now,
            count: self.count,
            at: self.at,
            whom: self.whom,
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
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N>
{
    /// Walk of each socket the datagrams to `station` alone, `near` first: an entry that may be its.
    fn only_to(&mut self, station: Eui48, near: Option<Index<NEIGHBORS>>) {
        let neighbors = &self.core.neighbors;
        let is_its = |at: &Index<NEIGHBORS>| {
            let found = neighbors.at(self.now, *at);
            found.is_some_and(|found| found.hardware.get() == station)
        };
        let first = near
            .filter(is_its)
            .or_else(|| neighbors.of_station(self.now, station, Index::FIRST));
        self.whom = first.map_or(Whom::Nobody, |first| Whom::Station {
            station,
            first,
            at: first,
        });
    }

    /// Every socket and connection was visited: on to the next entry of the station that is walked for.
    fn around(&mut self) {
        self.at = DemandAt::Done;
        if let Whom::Station { station, first, at } = self.whom {
            let neighbors = &self.core.neighbors;
            let behind = at
                .next()
                .and_then(|from| neighbors.of_station(self.now, station, from))
                .or_else(|| neighbors.of_station(self.now, station, Index::FIRST));
            if let Some(next) = behind
                && next != first
            {
                self.whom = Whom::Station {
                    station,
                    first,
                    at: next,
                };
                self.at = DemandAt::DATAGRAMS;
            }
        }
    }

    /// Behind the datagram `last` go on with the first of each other neighbor's in its socket.
    pub(crate) fn next_way(&mut self, last: Option<(RowIndex, RowIndex)>) {
        if let DemandAt::Datagrams {
            offset,
            at: Some(_),
        } = self.at
            && let Some((socket, place)) = last
        {
            let places = &socket.within::<SOCKETS>().entry(&self.core.sockets).places;
            if let Some(but) = places.way(place) {
                let from = By::Neighbor(Index::FIRST);
                self.at = DemandAt::Ways { offset, from, but };
            }
        }
    }

    /// Leave out what else waits in the socket whose datagram came last.
    pub(crate) fn next_source(&mut self) {
        if let DemandAt::Datagrams {
            offset,
            at: Some(_),
        } = self.at
        {
            self.at = DemandAt::Datagrams {
                offset: offset.saturating_add(1),
                at: None,
            };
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
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> Iterator for Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N>
{
    type Item = Demand<B>;

    fn next(&mut self) -> Option<Demand<B>> {
        let mut next = None;
        self.step(&mut next);
        next.map(|Grant(demand)| demand)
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
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N>
{
    /// Leave the next in `into`, or nothing. It is written where it stays.
    pub(crate) fn step(&mut self, into: &mut Option<Grant<B>>) {
        let core = self.core;
        let brand = core.brand;
        let control = |peer: Eui48, work: Work| Demand {
            peer,
            dscp: BEST_EFFORT,
            work,
            brand,
        };
        // Each step takes one source's next work or moves to the next
        // source: at most every source and every place once a call.
        loop {
            match self.at {
                DemandAt::Replies(index) => match core.replies.get(index) {
                    Some(reply) => {
                        self.at = DemandAt::Replies(index.saturating_add(1));
                        *into = Some(Grant(control(
                            reply.hardware.get(),
                            Work::Reply {
                                serial: reply.serial,
                            },
                        )));
                        return;
                    }
                    None => self.at = DemandAt::Requests(Some(Index::FIRST)),
                },
                DemandAt::Requests(from) => {
                    match from.and_then(|from| core.neighbors.owed_request_from(from)) {
                        Some(owed) => {
                            self.at = DemandAt::Requests(owed.index.next());
                            *into = Some(Grant(control(
                                Eui48::BROADCAST,
                                Work::Request {
                                    neighbor: owed.index.erased(),
                                    serial: owed.serial,
                                },
                            )));
                            return;
                        }
                        None => self.at = DemandAt::Dhcp,
                    }
                }
                DemandAt::Dhcp => {
                    self.at = DemandAt::Leasing(None);
                    let owed = core.address.client().and_then(|client| {
                        let serial = client.owed()?;
                        let peer = core.dhcp_peer(self.now, client)?;
                        client.message(self.now, serial)?;
                        Some((serial, peer))
                    });
                    if let Some((serial, peer)) = owed {
                        *into = Some(Grant(control(peer, Work::Dhcp { serial })));
                        return;
                    }
                }
                DemandAt::Leasing(after) => {
                    match core
                        .address
                        .server()
                        .and_then(|server| server.due_after(after))
                    {
                        Some(due) => {
                            self.at = DemandAt::Leasing(Some(due.serial));
                            *into = Some(Grant(control(
                                leasing_peer(&due),
                                Work::Leasing { serial: due.serial },
                            )));
                            return;
                        }
                        None => self.at = DemandAt::Echoes(None),
                    }
                }
                DemandAt::Echoes(after) => match core.echoes.next_after(after) {
                    Some(owed) => {
                        self.at = DemandAt::Echoes(Some(owed.serial));
                        // An echo whose neighbor is not known waits, as a
                        // datagram does.
                        if let Some(found) = core.neighbors.find(self.now, owed.hop) {
                            *into = Some(Grant(control(
                                found.hardware.get(),
                                Work::Echo {
                                    serial: owed.serial,
                                    found: found.holds(),
                                },
                            )));
                            return;
                        }
                    }
                    None => self.at = DemandAt::Questions(None),
                },
                DemandAt::Questions(after) => match core.names.owed_after(after) {
                    Some(owed) => {
                        self.at = DemandAt::Questions(Some(owed.serial));
                        if let Some(found) = core.neighbors.find(self.now, owed.hop) {
                            *into = Some(Grant(control(
                                found.hardware.get(),
                                Work::Question {
                                    serial: owed.serial,
                                    found: found.holds(),
                                },
                            )));
                            return;
                        }
                    }
                    None => self.at = DemandAt::Answers(0),
                },
                DemandAt::Answers(nth) => match core.tcp.answer(nth) {
                    Some((which, peer)) => {
                        self.at = DemandAt::Answers(nth.saturating_add(1));
                        *into = Some(Grant(control(
                            peer.get(),
                            Work::Segment { which, found: None },
                        )));
                        return;
                    }
                    None => self.at = DemandAt::Acknowledgements(core.tcp.place(0)),
                },
                DemandAt::Acknowledgements(place) => {
                    let Some(place) = place else {
                        self.at = DemandAt::DATAGRAMS;
                        continue;
                    };
                    let next = core.tcp.before(place).saturating_add(1);
                    self.at = DemandAt::Acknowledgements(core.tcp.place(next));
                    if core.tcp.has(place) == Has::Something
                        && let Some(demand) = core.segment_demand(self.now, place, Carries::Control)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Datagrams { offset, at } => {
                    let flows = SOCKETS.saturating_add(core.connections());
                    if offset >= flows {
                        self.around();
                        continue;
                    }
                    let index = core.cursor.wrapping_add(offset).checked_rem(flows);
                    let nth = index.and_then(|index| index.checked_sub(SOCKETS));
                    if let Some(nth) = nth
                        && core.tcp.any() == Has::Nothing
                    {
                        // None of the connections: on to the first socket behind them.
                        let behind = core.connections().saturating_sub(nth).max(1);
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(behind),
                            at: None,
                        };
                        continue;
                    }
                    let place = nth.and_then(|nth| core.tcp.place(nth));
                    if let Some(place) = place {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        if core.tcp.has(place) == Has::Something
                            && let Some(demand) =
                                core.segment_demand(self.now, place, Carries::Text)
                        {
                            *into = Some(Grant(demand));
                            return;
                        }
                        continue;
                    }
                    let index = index.and_then(|index| Index::<SOCKETS>::new(index).ok());
                    let Some(index) = index else {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        continue;
                    };
                    let socket = index.entry(&core.sockets);
                    let here = match self.whom {
                        Whom::Anybody => socket.places.running_at(at),
                        Whom::Station { at: through, .. } => {
                            socket.places.through(By::Neighbor(through), at)
                        }
                        Whom::Nobody => None,
                    };
                    let Some((number, running, next)) = here else {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        continue;
                    };
                    self.at = match next {
                        Some(next) => DemandAt::Datagrams {
                            offset,
                            at: Some(next),
                        },
                        None => DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        },
                    };
                    counted(self.count, Count::walked);
                    if let Some(demand) =
                        core.datagram_demand(self.now, index, socket, number, running)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Ways { offset, from, but } => {
                    let flows = SOCKETS.saturating_add(core.connections());
                    let index = core.cursor.wrapping_add(offset).checked_rem(flows);
                    let index = index.and_then(|index| Index::<SOCKETS>::new(index).ok());
                    let behind = DemandAt::Datagrams {
                        offset: offset.saturating_add(1),
                        at: None,
                    };
                    let Some(index) = index else {
                        self.at = behind;
                        continue;
                    };
                    // The entries in their order, and the broadcasts last.
                    self.at = match from {
                        By::Neighbor(from) => DemandAt::Ways {
                            offset,
                            from: from.next().map_or(By::Broadcast, By::Neighbor),
                            but,
                        },
                        By::Broadcast => behind,
                    };
                    if from == but {
                        continue;
                    }
                    let socket = index.entry(&core.sockets);
                    let Some((place, running, _)) = socket.places.through(from, None) else {
                        continue;
                    };
                    counted(self.count, Count::walked);
                    if let Some(demand) =
                        core.datagram_demand(self.now, index, socket, place, running)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Done => {
                    *into = None;
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod idle;
#[cfg(test)]
mod lengths;
