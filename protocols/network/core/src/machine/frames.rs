//! The frame of a granted work, written where it lies in the port's buffer, and what a socket prepares for its next ones.

use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::ip::IpProtocol;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, RowIndex, copy};
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::ethernet::{self, EthernetHeader};
use oer_protocols_network_contracts_ethernet::Filled;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::dhcp;
use oer_protocols_network_wire::dns::Question;
use oer_protocols_network_wire::icmp::{self, Echo};
use oer_protocols_network_wire::ip::{
    ALERTING_HEADER_LEN, DsField, Dscp, IPV4_HEADER_LEN, Ipv4Fields,
};
use oer_protocols_network_wire::transport::{Ports, UDP_HEADER_LEN};
use oer_protocols_network_wire::udp_frame::UdpFrameTemplate;

use crate::dhcp::Outgoing;
use crate::dhcp::server::{ServerReply, Serves};
use crate::dns::Looks;
use crate::groups::Hears;
use crate::neighbor::{Holds, Neighbors};
use crate::payload::Payload;
use crate::places::{Command, Running};
use crate::serial::Serial;
use crate::tcp::table::{Goes, SegmentShort, Streams, Which};
use oer_protocols_network_contracts_ethernet::Slot;

use super::groups::{TimeToLive, station_of_all};
use super::sockets::{DatagramSize, Socket};
use super::work::{Declined, Grant, Work, WorkId};
use super::{BEST_EFFORT, Core, INTERNETWORK_CONTROL, Remote};

/// RFC 1122, 3.2.1.7: a default time to live large enough for the Internet.
///
/// DEPARTURE: RFC 9293, 3.9.2 (MUST-49), has a segment's configurable. Here it
/// is this number for whatever goes: 64 is what hosts have, nobody asks for
/// another, and each composition would have a field more to fill. The owner's
/// word, 2027-01-02.
const TIME_TO_LIVE: u8 = TimeToLive::OF_A_HOST.get();

/// Headers before a datagram's data.
pub(super) const HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN + UDP_HEADER_LEN;

/// An ARP frame.
pub(super) const ARP_FRAME: usize = ethernet::HEADER_LEN + arp::PACKET_LEN;

/// Ethernet and IPv4 headers: an echo reply's, and a segment's.
const IP_HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN;
/// The same with the option by which routers look.
const ALERTING_HEADERS: usize = ethernet::HEADER_LEN + ALERTING_HEADER_LEN;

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
pub(super) enum Data<'a, T> {
    /// In the block of its command.
    Stored(&'a [u8]),
    /// Its producer's, who has the tag.
    Produced(T),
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
    pub(super) fn new(
        ethernet: &EthernetHeader,
        ip: &Ipv4Fields,
        ports: Ports,
        length: DatagramSize,
    ) -> Self {
        Self {
            template: UdpFrameTemplate::new(ethernet, ip, ports),
            length,
            identification: ip.identification,
        }
    }

    /// See [`open_headers`].
    pub(super) fn open<'s>(&self, slot: &'s mut [u8]) -> Result<OpenHeaders<'s>, FillFailed> {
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
pub(super) struct Prepared<const NEIGHBORS: usize> {
    remote: Remote,
    version: u32,
    pub(super) hop: Option<Ipv4Address>,
    /// The neighbor's entry; none for a broadcast and for a group.
    pub(super) through: Option<Index<NEIGHBORS>>,
    /// The look and the station address it found; none for a broadcast and for a group.
    pub(super) found: Option<(Holds, Eui48)>,
    template: UdpFrameTemplate,
}

/// Where a socket's next datagrams go: to `remote` through `hop`.
pub(super) struct Through<const NEIGHBORS: usize> {
    pub(super) remote: Remote,
    /// The address in use, by its changes.
    pub(super) version: u32,
    /// None for a broadcast and for a group, with its entry.
    pub(super) hop: Option<(Ipv4Address, Index<NEIGHBORS>)>,
    /// The station, its address and the socket's port.
    pub(super) from: (Eui48, Ipv4Address, u16),
    pub(super) services: DsField,
    pub(super) lives: TimeToLive,
}

/// How long a datagram to `remote` lives, by what its socket says of each.
pub(super) fn lives(
    remote: Ipv4Address,
    to_hosts: TimeToLive,
    to_groups: TimeToLive,
) -> TimeToLive {
    match Ipv4Group::new(remote) {
        Some(_) => to_groups,
        None => to_hosts,
    }
}

