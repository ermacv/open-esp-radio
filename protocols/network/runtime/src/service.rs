//! The task that owns the core.

use crate::boundary::{Queue, Receiver};
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::mem::replace;
use core::task::{Context, Poll};
use embassy_futures::select::select;
use embassy_futures::yield_now;
use oer_portable_memory_placement::pinned;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_network_contracts_ethernet::{CopyPlace as _, FramePort, FrameSource, Priority};
use oer_protocols_network_core::{
    CommandId, CommandState, Connects, CopyPlaces, CoreBrand, Count, Demand, Ends, Evicted,
    Eviction, Flow, Grant, Group, Intake, Interface, LentDatagram, LinkNews, LoansRefused,
    NeighborWrites, NetEvent, NetworkOwner, NoServer, NoTcp, OpenRefused, Outcome, Payload,
    PlaceOfBlocks, Pool, Serves, SocketId, Streams, Tells, Told, Unsent,
};
use oer_protocols_network_wire::ip::Dscp;

use crate::diagnostics::{Diagnostics, Stage, Tally};
use crate::local::{
    LocalEnd, LocalRefused, NextOffers, Part, Produce, Producer, Producers, Telling,
};
use crate::observation::{Blocks, Credits, LocalEvent, PublishEnd, ServiceEvent, TurnEnd, seen};
use crate::socket::{
    Ending, LendingService, LendingSocket, Request, RestingLanes, RestingLendingLanes, Sent,
    ServiceSide, SideOf, Socket,
};
use crate::streams::{
    Birth, Datagrams, Kept, Listen, Listens, Plan, Seat, SeatStorage, Seating, Seats, Words, socket,
};
use crate::watch::{ConfigurationWatch, Says, Watch};

/// Frames a turn takes in at a look for them; offers a producer is asked for in
/// one turn, and its declared works open at once.
pub(crate) const TURN_FRAMES: usize = 8;

/// The longest turn of a service: the frames that it publishes, while its port has buffers, and the commands that it
/// takes from a socket's lane, for a frame is written in the turn that took its command. It is the image's value.
///
/// **The port is told at the end of the turn, before the service yields**, so that no other task's turn
/// lies between a frame's writing and the port's hearing of it. The other tasks of the executor wait as
/// long as the turn.
///
/// Before the ninth frame that it publishes, and each eighth behind that, a turn looks for received ones, eight at the
/// most, so that a long turn takes in as many frames as short ones that publish the same;
/// [`Self::CHAIN_ON_ITS_OWN_HART`] looks once more where the first look found so many.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LongestTurn {
    frames: u8,
    looks: Looks,
}

/// How often a turn that publishes looks for received frames behind each eight that it sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Looks {
    Once,
    /// Again where the first look was full.
    Twice,
}

impl LongestTurn {
    /// Eight frames: for a network that shares its hart with tasks that are to be asked soon.
    pub const SHORT: Self = Self {
        frames: TURN_PROMPT,
        looks: Looks::Once,
    };
    /// The longest chain of a radio, so that a stream gives it a whole one at a time. 32 datagrams of 1 472 octets
    /// took an ESP32-S31 5.2 ms at the longest seen, its radio's level among them.
    pub const CHAIN: Self = Self {
        frames: 32,
        looks: Looks::Once,
    };
    /// The same for a network that has a hart of its own beside its radio's. While eight datagrams go out the radio
    /// brings a dozen, and a turn that reads eight of them leaves four each time, until one that the air
    /// acknowledged finds no place. A network below its radio's level gains nothing by it, for the radio takes the hart
    /// from it as it brings them.
    pub const CHAIN_ON_ITS_OWN_HART: Self = Self {
        frames: 32,
        looks: Looks::Twice,
    };

    /// The frames, and the commands of a lane.
    pub(crate) const fn frames(self) -> usize {
        self.frames as usize
    }
}

/// Frames one turn publishes, one of video or voice among them: it is not to wait behind a stream.
const TURN_PROMPT: u8 = 8;

/// Whether a frame of `priority` is of video or voice.
///
/// SOURCE: IEEE Std 802.11-2024, Table 10-1: the user priorities of AC_VI are 4 and 5, of AC_VO 6 and 7.
const fn is_prompt(priority: Priority) -> bool {
    priority.number().get() >= 4
}
/// The most received frames, each of the interface's MTU at the most, that a service reads and may
/// copy between two looks for a buffer at its port ([`FramePort::lend`]): eight, and as a turn publishes twice as
/// many at the most; at a look it writes one more. Every turn looks, behind its intake, whether or not anything waits.
///
/// How long that takes is the image's to measure, with what else its program runs on the level: a
/// port that waits for its buffers has a time for it.
pub const FRAMES_BETWEEN_LOOKS: usize = 2 * TURN_FRAMES;
/// What of the waiting the port has not heard of in this turn.
#[derive(Clone, Copy, Debug)]
struct Heard {
    tells: Tells,
    /// The neighbors' writes that it stands for.
    writes: NeighborWrites,
}

impl Heard {
    /// What the port is to be told of now, behind these `writes`: from here on it has heard of it.
    fn tells(&mut self, writes: NeighborWrites) -> Tells {
        let as_before = writes.none_since(self.writes);
        self.writes = writes;
        match core::mem::replace(&mut self.tells, Tells::Firsts) {
            Tells::Firsts if as_before => Tells::Firsts,
            Tells::Firsts | Tells::All => Tells::All,
        }
    }
}

/// What a turn left for the next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Turned {
    /// Nothing a wake does not name: the service waits.
    Wait,
    /// Work no wake names: a budget spent, a block evicted,
    /// a producer's hold or budget freed. The next turn is a full one.
    Full,
    /// Only frames: a budget of intake or publication spent, or a flow left
    /// out after a declining fill. The next turn may take only the frames
    /// ([`Turn::Packets`]).
    Packets,
}

/// Whether a work may go: after a declining fill, the producer's `flow` sits out the turn.
fn sits_in<B>(flow: Option<Flow>) -> impl Fn(&Demand<B>) -> bool {
    move |demand| flow.is_none_or(|flow| demand.ready().flow != Some(flow))
}

/// Which steps a turn takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Turn {
    /// Every step: time, commands, returns, blocks, frames, eviction and
    /// configuration.
    Full,
    /// The frames only, over the same state: intake, offers and
    /// publication, then delivery. Taken only when no control work is
    /// pending ([`Service::control_pending`]).
    Packets,
}

/// How long a wait was, its time included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Waited {
    /// It was over at its first poll.
    Nothing,
    /// It let other tasks run.
    Awhile,
}

/// Whether a turn under pressure got a block back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Relief {
    /// One is free, for the next turn to grant.
    Block,
    /// Nothing was evicted.
    None,
}

/// What one batch of returns did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Returned {
    Nothing,
    /// Something came back, and no socket waits for a block that came home.
    Taken,
    /// A block came home while a socket waits for one.
    Work,
}

/// The lane that stops a service: whoever holds its sender asks once.
pub type StopLane = Queue<(), 1>;

/// What a lending bind answers: the socket, or the refusal with its lanes.
type LendingBind<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const LANE: usize,
    const CREDITS: usize,
    H,
> = Result<
    LendingSocket<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>,
    BindRefused<RestingLendingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>>,
>;

/// Whether a service gives its port blocks to copy into.
#[derive(Clone, Copy, Debug)]
enum Copies<B, const SIZE: usize> {
    None,
    /// Counted toward this group.
    Into(Group<B>, CopyPlaces<SIZE>),
}

