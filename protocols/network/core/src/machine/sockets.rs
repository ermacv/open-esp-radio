//! The sockets: what runs in their places, how each work ends, and what came for them.

use core::marker::PhantomData;
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length, RowIndex};
use oer_protocols_network_wire::dhcp;
use oer_protocols_network_wire::ip::{Dscp, IPV4_HEADER_LEN};
use oer_protocols_network_wire::transport::UDP_HEADER_LEN;

use crate::block::{Block, CoreBrand, Group, Pool, Tag};
use crate::dhcp::server::Serves;
use crate::diagnostics::{Count, counted};
use crate::dns::Looks;
use crate::groups::Hears;
use crate::loans::{Lender, LoansRefused};
use crate::neighbor::Look;
use crate::places::{
    By, Command, Declared, Places, Protection, Running, Sending, Swept, ToldEnd, Vacant, Verdict,
    Waits, Whose,
};
use crate::serial::{Serial, Serials};
use crate::tcp::table::Streams;

use super::frames::{Remembered, Through, lives};
use super::groups::TimeToLive;
use super::needs::{DataNeeds, may_resolve, resolve};
use super::received::{SentTo, Undelivered};
use super::work::WorkId;
use super::{BEST_EFFORT, Core, Remote};

/// A socket. Its handle is not a copy: closing consumes it.
#[derive(Debug, Eq, PartialEq)]
pub struct SocketId<B> {
    /// Its place among the core's; `serial` is that of the socket opened there.
    pub(super) index: RowIndex,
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

impl<B, N, G> CoreBrand<B, N, G> {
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
pub struct Flow(pub(super) FlowOf);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FlowOf {
    Socket(RowIndex),
    Connection(RowIndex),
}

impl Flow {
    pub(super) const fn socket(index: RowIndex) -> Self {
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

/// A datagram that was received.
#[derive(Debug)]
pub struct Datagram<'m, B, const SIZE: usize> {
    /// Who sent it.
    pub remote: Remote,
    pub block: Block<'m, B, SIZE>,
}

impl<B, const SIZE: usize> Datagram<'_, B, SIZE> {
    /// To whom it was sent. It lies beside the data, so that a datagram which goes from hand to hand is no longer by it.
    #[must_use]
    pub fn to(&self) -> SentTo {
        self.block.came_to()
    }
}

/// What a socket receives.
#[derive(Debug)]
pub enum Arrival<'m, B, const SIZE: usize> {
    Datagram(Datagram<'m, B, SIZE>),
    /// A datagram this socket sent did not arrive.
    Undelivered(Undelivered),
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
    pub(super) const fn within(mtu: u16) -> Self {
        Self(mtu.saturating_sub(28))
    }

    /// The octets.
    #[must_use]
    pub const fn octets(self) -> u16 {
        self.0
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
    /// No route leads there, or it is no host's address, no group's and no broadcast
    /// of the interface: a loopback's, a network's number. A final
    /// refusal for this configuration.
    NoRoute,
    /// Every neighbor entry is asked for or holds a neighbor a datagram
    /// needs, until one answers, gives up or that datagram ends.
    NeighborsFull,
    /// The interface has no address, until one is leased: the address
    /// version ([`Core::address_version`]) moves then.
    NoAddress,
}

/// How a socket takes what it receives.
#[derive(Debug)]
pub(super) enum Mode<B> {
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
pub(super) enum Opened<B> {
    Closed,
    Open {
        /// The bound port.
        port: u16,
        mode: Mode<B>,
    },
}

impl<B> Opened<B> {
    pub(super) const fn port(&self) -> Option<u16> {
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

/// A socket slot's openings: none yet, or the number of its last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Opening {
    Never,
    Last(Serial),
}

#[derive(Debug)]
pub(super) struct Socket<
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
    pub(super) opened: Opened<B>,
    pub(super) dscp: Dscp,
    /// How long what it sends lives, to a host or to everybody, and to a group.
    pub(super) to_hosts: TimeToLive,
    pub(super) to_groups: TimeToLive,
    /// What its received data counts toward.
    pub(super) group: Group<B>,
    /// Its commands' places, the close's among them: held from the
    /// socket's creation, so a close always has a place.
    pub(super) places: Places<'m, B, SIZE, CREDITS, NEIGHBORS, T>,
    pub(super) remembered: Remembered<NEIGHBORS>,
    pub(super) received: heapless::Deque<Arrival<'m, B, SIZE>, RECEIVED>,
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
    pub(super) const fn new() -> Self {
        Self {
            serial: Opening::Never,
            opened: Opened::Closed,
            dscp: BEST_EFFORT,
            to_hosts: TimeToLive::OF_A_HOST,
            to_groups: TimeToLive::THIS_NETWORK,
            group: Group::shared(),
            places: Places::new(),
            remembered: Remembered::nothing(),
            received: heapless::Deque::new(),
        }
    }

    /// The one that a core is made with is open. It is opened where it lies: a place filled with one of two whole sockets
    /// has the chosen one built on the stack.
    pub(super) fn opens(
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
    pub(super) fn begins(&mut self) {
        self.serial = Opening::Never;
        self.opened = Opened::Closed;
        self.to_hosts = TimeToLive::OF_A_HOST;
        self.to_groups = TimeToLive::THIS_NETWORK;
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
    pub(super) fn tell(&mut self, word: Undelivered) -> Laid {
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
pub(super) enum Laid {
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
        socket.to_hosts = TimeToLive::OF_A_HOST;
        socket.to_groups = TimeToLive::THIS_NETWORK;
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

    /// What is open as `socket`.
    ///
    /// # Errors
    /// [`StaleSocket`]: it is closed.
    pub(super) fn open_of(
        &mut self,
        socket: &SocketId<B>,
    ) -> Result<&mut Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>, StaleSocket> {
        self.socket_mut(socket.index, socket.serial)
            .filter(|open| matches!(open.opened, Opened::Open { .. }))
            .ok_or(StaleSocket)
    }

    /// Commit `block` as a datagram to `remote`, a host, a group or a broadcast. Nobody joins a group to send to it.
    ///
    /// DEPARTURE: RFC 1112, 6.2, has a copy of what goes to a group come back to who sent it, if its host is in the
    /// group, unless the sender inhibits it. A socket here always does: a port has one socket, so the copy would come to
    /// the sender itself. The owner's word, 2027-01-02.
    /// This is the acceptance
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
            to_hosts,
            to_groups,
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
            let (hop, known) = if self.address.is_broadcast(remote.address)
                || Ipv4Group::new(remote.address).is_some()
            {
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
                    lives: lives(remote.address, *to_hosts, *to_groups),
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
        let open = self.open_of(&socket)?;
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
        self.groups.leave_all(socket.index, &mut self.serial);
        if released {
            self.neighbors_moved();
        }
        self.forget_unneeded();
        Ok(())
    }

    /// How long a work accepted at `now` may wait.
    pub(super) const fn waits(&self, now: Instant) -> Waits {
        Waits {
            since: now,
            patience: self.station.age.get(),
        }
    }
}
