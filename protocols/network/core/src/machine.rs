//! The core: sockets, frames in, work out.
//!
//! SOURCE: RFC 791 and RFC 1122 for IPv4; RFC 768 for UDP; RFC 826 for ARP;
//! RFC 2131 for DHCP (`dhcp`); RFC 792 for ICMP echo (`echo`).
//!
//! The state is here, and how a run begins and ends. What is done with it lies by its subject:
//!
//! | Module | Holds |
//! | --- | --- |
//! | `work` | what may go next, before any frame of it exists |
//! | `demands` | the walk over all of it, and the first for a buffer |
//! | `frames` | the frame of a granted work, written in the port's buffer |
//! | `published` | how a granted work ends there |
//! | `sockets` | the sockets, what runs in their places and what came for them |
//! | `received` | what came, and to whom it is |
//! | `connections`, `names` | the connections, and the questions of names |
//! | `address` | the interface's address, and its link |
//! | `needs` | which neighbors the work that waits needs |
//! | `times` | what time brings |

use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_network_wire::address::Ipv4Address;

use oer_portable_memory_placement::Occupied;
use oer_protocols_network_contracts_ethernet::LinkSnapshot;
use oer_protocols_network_wire::dns::NoAnswer;
use oer_protocols_network_wire::ip::Dscp;

use crate::block::{CoreBrand, Pool, Tag};
use crate::dhcp::server::{NoServer, ServerEvent, Serves};
use crate::dhcp::{Client, DhcpDrop};
use crate::dns::{Looks, NoNames};
use crate::echo::{Echoes, IcmpDrop};
use crate::groups::Hears;
use crate::groups::{NoGroups, QueryDrop};
use crate::interface::{Addressing, Interface, Station};
use crate::loans::NotLent;
use crate::neighbor::Neighbors;
use crate::serial::{Serial, Serials};
use crate::tcp::Dropped;
use crate::tcp::table::{NoTcp, Streams};

mod address;
mod connections;
mod demands;
mod frames;
mod groups;
mod names;
mod needs;
mod published;
mod received;
mod sockets;
mod times;
mod work;

use address::Address;
pub use address::{AddressState, Configuration, LinkNews};
pub(crate) use demands::Alike;
use frames::ARP_FRAME;
pub use frames::FillFailed;
pub use groups::{JoinRefused, TimeToLive};
pub use received::{LendTo, SentTo, Undelivered, WhyUndelivered};
pub use sockets::{
    Arrival, Datagram, DatagramSize, Ends, Evicted, Eviction, FirstSocket, Flow, OpenRefused,
    Outcome, Queued, SendRefusal, SendRefused, SocketEnd, SocketId, StaleSocket, TagState, Went,
};
use sockets::{Opened, Socket};
pub use work::{Class, Declined, Demand, Grant, Ready, WorkId};

/// What control work and a default socket carry.
const BEST_EFFORT: Dscp = Dscp::from_field(oer_portable_values_bounded::bits::U8::constant::<0>());

/// What a word about groups carries: a Type of Service of 0xC0. SOURCE: RFC 9776, 4; RFC 2474, 4.2.2, for the code point.
const INTERNETWORK_CONTROL: Dscp =
    Dscp::from_field(oer_portable_values_bounded::bits::U8::constant::<48>());

/// A peer's address and port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Remote {
    pub address: Ipv4Address,
    pub port: u16,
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
    /// A router's query of groups that was not read.
    Query(QueryDrop),
    /// An ICMP message that got no reply.
    Icmp(IcmpDrop),
    /// A connection's text was not kept; its peer sends it again.
    TextLost(Dropped),
    /// A stranger's handshake was given up for want of room: its SYN, or an
    /// older one's record in its place.
    OpeningDropped,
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
    G = NoGroups,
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
    /// The groups that its sockets hear.
    groups: G,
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
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, NoTcp, N, G>
{
    /// The core of `brand` without connections: as [`Self::with_tcp`].
    pub fn new(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N, G>,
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
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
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
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        tcp: X,
    ) -> Self {
        Self::made(room, brand, interface, tcp, None)
    }

    /// [`Self::with_tcp`], with a socket that is open from here on.
    #[inline(always)]
    pub(crate) fn with_first(
        room: RoomOf<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N, G>,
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
        brand: CoreBrand<B, N, G>,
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
        let seed = (station.hardware.octets().iter()).fold(0, |seed: u64, octet| {
            seed.wrapping_shl(8).wrapping_add((*octet).into())
        });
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
            groups: {
                let mut groups = brand.groups;
                groups.begins(seed);
                groups
            },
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
        self.groups.forget();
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

    fn next_serial(&mut self) -> Serial {
        self.serial.next()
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
        self.groups.forget();
        // The link is down, and a leased address gone, for whoever reads them.
        self.configured();
    }
}

#[cfg(test)]
mod idle;

#[cfg(test)]
mod lengths;