impl<const NEIGHBORS: usize> Through<NEIGHBORS> {
    /// What those datagrams have in common, for as long as the neighbor's entry holds; none where it has none any more.
    pub(super) fn prepare(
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
            lives,
        } = *self;
        let found = match hop {
            Some((_, at)) => {
                let found = neighbors.at(now, at)?;
                Some((found.holds(), found.hardware.get()))
            }
            None => None,
        };
        let ethernet = EthernetHeader {
            destination: found.map_or_else(|| station_of_all(remote.address), |(_, peer)| peer),
            source: hardware,
            ether_type: EtherType::IPV4,
        };
        let ip = Ipv4Fields {
            services,
            total_length: 0,
            identification: 0,
            time_to_live: lives.get(),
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
    pub(super) fn new(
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
    pub(super) fn serves(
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
pub(super) struct Remembered<const NEIGHBORS: usize>([Kept<NEIGHBORS>; NEIGHBORS]);

/// `Nothing` is a zero octet, as an empty place of [`Places`] is, and so the table is written where it stays.
#[derive(Debug)]
#[repr(u8)]
enum Kept<const NEIGHBORS: usize> {
    Nothing,
    Is(Prepared<NEIGHBORS>),
}

impl<const NEIGHBORS: usize> Remembered<NEIGHBORS> {
    pub(super) const fn nothing() -> Self {
        Self([const { Kept::Nothing }; NEIGHBORS])
    }

    pub(super) fn forget(&mut self) {
        for place in &mut self.0 {
            *place = Kept::Nothing;
        }
    }

    pub(super) fn place(remote: Remote) -> Index<NEIGHBORS> {
        let [.., last] = remote.address.octets();
        Index::residue(last.into())
    }

    pub(super) fn of(&self, remote: Remote) -> Option<&Prepared<NEIGHBORS>> {
        match Self::place(remote).entry(&self.0) {
            Kept::Nothing => None,
            Kept::Is(prepared) => Some(prepared),
        }
    }

    pub(super) fn keep(&mut self, prepared: Prepared<NEIGHBORS>) {
        *Self::place(prepared.remote).slot(&mut self.0) = Kept::Is(prepared);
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
        if let Work::Membership { serial } = grant.0.work {
            return self.write_membership(now, serial, grant.0.peer, slot);
        }
        let frame = self.frame(now, grant)?;
        let length = frame.length();
        let written = frame.write(slot);
        Some(written.and_then(|()| slot.filled(length).ok_or(FillFailed::SlotTooShort)))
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
            Work::Datagram { .. } | Work::Segment { .. } | Work::Membership { .. } => None,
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
            let reaches = goes
                .through
                .is_none_or(|(through, _)| self.next_hop(now, through, found, peer) == Some(peer));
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
        if self.next_hop(now, owed.hop, Some(found), peer)? != peer {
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

    /// Write what the routers are told under `serial` from the memberships. It lives for one network, and has its precedence
    /// and its option (RFC 9776, 4).
    #[cold]
    #[inline(never)]
    fn write_membership(
        &self,
        now: Instant,
        serial: Serial,
        peer: Eui48,
        slot: &mut Slot<'_>,
    ) -> Option<Result<Filled, FillFailed>> {
        let (owed, report) = self.groups.owed()?;
        if owed != serial || report.to().station().get() != peer {
            return None;
        }
        let message = self.groups.length(report);
        let ip = Ipv4Fields {
            services: INTERNETWORK_CONTROL.field(),
            total_length: u16::try_from(ALERTING_HEADER_LEN.saturating_add(message)).ok()?,
            identification: self.identification,
            time_to_live: TimeToLive::THIS_NETWORK.get(),
            protocol: IpProtocol::IGMP,
            source: self.usable(now)?.address(),
            destination: report.to().address(),
        };
        let ethernet = EthernetHeader {
            destination: peer,
            source: self.station.hardware,
            ether_type: EtherType::IPV4,
        };
        let written = slot
            .octets()
            .split_first_chunk_mut::<ALERTING_HEADERS>()
            .and_then(|(head, rest)| {
                let mut writer = Writer::new(head);
                ethernet.write(&mut writer).ok()?;
                writer.write(&ip.to_bytes_alerting()).ok()?;
                self.groups.write(report, rest).ok()
            });
        let length = ALERTING_HEADERS.saturating_add(message);
        let filled = written.and_then(|()| slot.filled(length));
        Some(filled.ok_or(FillFailed::SlotTooShort))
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
        if self.next_hop(now, goes.hop, Some(found), peer)? != peer {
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

    /// The station address of `hop`: what the demand
    /// `found` while that holds, else a new look at the table.
    pub(super) fn next_hop(
        &self,
        now: Instant,
        hop: Ipv4Address,
        found: Option<&Holds>,
        peer: Eui48,
    ) -> Option<Eui48> {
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
                    .map_or_else(|| station_of_all(remote.address), |(_, hardware)| hardware);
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
        let next_hop = match hop {
            Some(hop) => self.next_hop(now, hop, found, peer)?,
            None => station_of_all(remote.address),
        };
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
                time_to_live: lives(remote.address, open.to_hosts, open.to_groups).get(),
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
}