/// What a service does when memory runs out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryPolicy {
    /// With a socket waiting for a block and none free, a datagram queued this
    /// long may be evicted: the oldest of the group holding the most, and more
    /// than the waiter's. `None` never evicts. This names pressure and no
    /// deadline: a datagram is only evicted while others wait.
    pub evict_after: Option<Duration>,
}

/// What a look for received frames found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Took {
    Nothing,
    /// Some, and no more waited.
    All,
    /// As many as a look takes: more may wait.
    Full,
}

impl MemoryPolicy {
    pub const KEEP: Self = Self { evict_after: None };
}

/// A service's watch, which its drop ends for good. A cancelled `run` drops no service, so it says
/// nothing.
struct Watching<'a> {
    says: Says<'a>,
    /// The core's change that was said last; `None` once the network's end was.
    seen: Option<u32>,
}

/// A socket the core refused, with its lanes untouched for another try.
#[derive(Debug)]
pub struct BindRefused<T> {
    pub reason: OpenRefused,
    pub lanes: T,
}

/// A socket while it is open: only an open socket is owed blocks, so its
/// close ends what it was owed with it.
struct Open<B> {
    id: SocketId<B>,
    /// Blocks asked for and not yet granted.
    reserving: usize,
}

/// Whether a socket is open in the core.
enum Standing<B> {
    Open(Open<B>),
    /// Its close is asked, and its result did not come.
    Closing(CommandId<B>),
    Closed,
}

impl<B> Standing<B> {
    const fn open(&self) -> Option<&Open<B>> {
        match self {
            Self::Open(open) => Some(open),
            Self::Closing(_) | Self::Closed => None,
        }
    }

    const fn open_mut(&mut self) -> Option<&mut Open<B>> {
        match self {
            Self::Open(open) => Some(open),
            Self::Closing(_) | Self::Closed => None,
        }
    }

    /// Close it by `close`, if it is open.
    fn close(&mut self, close: impl FnOnce(SocketId<B>) -> Option<CommandId<B>>) {
        if let Self::Open(_) = self
            && let Self::Open(Open { id, .. }) = replace(self, Self::Closed)
            && let Some(close) = close(id)
        {
            *self = Self::Closing(close);
        }
    }
}

/// One socket as the service holds it.
struct Bound<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const LANE: usize,
    const CREDITS: usize,
    H,
> {
    side: Served<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>,
    /// What it hears by, and what says that the service ended.
    ending: Ending<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    stands: Standing<B>,
    /// Where the core tells this socket's ends, which outlives its close.
    ends: Ends<B>,
    /// The right to each accepted command's result and the socket's tag of
    /// it, at the command's place in the core: an end the core tells is
    /// matched here by place and generation.
    commands: [Commanded<B, CREDITS>; CREDITS],
    /// Whether its received datagrams flow to its lane.
    delivery: Delivery<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    /// What this socket's reserved blocks count toward.
    group: Group<B>,
}

/// The service's side of a socket's lanes, by what the socket receives in.
enum Served<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const LANE: usize,
    const CREDITS: usize,
    H,
> {
    Copies(&'a mut ServiceSide<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>),
    /// The port's own buffers too.
    Lends(&'a mut LendingService<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>),
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const LANE: usize, const CREDITS: usize, H>
    Served<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>
{
    const fn end(&mut self) -> &mut ServiceSide<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS> {
        match self {
            Self::Copies(end) => end,
            Self::Lends(service) => service.end,
        }
    }
}

/// Whether a bound socket's received datagrams flow to its lane.
enum Delivery<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const LANE: usize,
    const CREDITS: usize,
> {
    Flowing,
    /// A received datagram waits for room in the lane.
    Blocked,
    /// The socket was dropped: its side, which went with that.
    Abandoned(SideOf<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>),
}

/// What a service is made of, for [`Service::place`].
pub struct Opening<'a, 'm, B, const SIZE: usize, const BLOCKS: usize, S, X, L, D, K> {
    /// The right to the brand's core, and its one pool.
    pub brand: CoreBrand<B>,
    pub pool: Pool<'m, B, SIZE, BLOCKS>,
    pub interface: Interface<S>,
    /// The table of connections: [`NoTcp`] for none.
    pub tcp: X,
    pub memory: MemoryPolicy,
    pub turn: LongestTurn,
    pub stop: Receiver<'a, (), 1>,
    /// The local producer, a [`Producer`]: `()` for none.
    pub producer: L,
    /// `()` for none.
    pub diagnostics: D,
    /// The service's ends of the TCP seats ([`Seats::open`]): `()` for none.
    pub seats: K,
}

/// The network's task. `L` is its local producer: `()` for none, at no
/// cost, or a [`Producer`] ([`Service::with_producer`]). `D` are its
/// switchable diagnostics: `()` for none, at no cost, or an image's
/// ([`Service::with_diagnostics`]).
pub struct Service<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS> = (),
    D = (),
    S = NoServer,
    X = NoTcp,
    K = (),
> {
    owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, L::Tag, S, X>,
    /// Its TCP seats: `()` for none, at no cost, or [`Seats`]
    /// ([`Service::with_streams`]).
    seats: K,
    bound: [Option<Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>>; SOCKETS],
    stop: Receiver<'a, (), 1>,
    /// The socket after the last one given a block: all wait in turn when
    /// blocks run out.
    next_block: Index<SOCKETS>,
    memory: MemoryPolicy,
    longest: LongestTurn,
    copies: Copies<B, SIZE>,
    /// When the oldest possible victim may go, under pressure.
    pressure_at: Option<Instant>,
    local: L,
    /// Where the interface's address is published, and the core's count of
    /// changes at the last publication.
    watch: Option<Watching<'a>>,
    diagnostics: D,
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    S: Serves,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        (),
        (),
        S,
    >
{
    /// Own `owner`, with no local producer. A service keeps its owners, so a cancelled
    /// [`Self::run`] loses none, and [`Self::end`] ends what is open in its place. Dropping
    /// a service is the end of the whole network: its
    /// pool and brand go, and waiting sockets and observers end.
    pub const fn new(
        owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, (), S>,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
    ) -> Self {
        Self::build(owner, memory, stop, (), ())
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    S: Serves,
    X: Connects<'m, B, SIZE>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        (),
        (),
        S,
        X,
        Seats<'a, 'm, B, SIZE>,
    >
{
    /// As [`Self::new`], with the seats of `seats` ([`Seats::open`]), whose
    /// connections lie in `owner`'s table.
    ///
    /// The type says nothing of how many there are, so an image's networks
    /// are of one, and its code there once: with
    /// [`NoSeats`](crate::NoSeats) over
    /// [`NoConnections`](oer_protocols_network_core::NoConnections) one is
    /// without TCP.
    pub fn with_streams<W: Plan<SEATS>, const SEATS: usize>(
        owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, (), S, X>,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        kept: Kept<B, W, SEATS>,
        seats: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS>,
    ) -> (Self, [Seat<'a, 'm, B, SIZE>; SEATS]) {
        let (seats, given) = Seats::open(kept, seats);
        (Self::build(owner, memory, stop, (), seats), given)
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS>,
    D: Diagnostics,
    S: Serves,
    X: Connects<'m, B, SIZE>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        Seats<'a, 'm, B, SIZE>,
    >
{
    /// Listen on a port for `seats`: they are servers from here on, and the
    /// port is listened on until the last of them is dropped. A connection
    /// that comes while none of them asks waits in the core.
    ///
    /// # Errors
    /// [`NotListening`], with the seats.
    pub fn listen<const N: usize>(
        &mut self,
        listen: Listen,
        seats: [Seat<'a, 'm, B, SIZE>; N],
    ) -> Listens<'a, 'm, B, SIZE, N> {
        self.seats.listen(&mut self.owner, listen, seats)
    }

    /// A seat that was dropped, for [`Seat::client`] or [`Self::listen`] again, with the share of
    /// the kept blocks that it had. `None` while no turn has heard of one.
    pub fn take_seat(&mut self) -> Option<Seat<'a, 'm, B, SIZE>> {
        self.seats.take_seat()
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    Q: Produce,
    S: Serves,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        Producer<'a, B, Q, CREDITS>,
        (),
        S,
    >
{
    /// As [`Self::new`], with `producer`, owned by value, which the service
    /// calls in its own turns once [`Self::bind_local`] gave it a socket.
    /// `end` is the image's flag that an end of the network sets,
    /// after every outcome its producer hears, and a drop of the service, with
    /// nothing called.
    pub const fn with_producer(
        owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, Q::Tag, S>,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        producer: Q,
        end: &'a LocalEnd,
    ) -> Self {
        Self::build(owner, memory, stop, Producer::new(producer, end), ())
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    Q: Produce,
    D,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    K: Seating<'m, B, SIZE, X>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        Producer<'a, B, Q, CREDITS>,
        D,
        S,
        X,
        K,
    >
{
    /// Open the producer's socket on `port`, whose datagrams carry `dscp`. It
    /// only sends: a datagram for its port is dropped before any block. A
    /// refusal changes nothing.
    ///
    /// # Errors
    /// [`LocalRefused`].
    pub fn bind_local(&mut self, port: u16, dscp: Dscp) -> Result<(), LocalRefused> {
        if self.local.bound() {
            return Err(LocalRefused::Bound);
        }
        let socket = self
            .owner
            .open_local(port, dscp)
            .map_err(LocalRefused::Open)?;
        self.local.bind(socket);
        Ok(())
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS>,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    K: Seating<'m, B, SIZE, X>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        (),
        S,
        X,
        K,
    >
{
    const fn build(
        owner: NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            L::Tag,
            S,
            X,
        >,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        local: L,
        seats: K,
    ) -> Self {
        Self {
            owner,
            seats,
            bound: [const { None }; SOCKETS],
            stop,
            next_block: Index::FIRST,
            memory,
            longest: LongestTurn::CHAIN,
            copies: Copies::None,
            pressure_at: None,
            local,
            watch: None,
            diagnostics: (),
        }
    }

    /// As it is, counting into `diagnostics`, which it asks whether to at
    /// each turn and each pass of the wait that takes returns (see
    /// [`Diagnostics`]).
    #[inline(always)]
    pub fn with_diagnostics<D: Diagnostics>(
        self,
        diagnostics: D,
    ) -> Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    > {
        let Self {
            owner,
            seats,
            bound,
            stop,
            next_block,
            memory,
            longest,
            copies,
            pressure_at,
            local,
            watch,
            diagnostics: (),
        } = self;
        Service {
            owner,
            seats,
            bound,
            stop,
            next_block,
            memory,
            longest,
            copies,
            pressure_at,
            local,
            watch,
            diagnostics,
        }
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    L: Producers<B, CREDITS>,
    D: Diagnostics,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    K: Seating<'m, B, SIZE, X>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >
{
    /// The service of `opening`, made in `place`, where it stays: an image's, in
    /// a static, whose task runs it.
    ///
    /// It is the executor's it was made for: neither it nor a reference to it
    /// goes to another.
    ///
    /// ```compile_fail,E0277
    /// use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};
    /// use oer_protocols_network_core::ImageNetwork;
    /// use oer_protocols_network_runtime::Service;
    /// type Net<P> = Service<'static, 'static, ImageNetwork<()>, 256, 1, 1, 1, 1, 1, 1, 1, P>;
    /// fn takes<T: Send>() {}
    /// fn task<P: FramePort + FrameSource<Held: Send> + Send + 'static>() {
    ///     takes::<&'static mut Net<P>>();
    /// }
    /// ```
    ///
    /// Its own executor takes it:
    ///
    /// ```
    /// use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};
    /// use oer_protocols_network_core::ImageNetwork;
    /// use oer_protocols_network_runtime::Service;
    /// type Net<P> = Service<'static, 'static, ImageNetwork<()>, 256, 1, 1, 1, 1, 1, 1, 1, P>;
    /// fn takes<T>() {}
    /// fn task<P: FramePort + FrameSource<Held: Send> + Send + 'static>() {
    ///     takes::<&'static mut Net<P>>();
    /// }
    /// ```
    #[inline]
    pub fn place<'p>(
        place: &'p mut MaybeUninit<Self>,
        opening: Opening<'a, 'm, B, SIZE, BLOCKS, S, X, L, D, K>,
    ) -> &'p mut Self {
        Self::made(place, opening, NetworkOwner::with_tcp, None)
    }

    /// [`Self::place`] of a network that is born with the socket of `W`, which has `lanes` and
    /// whose received data counts toward `group`. Nothing of it can be refused: a new core has no
    /// other socket, and the build compared the rest ([`Birth`]).
    #[inline]
    pub fn place_with<'p, W: Birth<SEATS>, const SEATS: usize>(
        place: &'p mut MaybeUninit<Self>,
        mut opening: Opening<'a, 'm, B, SIZE, BLOCKS, S, X, L, D, K>,
        group: Group<B>,
        lanes: RestingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    ) -> (&'p mut Self, Socket<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>) {
        let Datagrams { port, dscp } = const { socket::<W, S, SEATS, SOCKETS>() };
        let (first, id) = opening.brand.socket(port, dscp, group);
        let (socket, service, ending) = lanes.wakes();
        let bound = Bound::open(id, group, Served::Copies(service), ending);
        let service = Self::made(
            place,
            opening,
            |brand, interface, pool, tcp| {
                NetworkOwner::with_first(brand, interface, pool, tcp, first)
            },
            Some(bound),
        );
        (service, socket)
    }

    /// The service whose core `owner` makes, `first` in its first place.
    #[inline(always)]
    fn made<'p>(
        place: &'p mut MaybeUninit<Self>,
        opening: Opening<'a, 'm, B, SIZE, BLOCKS, S, X, L, D, K>,
        owner: impl FnOnce(
            CoreBrand<B>,
            Interface<S>,
            Pool<'m, B, SIZE, BLOCKS>,
            X,
        ) -> NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            L::Tag,
            S,
            X,
        >,
        first: Option<Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>>,
    ) -> &'p mut Self {
        let Opening {
            brand,
            pool,
            interface,
            tcp,
            memory,
            turn,
            stop,
            producer,
            diagnostics,
            seats,
        } = opening;
        let mut first = first.into_iter();
        place.write(Self {
            owner: owner(brand, interface, pool, tcp),
            seats,
            bound: core::array::from_fn(|_| first.next()),
            stop,
            next_block: Index::FIRST,
            memory,
            longest: turn,
            copies: Copies::None,
            pressure_at: None,
            local: producer,
            watch: None,
            diagnostics,
        })
    }

    /// A turn's bound of its own, for a service that no [`Opening`] made.
    #[cfg(test)]
    pub(crate) fn turns_for(&mut self, longest: LongestTurn) {
        self.longest = longest;
    }

    /// Say the interface's address in `watch` from now on: at once, then at the
    /// end of each turn that changed it, and that it is gone at the network's
    /// end; the next run says it again. A service has one watch: another ends the one before.
    pub fn watch(&mut self, watch: &'a mut ConfigurationWatch) -> Watch<'a> {
        let (says, watch) = watch.begin(self.owner.configuration());
        self.watch = Some(Watching {
            says,
            seen: Some(self.owner.configuration_changes()),
        });
        watch
    }

    /// Say the address if the turn changed it.
    fn publish_configuration(&mut self) {
        let changes = Some(self.owner.configuration_changes());
        if let Some(Watching { says, seen }) = &mut self.watch
            && *seen != changes
        {
            *seen = changes;
            says.say(self.owner.configuration());
        }
    }

    /// Take home what was let go, as one batch.
    fn take_returns(&mut self, tally: &mut Tally<D>) -> Returned {
        Self::returns_of(self.owner.pool(), &self.bound, tally)
    }

    /// The service's return servicing: take the blocks and the loans that were let go into the
    /// pool's accounts. It runs no command,
    /// reads no frame, chooses nothing and builds nothing. A block that came
    /// home while a socket waits for one is work, which a turn grants. While
    /// `tally` is on, a batch that took something counts, with the blocks it
    /// brought home and the loans it gave back.
    fn returns_of(
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
        bound: &[Option<Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>>; SOCKETS],
        tally: &mut Tally<D>,
    ) -> Returned {
        let blocks = pool.take_home();
        let credits = pool.loans().take_back();
        if blocks == 0 && credits == 0 {
            return Returned::Nothing;
        }
        tally.note(|counts| {
            counts.return_batches = counts.return_batches.wrapping_add(1);
            counts.blocks_returned = counts
                .blocks_returned
                .wrapping_add(u32::try_from(blocks).unwrap_or(u32::MAX));
            counts.credits_restored = counts
                .credits_restored
                .wrapping_add(u32::try_from(credits).unwrap_or(u32::MAX));
        });
        if blocks != 0 && bound.iter().flatten().any(Bound::waiting) {
            Returned::Work
        } else {
            Returned::Taken
        }
    }

    /// Open a socket on `port`, and give the application its end: a socket
    /// exists only once its service holds the other. A refusal changes nothing.
    ///
    /// # Errors
    /// [`BindRefused`], with `lanes`.
    pub fn bind(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        lanes: RestingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    ) -> Result<
        Socket<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
        BindRefused<RestingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>>,
    > {
        let Some(place) = self.bound.iter_mut().find(|place| place.is_none()) else {
            return Err(BindRefused {
                reason: OpenRefused::NoSocket,
                lanes,
            });
        };
        let id = match self.owner.open_in(port, dscp, group) {
            Ok(id) => id,
            Err(reason) => return Err(BindRefused { reason, lanes }),
        };
        let (socket, service, ending) = lanes.wakes();
        *place = Some(Bound::open(id, group, Served::Copies(service), ending));
        Ok(socket)
    }

    /// Lend from `buffers` of the port's own, of which `reserve` stay the
    /// port's, for the frames on their way: [`Loans::pool`], whose account
    /// outlives this service with its pool.
    ///
    /// # Errors
    /// [`LoansRefused`]; what was set stays.
    ///
    /// [`Loans::pool`]: oer_protocols_network_core::Loans::pool
    pub fn lend_from(&mut self, buffers: usize, reserve: usize) -> Result<(), LoansRefused> {
        self.owner.pool().loans().pool(buffers, reserve)
    }

    /// Open a socket on `port` that receives in the port's own buffers, with
    /// a credit of `CREDIT` loans from the pool's account, and give the
    /// application its end. The lane holds every loan the credit allows, so
    /// `CREDIT` is checked against it when this compiles; the account checks
    /// it against the pool here. A refusal changes nothing.
    ///
    /// # Errors
    /// [`BindRefused`], with `lanes`: [`OpenRefused::Loans`] when the
    /// account cannot hold the credit.
    pub fn bind_lending<const CREDIT: usize>(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        lanes: RestingLendingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>,
    ) -> LendingBind<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held> {
        const {
            if CREDIT == 0 || CREDIT > LANE {
                panic!("a lending socket's credit is at least one, and its lane holds it");
            }
        };
        let Some(place) = self.bound.iter_mut().find(|place| place.is_none()) else {
            return Err(BindRefused {
                reason: OpenRefused::NoSocket,
                lanes,
            });
        };
        let id = match self.owner.open_lending(port, dscp, group, CREDIT) {
            Ok(id) => id,
            Err(reason) => return Err(BindRefused { reason, lanes }),
        };
        let (socket, service, ending) = lanes.wakes();
        *place = Some(Bound::open(id, group, Served::Lends(service), ending));
        Ok(socket)
    }

    /// The lanes of a socket that was dropped, for the next [`Self::bind`], and with them its place
    /// here. `None` while there is no such socket: a turn has to hear that it was dropped, its close
    /// and its commands have to end, and their observers have to read the results or give them up.
    pub fn take_lanes(&mut self) -> Option<RestingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>> {
        self.hears_drops();
        let place = self.bound.iter_mut().find(|place| {
            matches!(place, Some(bound) if matches!(bound.side, Served::Copies(_)) && bound.rests())
        })?;
        match place.take() {
            Some(Bound {
                side: Served::Copies(service),
                delivery: Delivery::Abandoned(side),
                ending,
                ..
            }) => Some(RestingLanes::again(side, service, ending)),
            _ => None,
        }
    }

    /// [`Self::take_lanes`] of a lending socket, for the next [`Self::bind_lending`]. A datagram
    /// that is still lent holds none of it.
    pub fn take_lending_lanes(
        &mut self,
    ) -> Option<RestingLendingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>> {
        self.hears_drops();
        let place = self.bound.iter_mut().find(|place| {
            matches!(place, Some(bound) if matches!(bound.side, Served::Lends(_)) && bound.rests())
        })?;
        match place.take() {
            Some(Bound {
                side: Served::Lends(service),
                delivery: Delivery::Abandoned(side),
                ending,
                ..
            }) => Some(RestingLendingLanes::again(side, service, ending)),
            _ => None,
        }
    }

    /// Serve over `port` until a stop is asked. This only drives the service, so its end, by a stop
    /// or a cancellation, leaves all as a wait left it: `run` may start again, over the same port or
    /// another, or [`Self::end`] ends what is open. Between two runs nobody reads the port.
    /// `events` hears the core's drops and the service's turns ([`ServiceEvent`]).
    pub async fn run<T: Timer>(
        &mut self,
        port: &mut P,
        clock: &T,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
    ) {
        // Whether the last turn left only frames.
        let mut only_frames = false;
        // This port has heard of nothing yet.
        let mut tells = Tells::All;
        loop {
            if self.stop.try_receive().is_some() {
                return;
            }
            let now = clock.now();
            let kind = if only_frames && !self.control_pending(now) {
                Turn::Packets
            } else {
                Turn::Full
            };
            let turned = self.turn(port, now, (kind, tells), events);
            tells = Tells::Firsts;
            only_frames = turned == Turned::Packets;
            if turned != Turned::Wait {
                // The turn left work no wake will name: the next turn
                // takes it, once the executor had its turn.
                report(events, || ServiceEvent::Yielded);
                yield_now().await;
            } else if self.wait(port, clock, events).await == Waited::Nothing {
                // The wait was over at its first poll, by work or by a time
                // already due: no turn follows another within the same poll,
                // and a source that says it is ready for good cannot hold
                // the executor.
                report(events, || ServiceEvent::Yielded);
                yield_now().await;
            } else {
                // The wait waited: the next turn follows its wake.
            }
        }
    }

    /// One bounded pass over everything: whether it left work for the next turn that no wake names. Every exit goes
    /// through its one epilogue, which hands every known result to its
    /// client, so at an await each open work truly was not published.
    fn turn(
        &mut self,
        port: &mut P,
        now: Instant,
        (kind, mut tells): (Turn, Tells),
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
    ) -> Turned {
        // What only frames leave, and what more than frames leaves.
        let mut packets = false;
        let mut again = false;
        let mut tally = Tally::turn(&mut self.diagnostics);
        report(events, || ServiceEvent::TurnBegan);
        if kind == Turn::Packets {
            report(events, || ServiceEvent::PacketTurn);
        }
        // What the turn itself lets go it finds by itself.
        self.owner.pool().homecoming().hush();
        // What the last turn left out had its buffer, and none since.
        if self.local.turn_begins() == Part::Out {
            tells = Tells::All;
        }
        // A link that changed ends what was prepared for the old one: every
        // turn sees it before a frame moves.
        if self.owner.observe_link(port, now) == LinkNews::Changed {
            tells = Tells::All;
        }
        let mut heard = Heard {
            tells,
            writes: self.owner.neighbor_writes(),
        };
        if kind == Turn::Full {
            self.owner.tick(port, now, events);
            for index in Index::every() {
                self.commands(port, now, index, events);
            }
            self.seats.hears(now, &mut self.owner, events);
        }
        tally.stage(Stage::Intake, &mut self.diagnostics);
        // Lent memory coming back is the frames' own: every turn takes it.
        self.take_returns(&mut tally);
        if kind == Turn::Full {
            self.give_blocks();
        }
        // A port that never copies is asked for nothing.
        if const { P::CopyPlace::OCTETS != 0 }
            && let Copies::Into(group, right) = self.copies
        {
            self.owner.give_places(port, group, right);
        }
        tally.stage(Stage::Returns, &mut self.diagnostics);
        let mut took = self.take_in(port, now, events, &mut tally);
        tally.stage(Stage::Receive, &mut self.diagnostics);
        let mut telling = Telling {
            owner: &mut self.owner,
            port,
        };
        self.local.offers(now, &mut telling, events, tally.steps());
        let end = self.publish((port, &mut took, &mut heard), now, events, &mut tally);
        packets |= took == Took::Full;
        // More may be ready past the budget; a declining fill kept the
        // producer's flow out of the rest of this turn only.
        packets |= end == PublishEnd::Budget || self.local.filtered().is_some();
        tally.stage(Stage::Publish, &mut self.diagnostics);
        // Eviction ends commands too, so it comes before the delivery: the
        // epilogue's delivery is the turn's last step that can learn a result.
        if kind == Turn::Full {
            // An evicted block is granted by the next turn.
            again |= self.relieve(now) == Relief::Block;
        }
        self.deliver(events, &tally);
        // What the delivery freed may release the producer's hold or budget,
        // which no wake of its own names: more frames.
        packets |= self.local.next_offers(&self.owner) == NextOffers::Now;
        if kind == Turn::Full {
            self.publish_configuration();
        }
        self.turn_ended(events);
        tally.stage(Stage::Settle, &mut self.diagnostics);
        tally.end(&mut self.diagnostics);
        if again {
            Turned::Full
        } else if packets {
            Turned::Packets
        } else {
            Turned::Wait
        }
    }

    /// Whether control work is pending that a packet turn would leave, each
    /// a step only the full turn takes: a socket's request or abandon (its
    /// commands), a due time of the core, the producer or the pool's
    /// pressure (the tick, the offers' deadline, the eviction's age), a
    /// socket owed a block (its grant, or with none free its eviction) and
    /// a configuration not yet published. Read from each source's own head,
    /// once a turn.
    fn control_pending(&self, now: Instant) -> bool {
        let due = [
            self.owner.poll_deadline(),
            self.pressure_at,
            self.local.deadline(),
        ]
        .into_iter()
        .flatten()
        .any(|at| at <= now);
        let unpublished = self
            .watch
            .as_ref()
            .is_some_and(|watching| watching.seen != Some(self.owner.configuration_changes()));
        due || unpublished
            || self.seats.said() == Words::Some
            || self.bound.iter().flatten().any(|bound| {
                bound.waiting()
                    || !bound.ending.0.requests.is_empty()
                    || !bound.ending.0.last.is_out()
            })
    }

    /// Hand a lent datagram to its socket, or say why not: its buffer then
    /// goes back to the port, and its loan to the account.
    fn lend(
        &mut self,
        datagram: LentDatagram<'m, B, P::Held>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let flow = datagram.flow;
        // A dropped socket is not open.
        let end = self.bound.iter_mut().flatten().find_map(|bound| {
            let open = bound.stands.open()?;
            match &bound.side {
                Served::Lends(service) if open.id.flow() == flow => Some(&service.lent),
                Served::Lends(_) | Served::Copies(_) => None,
            }
        });
        match end {
            Some(end) => {
                if end.lend(datagram.into()).is_err() {
                    report(events, || NetEvent::LentLaneFull);
                }
            }
            // The core lends only to an open lending socket, which a lending
            // bind holds here.
            None => {
                let LentDatagram { frame, loan, .. } = datagram;
                drop(frame);
                drop(loan);
                report(events, || NetEvent::NoSocket);
            }
        }
    }

    /// The turn's epilogue: hand every result the core knows to its client,
    /// the channel sockets' places and the producer alike.
    fn deliver(&mut self, events: &mut impl EventSink<ServiceEvent>, tally: &Tally<D>) {
        for bound in self.bound.iter_mut().flatten() {
            bound.hand_back(&mut self.owner, tally.steps());
        }
        self.local.deliver(&mut self.owner, events, tally.steps());
    }

    /// Tell `events` what was free when the turn ended.
    fn turn_ended(&mut self, events: &mut impl EventSink<ServiceEvent>) {
        seen(events, || {
            let blocks = if self.owner.pool().free_for(Group::shared()) != 0 {
                Blocks::Free
            } else {
                Blocks::Exhausted
            };
            let credits_free = self
                .bound
                .iter()
                .flatten()
                .filter(|bound| bound.stands.open().is_some())
                .all(|bound| bound.ending.0.credits.any_free());
            let loans = self.owner.pool().loans().outstanding();
            let credits = if credits_free {
                Credits::Free
            } else {
                Credits::Exhausted
            };
            Some(ServiceEvent::TurnEnded(TurnEnd {
                blocks,
                credits,
                loans,
            }))
        });
    }

    /// With none free and a socket waiting, evict the oldest queued datagram
    /// old enough, counted to the group holding the most, and more than the
    /// waiter's.
    fn relieve(&mut self, now: Instant) -> Relief {
        self.pressure_at = None;
        let Some(after) = self.memory.evict_after else {
            return Relief::None;
        };
        // What is free may still be the streams' own.
        if self.owner.pool().free_for(Group::shared()) != 0 {
            return Relief::None;
        }
        self.relieve_full(now, after)
    }

    /// [`Self::relieve`] once the pool has no free block: rare, and apart
    /// from the turn's own path.
    #[cold]
    #[inline(never)]
    fn relieve_full(&mut self, now: Instant, after: Duration) -> Relief {
        let pool = &*self.owner.pool();
        // The pool's accounts, not the sockets': a group holds blocks with or
        // without a socket here.
        let Some((source, most)) = pool.heaviest() else {
            return Relief::None;
        };
        let waiter = self.bound.iter().flatten().any(|socket| {
            socket.waiting()
                && socket.group != source
                && pool.held(socket.group) < most
                && pool.below_limit(socket.group) != 0
        });
        if !waiter {
            return Relief::None;
        }
        let oldest = self
            .owner
            .queued()
            .filter(|queued| queued.group == source)
            .min_by_key(|queued| queued.since);
        let Some(oldest) = oldest else {
            return Relief::None;
        };
        let due = oldest.since.saturating_add(after);
        if due > now {
            self.pressure_at = Some(due);
            return Relief::None;
        }
        match self.owner.evict(oldest, Eviction::MemoryPressure) {
            Evicted::TakenBack => Relief::Block,
            Evicted::NotQueued => Relief::None,
        }
    }

    // Each socket's commands, rare beside the frames: apart from the turn's
    // own path.
    #[inline(never)]
    fn commands(
        &mut self,
        port: &mut P,
        now: Instant,
        index: Index<SOCKETS>,
        events: &mut impl EventSink<ServiceEvent>,
    ) {
        let Some(bound) = index.slot(&mut self.bound) else {
            return;
        };
        if let Some(side) = bound.ending.0.last.take() {
            bound.abort(side, &mut self.owner);
            return;
        }
        let mut spent = true;
        // Whom the port lends a buffer for since a send of this batch.
        let mut raised = None;
        for _ in 0..self.longest.frames() {
            let Some(request) = bound.ending.0.requests.try_receive() else {
                spent = false;
                break;
            };
            report(events, || ServiceEvent::Took(request.kind()));
            match request {
                // Demand only: each block is granted on its own, and counts
                // toward the group when it is.
                Request::Reserve(batch) => {
                    if let Some(open) = bound.stands.open_mut() {
                        open.reserving = open.reserving.saturating_add(batch.blocks());
                    }
                }
                Request::Send { tag, remote, block } => {
                    let Some(Open { id: socket, .. }) = bound.stands.open() else {
                        bound.unsent(tag, Sent::Ended(Outcome::Closed));
                        continue;
                    };
                    match self.owner.send(now, socket, remote, block) {
                        Ok(command) => {
                            let work = command.work();
                            if let Some(place) = work.place() {
                                *place.slot(&mut bound.commands) = Commanded::Runs(command, tag);
                            }
                            if raised != Some(remote) {
                                let told = self.owner.tell(port, now, socket, work);
                                raised = (told == Told::Raised).then_some(remote);
                            }
                        }
                        Err(refused) => {
                            bound.unsent(tag, Sent::Refused(refused.reason));
                        }
                    }
                }
                // What the socket was owed ends with it; what it was
                // granted stays its own.
                Request::Close => {
                    if bound.stands.open().is_some() {
                        bound.stands.close(|id| self.owner.close(id).ok());
                        if let Standing::Closed = bound.stands {
                            bound.closed();
                        }
                    }
                }
            }
        }
        seen(events, || {
            (spent && !bound.ending.0.requests.is_empty()).then_some(ServiceEvent::BudgetSpent)
        });
    }

    /// Give waiting sockets a block each: the group holding least first, and
    /// in turn within a group, each block starting after the last one served.
    /// Each block is chosen anew, so how many a socket asked for gives it no
    /// place ahead of another. It goes on by the
    /// blocks given, so it ends whatever the pool's counts promise.
    fn give_blocks(&mut self) {
        while self.owner.pool().free() != 0 {
            // Each block from the cursor the last grant moved: sockets of
            // one group take turns within a pass too, however much one asks.
            let first = self.next_block;
            let pool = self.owner.pool();
            let pool = &*pool;
            let bound = &self.bound;
            let next = (0..SOCKETS)
                .filter_map(|offset| {
                    let index = first.advance(offset);
                    let socket = index.entry(bound).as_ref()?;
                    (socket.waiting() && pool.free_for(socket.group) != 0).then_some((
                        pool.held(socket.group),
                        offset,
                        index,
                    ))
                })
                .min_by_key(|(held, offset, _)| (*held, *offset));
            let Some((_, _, index)) = next else {
                break;
            };
            let Some(bound) = index.slot(&mut self.bound) else {
                break;
            };
            let Granted::Block = bound.reserve(self.owner.pool()) else {
                break;
            };
            self.next_block = index.advance(1);
        }
    }

    /// Look for received frames, and read as many as a look takes. What came for the seats goes to them, so that the
    /// window it opens is told by this turn's frames.
    fn take_in(
        &mut self,
        port: &mut P,
        now: Instant,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
        tally: &mut Tally<D>,
    ) -> Took {
        let mut took = Took::Nothing;
        for left in (0..TURN_FRAMES).rev() {
            match self.owner.take_frame(port, now, events, tally.steps()) {
                Intake::Empty => break,
                Intake::Read => {}
                Intake::Lent(datagram) => self.lend(datagram, events),
            }
            report(events, || ServiceEvent::FrameTaken);
            took = if left == 0 { Took::Full } else { Took::All };
        }
        seen(events, || {
            (took == Took::Full).then_some(ServiceEvent::IntakeFull)
        });
        self.seats.tells(&mut self.owner);
        took
    }

    /// Raise the ready work at the port, then fill each buffer that it lends, with the first the
    /// core lists of those that the buffer is for, until it lends none or the turn's budget of
    /// frames is spent. Which link and which priority goes next is the port's to choose, and among
    /// what one buffer is for control goes
    /// first, then the sockets in turn from the one whose turn it is. No await falls between a
    /// buffer and
    /// its answer, so no cancellation can leave one unanswered. A buffer for what no longer waits
    /// goes back unused.
    ///
    /// Behind each [`TURN_FRAMES`] it looks for received frames, once or twice ([`LongestTurn`]), which `took` says of; where some came, all that may
    /// go is raised anew, since what is owed for them goes first.
    #[inline(never)]
    fn publish(
        &mut self,
        (port, took, heard): (&mut P, &mut Took, &mut Heard),
        now: Instant,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
        tally: &mut Tally<D>,
    ) -> PublishEnd {
        let mut moved = false;
        let mut frames = 0_usize;
        let mut next = self.raise(port, now, heard, tally);
        let mut most = self.longest.frames();
        let mut looks_at = TURN_FRAMES;
        let end = loop {
            if frames >= most {
                break if next.is_some() {
                    PublishEnd::Budget
                } else {
                    PublishEnd::Chose
                };
            }
            let mut waits = next.is_some();
            // The port's other buffers are for what lies in a lane, which the next turn takes.
            if !waits && self.bound.iter().flatten().any(|bound| bound.lies() != 0) {
                break PublishEnd::Chose;
            }
            if waits && frames >= looks_at {
                looks_at = looks_at.saturating_add(TURN_FRAMES);
                *took = self.take_in(port, now, events, tally);
                if (self.longest.looks, *took) == (Looks::Twice, Took::Full) {
                    *took = match self.take_in(port, now, events, tally) {
                        Took::Nothing => Took::All,
                        more => more,
                    };
                }
                if *took != Took::Nothing {
                    next = self.raise(port, now, heard, tally);
                    waits = next.is_some();
                }
            }
            let filtered = self.local.filtered();
            let local = &mut self.local;
            let fill = |work, tag, data: &mut Payload<'_>| local.fill(now, work, tag, data);
            let bound = &self.bound;
            let behind = |flow| {
                let of_it = |bound: &&Bound<'_, '_, _, _, _, _, _, _>| {
                    bound
                        .stands
                        .open()
                        .is_some_and(|open| open.id.flow() == flow)
                };
                bound.iter().flatten().find(of_it).map_or(0, Bound::lies)
            };
            match self.owner.publish(
                port,
                now,
                &mut next,
                fill,
                (sits_in(filtered), behind),
                tally.steps(),
            ) {
                Ok(transmitted) => {
                    moved = true;
                    frames = frames.saturating_add(1);
                    if is_prompt(P::priority(transmitted.dscp)) {
                        most = most.min(usize::from(TURN_PROMPT));
                    }
                    report(events, || ServiceEvent::Accepted);
                    // The datagram's one outcome is its producer's now.
                    if let Some((work, tag)) = transmitted.ended {
                        self.local.accepted(work, tag);
                    }
                }
                Err(Unsent::NoBuffer) if waits => break PublishEnd::NoBuffer,
                Err(Unsent::NoBuffer) => break PublishEnd::Chose,
                // The buffer that was lent for it cleared the port's bit: the next may be behind
                // another one.
                Err(Unsent::NothingWaits) => {}
                // Its work ended, or is another now, and the buffer went back: what waits behind it
                // is raised anew.
                Err(Unsent::Stale | Unsent::SlotTooShort | Unsent::Nowhere) => {
                    frames = frames.saturating_add(1);
                    heard.tells = Tells::All;
                    next = self.raise(port, now, heard, tally);
                }
                // One declining fill a turn: the producer's flow is out of the
                // rest of it, so its declines never stop another's work.
                Err(Unsent::Declined) => {
                    frames = frames.saturating_add(1);
                    report(events, || ServiceEvent::Local(LocalEvent::Declined));
                    self.local.declined();
                    heard.tells = Tells::All;
                    next = self.raise(port, now, heard, tally);
                }
            }
        };
        report(events, || ServiceEvent::Published(end));
        if moved {
            port.flush();
        }
        end
    }

    /// Tell the port of what may go and it has not heard of, and give the first of all that may.
    fn raise(
        &mut self,
        port: &mut P,
        now: Instant,
        heard: &mut Heard,
        tally: &mut Tally<D>,
    ) -> Option<Grant<B>> {
        if self.owner.link_news(port) == LinkNews::Changed {
            heard.tells = Tells::All;
        }
        let tells = heard.tells(self.owner.neighbor_writes());
        let goes = sits_in(self.local.filtered());
        self.owner.raise(port, now, (tells, goes), tally.steps())
    }

    /// Wait for anything to do: the port, a lane, the producer, a stop or a
    /// time ends this. Returns do not: a pass that finds them takes them as
    /// one batch ([`Self::returns_of`]) and waits on, unless a block came
    /// home for a socket that waits for one. Each pass registers every source
    /// and reads its readiness from that registration ([`PortWakes::register`],
    /// [`Produce::register`](crate::Produce::register)), so what comes between
    /// is missed by neither, and ordinary work is known apart from returns. A
    /// pass with nothing ready waits on, whatever woke it.
    async fn wait<T: Timer>(
        &mut self,
        port: &mut P,
        clock: &T,
        events: &mut impl EventSink<ServiceEvent>,
    ) -> Waited {
        let deadline = [
            self.owner.poll_deadline(),
            self.pressure_at,
            self.local.deadline(),
        ]
        .into_iter()
        .flatten()
        .min();
        let Self {
            owner,
            bound,
            stop,
            local,
            diagnostics,
            seats,
            ..
        } = self;
        let ready = poll_fn(|cx| {
            let mut ready = {
                // Made for this one poll.
                pinned!(stopped = stop.ready());
                stopped.poll(cx)
            }
            .is_ready();
            ready |= port.register(cx).is_ready();
            ready |= local.register(cx, events).is_ready();
            ready |= seats.poll(cx).is_ready();
            for bound in bound.iter_mut().flatten() {
                ready |= bound.poll_lanes(cx).is_ready();
            }
            if owner.pool().homecoming().poll(cx).is_ready() {
                let mut tally = Tally::begin(diagnostics);
                let taken = Self::returns_of(owner.pool(), bound, &mut tally);
                tally.stage(Stage::Waiting, diagnostics);
                tally.end(diagnostics);
                let work = taken == Returned::Work;
                report(events, || ServiceEvent::Returned { work });
                ready |= work;
            }
            report(events, || ServiceEvent::Waited { ready });
            if ready {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        });
        pinned!(mut wait = async {
            match deadline {
                Some(deadline) => {
                    let _first = select(ready, clock.wait_until(deadline)).await;
                }
                None => ready.await,
            }
        });
        let mut polls = 0_u32;
        // `Ready` is handed on, so `wait` is not polled after its end.
        poll_fn(|cx| {
            polls = polls.saturating_add(1);
            wait.as_mut().poll(cx)
        })
        .await;
        if polls == 1 {
            Waited::Nothing
        } else {
            Waited::Awhile
        }
    }

    /// Give the port blocks of `group` to copy received packets into, where it cannot lend, from the
    /// next turn on: as many as it has cells for, and never the pool's last.
    ///
    /// Without this it has none, and a frame that cannot be lent is refused.
    pub const fn copy_into(&mut self, group: Group<B>, right: CopyPlaces<SIZE>) {
        self.copies = Copies::Into(group, right);
    }

    /// Give `port` no more blocks to copy into, and wait until it has given back every one: those
    /// that lie with it empty, and those with a frame, which nobody reads any more. Who takes the
    /// port down asks this; a network that ends leaves them with it. It ends at
    /// once where the port has none, whether its radio runs or is gone. A later run gives none
    /// either, until [`Self::copy_into`].
    ///
    /// Dropped, it has lost nothing: what came home is in the pool, and it may be asked again.
    pub async fn recall(&mut self, port: &mut P) {
        self.copies = Copies::None;
        let pool = self.owner.pool();
        poll_fn(|cx| {
            port.poll_home(cx, |place| {
                let block = place.into_block(pool);
                pool.give(block);
            })
        })
        .await;
    }

    /// End what is open, and leave what a first run begins from: the next [`Self::run`] is as that
    /// one. Its owner calls this after a run ended or was cancelled.
    ///
    /// Every result that is known goes to its place first. Then every command ends
    /// `Outcome::Retired`, what a socket sent and the service never saw with them, every connection
    /// `Ending::Retired`, and every socket, seat and producer hears that it ended. The port keeps
    /// the blocks that it copies into, for the next run, and a watch hears that the address is gone.
    ///
    /// Nothing leaves its place, and nobody is waited for. What an application holds of the old run
    /// comes back as it lets that go: a block by itself, a socket's lanes by [`Self::take_lanes`],
    /// a seat by `take_seat`. [`Self::rests`] waits for all of them.
    pub fn end(&mut self) {
        while self.take_returns(&mut Tally::off()) != Returned::Nothing {}
        self.owner.ends();
        for bound in self.bound.iter_mut().flatten() {
            bound.ends(&mut self.owner);
        }
        self.local.ends(&mut self.owner);
        self.seats.ends(&mut self.owner);
        while self.take_returns(&mut Tally::off()) != Returned::Nothing {}
        self.owner.begins();
        self.next_block = Index::FIRST;
        self.pressure_at = None;
        if let Some(Watching { says, seen }) = &mut self.watch {
            *seen = None;
            says.gone();
        }
    }

    /// Wait until the applications have let go all that they had of an ended run: every block and
    /// every lent buffer is home, and every socket's lanes and every seat may be taken. One that is
    /// held for ever keeps this waiting, and nothing expires. The blocks that a port has to copy
    /// into are no application's, and are not waited for. A cancelled wait loses nothing.
    pub async fn rests(&mut self) {
        poll_fn(|cx| {
            // Each source is asked until it has nothing, and `cx` hears its next from there on.
            let mut all = true;
            for bound in self.bound.iter_mut().flatten() {
                while bound.ending.0.last.poll(cx).is_ready() {
                    bound.hears_drop(&mut self.owner);
                }
                bound.ending.0.credits.hears_freed(cx);
                all &= bound.rests();
            }
            all &= self.seats.poll_rests(cx).is_ready();
            let pool = self.owner.pool();
            while pool.homecoming().poll(cx).is_ready() {
                pool.take_home();
            }
            pool.loans().take_back();
            if all && pool.outstanding() == pool.at_port() && pool.loans().released() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }

    /// Hear which sockets were dropped, where no turn does.
    fn hears_drops(&mut self) {
        for bound in self.bound.iter_mut().flatten() {
            bound.hears_drop(&mut self.owner);
        }
    }

    /// The pool, for its counts and its loans.
    pub const fn pool(&mut self) -> &mut Pool<'m, B, SIZE, BLOCKS> {
        self.owner.pool()
    }
}

/// What runs in a command's place, and the tag of its credit.
///
/// Nothing is told by a zero octet, so an empty table is one stretch of zeroes and is written where the service
/// stays: a table that is not is built on the stack and moved, whatever its length.
#[repr(u8)]
enum Commanded<B, const CREDITS: usize> {
    Nothing,
    Runs(CommandId<B>, Index<CREDITS>),
}

/// Whether a socket got a block it is owed.
enum Granted {
    Block,
    Nothing,
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const LANE: usize, const CREDITS: usize, H>
    Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>
{
    /// The socket `id`, which was just opened.
    const fn open(
        id: SocketId<B>,
        group: Group<B>,
        side: Served<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>,
        ending: Ending<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    ) -> Self {
        Self {
            side,
            ending,
            group,
            ends: id.ends(),
            stands: Standing::Open(Open { id, reserving: 0 }),
            commands: [const { Commanded::Nothing }; CREDITS],
            delivery: Delivery::Flowing,
        }
    }

    /// How many requests lie in its lane.
    fn lies(&self) -> usize {
        self.ending.0.requests.len()
    }

    /// Whether the open socket is owed a block.
    fn waiting(&self) -> bool {
        self.stands.open().is_some_and(|open| open.reserving != 0)
    }

    /// Grant the open socket one block it is owed, if one is free: only now
    /// does the block count toward the group.
    fn reserve<const BLOCKS: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>) -> Granted {
        let Some(open) = self.stands.open_mut().filter(|open| open.reserving != 0) else {
            return Granted::Nothing;
        };
        let Ok(block) = pool.take_as(self.group) else {
            return Granted::Nothing;
        };
        open.reserving = open.reserving.saturating_sub(1);
        self.ending.0.told.grants(block);
        Granted::Block
    }

    /// The socket's close ended.
    fn closed(&mut self) {
        self.ending.0.told.closes();
    }

    /// A datagram of `tag` the core never took ended with `sent`.
    fn unsent(&self, tag: Index<CREDITS>, sent: Sent) {
        self.ended(tag, sent);
    }

    /// The command of `tag` ended.
    fn ended(&self, tag: Index<CREDITS>, sent: Sent) {
        self.ending.0.credits.tell(tag, sent);
    }

    /// Whether nothing of a dropped socket is left: its close and its commands ended, and nobody
    /// has the right to a result of theirs.
    fn rests(&self) -> bool {
        matches!(self.delivery, Delivery::Abandoned(_))
            && matches!(self.stands, Standing::Closed)
            && self
                .commands
                .iter()
                .all(|place| matches!(place, Commanded::Nothing))
            && self.ending.0.credits.all_free()
    }

    /// The socket was dropped: its accepted commands end, and what it asked is let go. Its `side`
    /// waits here for them.
    fn abort<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        T: Copy,
        S: Serves,
        X: Streams<'m, B, SIZE>,
    >(
        &mut self,
        side: SideOf<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            T,
            S,
            X,
        >,
    ) {
        while let Some(request) = self.ending.0.requests.try_receive() {
            if let Request::Send { tag, .. } = request {
                self.ended(tag, Sent::Ended(Outcome::Closed));
            }
        }
        self.stands.close(|id| owner.close(id).ok());
        self.delivery = Delivery::Abandoned(side);
    }

    /// Hand results and arrivals back.
    fn hand_back<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        T: Copy,
        S: Serves,
        X: Streams<'m, B, SIZE>,
    >(
        &mut self,
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            T,
            S,
            X,
        >,
        count: &impl Count,
    ) {
        // Only what the core told ended: running commands are not looked at.
        while let Some(work) = owner.next_end(&self.ends, count) {
            if let Standing::Closing(close) = &self.stands
                && close.work() == work
            {
                if let Standing::Closing(close) = replace(&mut self.stands, Standing::Closed) {
                    match owner.take_result(close) {
                        CommandState::Finished(_) | CommandState::Gone => self.closed(),
                        // An end is told once it is a result, so this keeps its right.
                        CommandState::Running(close) => self.stands = Standing::Closing(close),
                    }
                }
                continue;
            }
            // The generation decides: a told end that is not this right's
            // command leaves the right where it is.
            let Some(slot) = work
                .place()
                .map(|place| place.slot(&mut self.commands))
                .filter(
                    |slot| matches!(slot, Commanded::Runs(command, _) if command.work() == work),
                )
            else {
                continue;
            };
            let Commanded::Runs(command, tag) = core::mem::replace(slot, Commanded::Nothing) else {
                continue;
            };
            let sent = match owner.take_result(command) {
                CommandState::Finished(outcome) => Sent::Ended(outcome),
                // An end is told once it is a result, so this keeps its right.
                CommandState::Running(command) => {
                    *slot = Commanded::Runs(command, tag);
                    continue;
                }
                CommandState::Gone => Sent::Ended(Outcome::Unknown),
            };
            self.ended(tag, sent);
        }
        if let Delivery::Blocked = self.delivery {
            self.delivery = Delivery::Flowing;
        }
        if let Some(Open { id: socket, .. }) = self.stands.open() {
            while let Some(permit) = self.side.end().arrivals.try_reserve() {
                let Ok(Some(arrival)) = owner.receive(socket) else {
                    return;
                };
                permit.send(arrival);
            }
            self.delivery = Delivery::Blocked;
        }
    }

    /// Ready if a lane has something for the turn; `cx` hears the next.
    fn poll_lanes(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let ears = self.ending.0;
        let mut ready = ears.requests.poll_ready(cx).is_ready();
        ready |= ears.last.poll(cx).is_ready();
        if let Delivery::Blocked = self.delivery {
            ready |= {
                // Made for this one poll.
                pinned!(arrivals = self.side.end().arrivals.ready());
                arrivals.poll(cx)
            }
            .is_ready();
        }
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// The network ended: every command has its result now. Then the socket hears that it ended,
    /// and what it sent and nobody saw is let go.
    fn ends<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        T: Copy,
        S: Serves,
        X: Streams<'m, B, SIZE>,
    >(
        &mut self,
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            T,
            S,
            X,
        >,
    ) {
        if self.stands.open().is_some() {
            self.stands = Standing::Closed;
        }
        self.hand_back(owner, &());
        self.ending.says();
    }

    /// If its socket was dropped, abort it.
    fn hears_drop<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        T: Copy,
        S: Serves,
        X: Streams<'m, B, SIZE>,
    >(
        &mut self,
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            T,
            S,
            X,
        >,
    ) {
        if let Some(side) = self.ending.0.last.take() {
            self.abort(side, owner);
        }
    }
}
