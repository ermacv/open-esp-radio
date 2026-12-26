//! The task that owns the core.

use crate::boundary::{Queue, Receiver};
use core::future::poll_fn;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};
use embassy_futures::select::select;
use embassy_futures::yield_now;
use oer_portable_memory_placement::pinned;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_contracts_ethernet::{
    CopyPlace as _, FramePort, FrameSource, NoPlace, PortWakes,
};
use oer_protocols_network_core::{
    CommandId, CommandState, Connects, CopyPlaces, CoreBrand, Count, Demand, Ends, Evicted,
    Eviction, Grant, Group, GroupsFull, Intake, Interface, LentDatagram, LoansRefused, NetEvent,
    NetworkOwner, NoServer, NoTcp, OpenRefused, Outcome, Payload, PlaceOfBlocks, Pool, Retired,
    Serves, SocketId, Streams, Unsent,
};
use oer_protocols_network_wire::ip::Dscp;

use crate::diagnostics::{Diagnostics, Stage, Tally};
use crate::local::{LocalEnd, LocalRefused, NextOffers, Produce, Producer, Producers};
use crate::observation::{Blocks, Credits, LocalEvent, PublishEnd, ServiceEvent, TurnEnd, seen};
use crate::returns::ReturnEnd;
use crate::socket::{
    Answer, Inbound, LateSocket, LateSocketState, LendingLanes, LendingSocket, LentEnd, Request,
    Sent, ServiceEnd, Socket, SocketLanes, drain_requests, lanes, lending_lanes,
};
use crate::streams::{
    Kept, LateSeats, Listen, Listens, Plan, Seat, SeatStorage, Seating, Seats, Words,
};
use crate::watch::{ConfigurationWatch, Says, Watch};

/// Commands one turn takes from a lane.
const TURN_COMMANDS: usize = 4;
/// Frames one turn takes in, and publishes; offers a producer is asked for in
/// one turn, and its declared works open at once.
pub(crate) const TURN_FRAMES: usize = 8;
/// The most received frames, each of the interface's MTU at the most, that a service reads and may
/// copy between two looks for a buffer at its port ([`FramePort::lend`]); at a look it writes one
/// more. Every turn looks, behind its intake, whether or not anything waits.
///
/// How long that takes is the image's to measure, with what else its program runs on the level: a
/// port that waits for its buffers has a time for it.
pub const FRAMES_BETWEEN_LOOKS: usize = TURN_FRAMES;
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
fn sits_in<B>(flow: Option<u8>) -> impl Fn(&Demand<B>) -> bool {
    move |demand| flow.is_none_or(|flow| demand.ready().flow != Some(flow))
}

/// Whether a service still serves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Life {
    Serves,
    /// A stop was asked, and is over: it serves no more.
    Stopped,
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

/// What a lending bind answers: the socket, or the refusal with its storage.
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
    BindRefused<'a, LendingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>>,
>;

/// Whether a service gives its port blocks to copy into.
#[derive(Clone, Copy, Debug)]
enum Copies<B, const SIZE: usize> {
    None,
    /// Counted toward this group.
    Into(Group<B>, CopyPlaces<SIZE>),
}

/// That a port has none of the blocks of network `B` that it copied into, and gets none any more
/// ([`Service::recall`]).
#[derive(Debug)]
#[must_use = "the network's retirement takes it"]
pub struct PlacesHome<B>(PhantomData<fn(B) -> B>);

/// What a service does when memory runs out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryPolicy {
    /// With a socket waiting for a block and none free, a datagram queued this
    /// long may be evicted: the oldest of the group holding the most, and more
    /// than the waiter's. `None` never evicts. This names pressure and no
    /// deadline: a datagram is only evicted while others wait.
    pub evict_after: Option<Duration>,
}

impl MemoryPolicy {
    pub const KEEP: Self = Self { evict_after: None };
}

/// What a service's end hands on. Dropping it strands what is still on its way
/// home.
#[must_use = "it holds the pool, the port and the way home of every block"]
pub struct Ended<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P,
    R = (),
    T = (),
    S = NoServer,
    X = NoTcp,
    K = (),
> {
    pub retired: Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>,
    /// One per socket bound, for what a socket dropped later holds.
    pub sockets: [Option<LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>>; SOCKETS],
    /// What is left of its TCP seats: `()` for a service without them.
    pub seats: K,
    /// Those of earlier services, adopted here, whose sockets have not gone.
    pub adopted: [Option<LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>>; SOCKETS],
    /// The receiving end of the lane, for the next service. The lane closes
    /// only when this ends.
    pub returns: Option<ReturnEnd<'a, 'm, B, SIZE, BLOCKS>>,
    /// The producer, which heard every outcome of its works: `()` for a
    /// service without one.
    pub producers: R,
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P,
    R,
    T,
    S,
    X,
    K: LateSeats<'m, B, SIZE>,
> Ended<'a, 'm, B, SIZE, SOCKETS, CREDITS, BLOCKS, DEPTH, LANE, P, R, T, S, X, K>
{
    /// With no service to come, close the way home for good: what it accepted
    /// comes to the pool, and a later `give` is refused.
    pub fn close_returns(&mut self) {
        if let Some(returns) = self.returns.take() {
            returns.close(&mut self.retired.pool);
        }
    }

    /// With no service to come, take back each lent buffer's loan as it
    /// returns, until none is out; see [`serve_late_loans`].
    pub async fn serve_loans(&mut self) {
        serve_late_loans(
            &mut self.retired.pool,
            [&mut self.sockets[..], &mut self.adopted[..]],
        )
        .await;
    }

    /// With no service to come, bring home what has arrived.
    pub fn collect(&mut self) {
        let pool = &mut self.retired.pool;
        if let Some(returns) = &self.returns {
            returns.take_home(pool);
        }
        for late in self.sockets.iter_mut().chain(&mut self.adopted) {
            let state = late.as_mut().map(|late| late.collect(pool));
            if state == Some(LateSocketState::Settled) {
                *late = None;
            }
        }
        self.seats.collect(pool);
    }

    /// With no service to come yet, bring home the blocks of the streams as
    /// their applications drop them, until none is out: the next service with
    /// streams needs them all ([`Kept`](crate::Kept)). A connection held for
    /// ever keeps this waiting. A cancelled wait loses nothing.
    pub async fn serve_streams(&mut self) {
        let Self { retired, seats, .. } = self;
        poll_fn(|cx| {
            // It hears the next first, so none is missed.
            if seats.poll(cx).is_ready() {
                seats.collect(&mut retired.pool);
            }
            if retired.pool.held(Group::streams()) == 0 {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

/// With no service to come, bring home into `pool` what the `late` sockets
/// give back, and wait for the rest, until no receive loan of the pool is
/// out: a late return closes the pool's accounting. A loan whose buffer is
/// held for ever keeps this waiting, and nothing expires. A cancelled wait
/// loses nothing: what came back is in `pool`, and the rest still counts.
pub async fn serve_late_loans<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const BLOCKS: usize,
    const GROUPS: usize,
>(
    pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    mut late: [&mut [Option<LateSocket<'a, 'm, B, SIZE, DEPTH, RECEIVED>>]; GROUPS],
) {
    poll_fn(|cx| {
        // Each hears its next return first; a return before that is taken
        // below.
        for socket in late.iter_mut().flat_map(|group| group.iter_mut()).flatten() {
            let _ready = socket.poll(cx);
        }
        for place in late.iter_mut().flat_map(|group| group.iter_mut()) {
            let state = place.as_mut().map(|socket| socket.collect(pool));
            if state == Some(LateSocketState::Settled) {
                *place = None;
            }
        }
        if pool.loans().released() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

/// A service's watch, which its end, retirement or drop, ends: a cancelled
/// `run` drops no service, so it ends nothing.
struct Watching<'a> {
    says: Says<'a>,
    /// The core's count of changes at the last word.
    seen: u32,
}

/// A socket the core refused, with its storage untouched for another try.
#[derive(Debug)]
pub struct BindRefused<'a, T> {
    pub reason: OpenRefused,
    pub storage: &'a mut T,
}

/// A socket while it is open: only an open socket is owed blocks, so its
/// close ends what it was owed with it.
struct Open<B> {
    id: SocketId<B>,
    /// Blocks asked for and not yet granted.
    reserving: usize,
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
    end: ServiceEnd<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    /// A lending socket's loans.
    lent: Option<LentEnd<'a, B, H, LANE>>,
    open: Option<Open<B>>,
    /// Where the core tells this socket's ends, which outlives its close.
    ends: Ends<B>,
    /// The right to each accepted command's result and the socket's tag of
    /// it, at the command's place in the core: an end the core tells is
    /// matched here by place and generation.
    commands: [Option<(CommandId<B>, u8)>; CREDITS],
    closing: Option<CommandId<B>>,
    /// Whether its received datagrams flow to its lane.
    delivery: Delivery,
    /// What this socket's reserved blocks count toward.
    group: Group<B>,
}

/// Whether a bound socket's received datagrams flow to its lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Delivery {
    Flowing,
    /// A received datagram waits for room in the lane.
    Blocked,
    /// The socket was dropped and its lanes are drained.
    Abandoned,
}

/// What a service is made of, for [`Service::place`].
pub struct Opening<'a, 'm, B, const SIZE: usize, const BLOCKS: usize, P, S, X, L, D, K> {
    /// The right to the brand's core, and its one pool.
    pub brand: CoreBrand<B>,
    pub pool: Pool<'m, B, SIZE, BLOCKS>,
    pub interface: Interface<S>,
    pub port: P,
    /// The table of connections: [`NoTcp`] for none.
    pub tcp: X,
    pub memory: MemoryPolicy,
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
    owner:
        NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, L::Tag, S, X>,
    /// Its TCP seats: `()` for none, at no cost, or [`Seats`]
    /// ([`Service::with_streams`]).
    seats: K,
    bound: [Option<Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>>; SOCKETS],
    stop: Receiver<'a, (), 1>,
    /// Why [`Self::run`] ended; it serves no more once this is set.
    life: Life,
    /// The socket after the last one given a block: all wait in turn when
    /// blocks run out.
    next_block: usize,
    memory: MemoryPolicy,
    copies: Copies<B, SIZE>,
    /// When the oldest possible victim may go, under pressure.
    pressure_at: Option<Instant>,
    /// Sockets of earlier services not yet dropped.
    adopted: [Option<LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>>; SOCKETS],
    returns: Option<ReturnEnd<'a, 'm, B, SIZE, BLOCKS>>,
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
    /// Own `owner`, with no local producer. A service keeps its owners until
    /// [`Self::retire`] hands them on, so a cancelled [`Self::run`] loses
    /// none. Dropping a service instead is the end of the whole network: its
    /// port, pool and brand go, blocks in its lanes stay there unreachable and
    /// their memory is not reused, and waiting sockets and observers end.
    pub const fn new(
        owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, (), S>,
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
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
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
        Seats<'a, 'm, B, SIZE, UP, DOWN, READ>,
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
        owner: NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            (),
            S,
            X,
        >,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        kept: Kept<B, W, SEATS>,
        seats: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS, UP, DOWN, READ>,
    ) -> (Self, [Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; SEATS]) {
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
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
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
        Seats<'a, 'm, B, SIZE, UP, DOWN, READ>,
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
        seats: [Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; N],
    ) -> Listens<'a, 'm, B, SIZE, UP, DOWN, READ, N> {
        self.seats.listen(&mut self.owner, listen, seats)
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
    /// `end` is the image's flag the service's end sets: at its retirement,
    /// after every outcome its producer hears, or when it is dropped, with
    /// nothing called.
    pub const fn with_producer(
        owner: NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            Q::Tag,
            S,
        >,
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
            P,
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
            life: Life::Serves,
            next_block: 0,
            memory,
            copies: Copies::None,
            pressure_at: None,
            adopted: [const { None }; SOCKETS],
            returns: None,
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
            life,
            next_block,
            memory,
            copies,
            pressure_at,
            adopted,
            returns,
            local,
            watch,
            diagnostics: (),
        } = self;
        Service {
            owner,
            seats,
            bound,
            stop,
            life,
            next_block,
            memory,
            copies,
            pressure_at,
            adopted,
            returns,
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
    /// a static, whose task runs it for good. Who will retire one makes it by
    /// value ([`Self::new`]).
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
        opening: Opening<'a, 'm, B, SIZE, BLOCKS, P, S, X, L, D, K>,
    ) -> &'p mut Self {
        let Opening {
            brand,
            pool,
            interface,
            port,
            tcp,
            memory,
            stop,
            producer,
            diagnostics,
            seats,
        } = opening;
        place.write(Self {
            owner: NetworkOwner::with_tcp(brand, interface, pool, port, tcp),
            seats,
            bound: core::array::from_fn(|_| None),
            stop,
            life: Life::Serves,
            next_block: 0,
            memory,
            copies: Copies::None,
            pressure_at: None,
            adopted: [const { None }; SOCKETS],
            returns: None,
            local: producer,
            watch: None,
            diagnostics,
        })
    }

    /// Take blocks home through `returns`, for as long as this service holds
    /// the pool.
    ///
    /// # Errors
    /// A lane is attached already: replacing it would strand what it holds, so
    /// `returns` comes back.
    pub fn attach_returns(
        &mut self,
        returns: ReturnEnd<'a, 'm, B, SIZE, BLOCKS>,
    ) -> Result<(), ReturnEnd<'a, 'm, B, SIZE, BLOCKS>> {
        if self.returns.is_some() {
            return Err(returns);
        }
        self.returns = Some(returns);
        Ok(())
    }

    /// Hold an earlier service's `late`: when its socket is dropped, its blocks
    /// come to this pool, which it could not reach on its own while this runs.
    ///
    /// # Errors
    /// Every place is taken: `late` comes back to its holder.
    pub fn adopt(
        &mut self,
        late: LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>,
    ) -> Result<(), LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>> {
        match self.adopted.iter_mut().find(|place| place.is_none()) {
            Some(place) => {
                *place = Some(late);
                Ok(())
            }
            None => Err(late),
        }
    }

    /// Say the interface's address in `watch` from now on: at once, then at the
    /// end of each turn that changed it, and that it is gone at the service's
    /// end. A service has one watch: another ends the one before.
    pub fn watch(&mut self, watch: &'a mut ConfigurationWatch) -> Watch<'a> {
        let (says, watch) = watch.begin(self.owner.configuration());
        self.watch = Some(Watching {
            says,
            seen: self.owner.configuration_changes(),
        });
        watch
    }

    /// Say the address if the turn changed it.
    fn publish_configuration(&mut self) {
        let changes = self.owner.configuration_changes();
        if let Some(Watching { says, seen }) = &mut self.watch
            && *seen != changes
        {
            says.say(self.owner.configuration());
            *seen = changes;
        }
    }

    /// Take the returns published to this service, as one batch.
    fn take_returns(&mut self, tally: &mut Tally<D>) -> Returned {
        Self::returns_of(
            &mut self.owner,
            &mut self.bound,
            self.returns.as_ref(),
            &mut self.adopted,
            tally,
        )
    }

    /// The service's return servicing: take what came back by the return
    /// lane, from adopted sockets and as lent buffers back with their port,
    /// and give it to the pool and the loans' account. It runs no command,
    /// reads no frame, chooses nothing and builds nothing. A block that came
    /// home while a socket waits for one is work, which a turn grants. While
    /// `tally` is on, a batch that took something counts, with the blocks it
    /// brought home and the loans it gave back.
    fn returns_of(
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            L::Tag,
            S,
            X,
        >,
        bound: &mut [Option<Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>>; SOCKETS],
        returns: Option<&ReturnEnd<'a, 'm, B, SIZE, BLOCKS>>,
        adopted: &mut [Option<LateSocket<'a, 'm, B, SIZE, DEPTH, LANE>>; SOCKETS],
        tally: &mut Tally<D>,
    ) -> Returned {
        let pool = owner.pool();
        let (free, loans) = (pool.free(), pool.loans().outstanding());
        if let Some(returns) = returns {
            returns.take_home(pool);
        }
        for late in adopted.iter_mut() {
            let state = late.as_mut().map(|late| late.collect(pool));
            if state == Some(LateSocketState::Settled) {
                *late = None;
            }
        }
        for bound in bound.iter_mut().flatten() {
            if let Some(lent) = &mut bound.lent {
                lent.collect(pool.loans());
            }
        }
        let blocks = pool.free().saturating_sub(free);
        let credits = loans.saturating_sub(pool.loans().outstanding());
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

    /// A new group of at most `limit` blocks.
    ///
    /// # Errors
    /// [`GroupsFull`].
    pub fn group(&mut self, limit: usize) -> Result<Group<B>, GroupsFull> {
        self.owner.pool().group(limit)
    }

    /// Open a socket on `port`, and give the application its end: a socket
    /// exists only once its service holds the other. A refusal changes nothing.
    ///
    /// # Errors
    /// [`BindRefused`], with `storage`.
    pub fn bind(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        storage: &'a mut SocketLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
    ) -> Result<
        Socket<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>,
        BindRefused<'a, SocketLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS>>,
    > {
        let Some(place) = self.bound.iter_mut().find(|place| place.is_none()) else {
            return Err(BindRefused {
                reason: OpenRefused::NoSocket,
                storage,
            });
        };
        let id = match self.owner.open_in(port, dscp, group) {
            Ok(id) => id,
            Err(reason) => return Err(BindRefused { reason, storage }),
        };
        let (socket, end) = lanes(storage);
        *place = Some(Bound {
            end,
            lent: None,
            group,
            ends: id.ends(),
            open: Some(Open { id, reserving: 0 }),
            commands: [const { None }; CREDITS],
            closing: None,
            delivery: Delivery::Flowing,
        });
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
    /// [`BindRefused`], with `storage`: [`OpenRefused::Loans`] when the
    /// account cannot hold the credit.
    pub fn bind_lending<const CREDIT: usize>(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        storage: &'a mut LendingLanes<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held>,
    ) -> LendingBind<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, P::Held> {
        const {
            if CREDIT == 0 || CREDIT > LANE {
                panic!("a lending socket's credit is at least one, and its lane holds it");
            }
        };
        let Some(place) = self.bound.iter_mut().find(|place| place.is_none()) else {
            return Err(BindRefused {
                reason: OpenRefused::NoSocket,
                storage,
            });
        };
        let id = match self.owner.open_lending(port, dscp, group, CREDIT) {
            Ok(id) => id,
            Err(reason) => return Err(BindRefused { reason, storage }),
        };
        let (socket, end, lent) = lending_lanes(storage);
        *place = Some(Bound {
            end,
            lent: Some(lent),
            group,
            ends: id.ends(),
            open: Some(Open { id, reserving: 0 }),
            commands: [const { None }; CREDITS],
            closing: None,
            delivery: Delivery::Flowing,
        });
        Ok(socket)
    }

    /// Serve until a stop is asked:
    /// [`Self::retire`] then ends the sockets and hands every owner on. This
    /// only drives the service, so cancelling it leaves all as a wait left it:
    /// `run` may start again, or the owner may retire. Once this ended, it
    /// serves no more. `events` hears the core's drops and the service's turns
    /// ([`ServiceEvent`]).
    pub async fn run<T: Timer>(
        &mut self,
        clock: &T,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
    ) {
        // Whether the last turn left only frames.
        let mut only_frames = false;
        loop {
            if self.stop.try_receive().is_some() {
                self.life = Life::Stopped;
            }
            if self.life == Life::Stopped {
                return;
            }
            let now = clock.now();
            let kind = if only_frames && !self.control_pending(now) {
                Turn::Packets
            } else {
                Turn::Full
            };
            let turned = self.turn(now, kind, events);
            only_frames = turned == Turned::Packets;
            if turned != Turned::Wait {
                // The turn left work no wake will name: the next turn
                // takes it, once the executor had its turn.
                report(events, || ServiceEvent::Yielded);
                yield_now().await;
            } else if self.wait(clock, events).await == Waited::Nothing {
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
        now: Instant,
        kind: Turn,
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
        self.local.turn_begins();
        // A link that changed ends what was prepared for the old one: every
        // turn sees it before a frame moves.
        self.owner.observe_link(now);
        if kind == Turn::Full {
            self.owner.tick(now, events);
            for index in 0..SOCKETS {
                self.commands(now, index, events);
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
            self.owner.give_places(group, right);
        }
        tally.stage(Stage::Returns, &mut self.diagnostics);
        let mut intake_full = true;
        for _ in 0..TURN_FRAMES {
            let intake = self.owner.take_frame(now, events, tally.steps());
            match intake {
                Intake::Empty => {
                    intake_full = false;
                    break;
                }
                Intake::Read => {}
                Intake::Lent(datagram) => self.lend(datagram, events),
            }
            report(events, || ServiceEvent::FrameTaken);
        }
        seen(events, || intake_full.then_some(ServiceEvent::IntakeFull));
        packets |= intake_full;
        // What came for the seats goes to them, so that the window it opens is
        // told by this turn's frames.
        self.seats.tells(&mut self.owner);
        tally.stage(Stage::Receive, &mut self.diagnostics);
        self.local
            .offers(now, &mut self.owner, events, tally.steps());
        let end = self.publish(now, events, &mut tally);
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
            .is_some_and(|watching| watching.seen != self.owner.configuration_changes());
        due || unpublished
            || self.seats.said() == Words::Some
            || self.bound.iter().flatten().any(|bound| {
                bound.waiting() || !bound.end.requests.is_empty() || !bound.end.abandon.is_empty()
            })
    }

    /// Hand a lent datagram to its socket, or say why not: its buffer then
    /// goes back to the port, and its loan to the account.
    fn lend(&mut self, datagram: LentDatagram<B, P::Held>, events: &mut impl EventSink<NetEvent>) {
        let flow = datagram.flow;
        let end = self
            .bound
            .iter_mut()
            .flatten()
            .filter(|bound| bound.delivery != Delivery::Abandoned)
            .find(|bound| {
                bound
                    .open
                    .as_ref()
                    .is_some_and(|open| open.id.flow() == flow)
            })
            .and_then(|bound| bound.lent.as_mut());
        let account = self.owner.pool().loans();
        match end {
            Some(end) => {
                if end.lend(datagram, account).is_err() {
                    report(events, || NetEvent::LentLaneFull);
                }
            }
            // The core lends only to an open lending socket, which a lending
            // bind holds here.
            None => {
                let LentDatagram { frame, loan, .. } = datagram;
                drop(frame);
                account.give_back(loan);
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
                .filter(|bound| bound.open.is_some() && bound.delivery != Delivery::Abandoned)
                .all(|bound| bound.end.credits.any_free());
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
    fn commands(&mut self, now: Instant, index: usize, events: &mut impl EventSink<ServiceEvent>) {
        let Some(bound) = self.bound.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if let Some(inbound) = bound.end.abandon.try_receive() {
            bound.abort(inbound, &mut self.owner);
            return;
        }
        let mut spent = true;
        for _ in 0..TURN_COMMANDS {
            let Some(request) = bound.end.requests.try_receive() else {
                spent = false;
                break;
            };
            report(events, || ServiceEvent::Took(request.kind()));
            match request {
                // Demand only: each block is granted on its own, and counts
                // toward the group when it is.
                Request::Reserve(batch) => {
                    if let Some(open) = &mut bound.open {
                        open.reserving = open.reserving.saturating_add(batch.blocks());
                    }
                }
                Request::Release(block) => self.owner.pool().give(block),
                Request::Send { tag, remote, block } => {
                    let Some(Open { id: socket, .. }) = &bound.open else {
                        self.owner.pool().give(block);
                        bound.unsent(tag, Sent::Ended(Outcome::Closed));
                        continue;
                    };
                    match self.owner.send(now, socket, remote, block) {
                        // The core numbers this socket's places below
                        // `CREDITS`.
                        Ok(command) => {
                            if let Some(place) = bound.commands.get_mut(command.work().place()) {
                                *place = Some((command, tag));
                            }
                        }
                        Err(refused) => {
                            self.owner.pool().give(refused.block);
                            bound.unsent(tag, Sent::Refused(refused.reason));
                        }
                    }
                }
                // What the socket was owed ends with it; what it was
                // granted stays its own.
                Request::Close => {
                    if let Some(Open { id, .. }) = bound.open.take() {
                        match self.owner.close(id) {
                            Ok(close) => bound.closing = Some(close),
                            Err(_) => bound.closed(),
                        }
                    }
                }
            }
        }
        seen(events, || {
            (spent && !bound.end.requests.is_empty()).then_some(ServiceEvent::BudgetSpent)
        });
    }

    /// Give waiting sockets a block each: the group holding least first, and
    /// in turn within a group, each block starting after the last one served.
    /// Each block is chosen anew, so how many a socket asked for gives it no
    /// place ahead of another. This comes after all commands, so a socket's
    /// release gives it no place ahead of another either. It goes on by the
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
                    let index = first.wrapping_add(offset).checked_rem(SOCKETS)?;
                    let socket = bound.get(index)?.as_ref()?;
                    (socket.waiting() && pool.free_for(socket.group) != 0).then_some((
                        pool.held(socket.group),
                        offset,
                        index,
                    ))
                })
                .min();
            let Some((_, _, index)) = next else {
                break;
            };
            let Some(bound) = self.bound.get_mut(index).and_then(Option::as_mut) else {
                break;
            };
            let Granted::Block = bound.reserve(self.owner.pool()) else {
                break;
            };
            self.next_block = index.wrapping_add(1);
        }
    }

    /// Raise the ready work at the port, then fill each buffer that it lends, with the first the
    /// core lists of those that the buffer is for, until it lends none or the turn's budget of
    /// frames is spent. Which link and which priority goes next is the port's to choose, and among
    /// what one buffer is for control goes
    /// first, then the sockets in turn from the one whose turn it is. No await falls between a
    /// buffer and
    /// its answer, so no cancellation can leave one unanswered. A buffer for what no longer waits
    /// goes back unused.
    #[inline(never)]
    fn publish(
        &mut self,
        now: Instant,
        events: &mut impl EventSink<ServiceEvent>,
        tally: &mut Tally<D>,
    ) -> PublishEnd {
        let mut moved = false;
        let mut frames = 0_usize;
        let mut next = self.raise(now, tally);
        let end = loop {
            if frames == TURN_FRAMES {
                break if next.is_some() {
                    PublishEnd::Budget
                } else {
                    PublishEnd::Chose
                };
            }
            let waits = next.is_some();
            let filtered = self.local.filtered();
            let local = &mut self.local;
            let fill = |work, tag, data: &mut Payload<'_>| local.fill(now, work, tag, data);
            next = match self
                .owner
                .publish(now, next, fill, sits_in(filtered), tally.steps())
            {
                Ok(transmitted) => {
                    moved = true;
                    frames = frames.saturating_add(1);
                    report(events, || ServiceEvent::Accepted);
                    // The datagram's one outcome is its producer's now.
                    if let Some((work, tag)) = transmitted.ended {
                        self.local.accepted(work, tag);
                    }
                    transmitted.goes_next
                }
                Err(Unsent::NoBuffer) if waits => break PublishEnd::NoBuffer,
                Err(Unsent::NoBuffer) => break PublishEnd::Chose,
                // The buffer that was lent for it cleared the port's bit: the next may be behind
                // another one.
                Err(Unsent::NothingWaits) => None,
                // Its work ended, or is another now, and the buffer went back: what waits behind it
                // is raised anew.
                Err(Unsent::Stale | Unsent::SlotTooShort | Unsent::Nowhere) => {
                    frames = frames.saturating_add(1);
                    self.raise(now, tally)
                }
                // One declining fill a turn: the producer's flow is out of the
                // rest of it, so its declines never stop another's work.
                Err(Unsent::Declined) => {
                    frames = frames.saturating_add(1);
                    report(events, || ServiceEvent::Local(LocalEvent::Declined));
                    self.local.declined();
                    self.raise(now, tally)
                }
            };
        };
        report(events, || ServiceEvent::Published(end));
        if moved {
            self.owner.flush();
        }
        end
    }

    /// Tell the port of all that may go, and the first of it.
    fn raise(&mut self, now: Instant, tally: &mut Tally<D>) -> Option<Grant<B>> {
        let goes = sits_in(self.local.filtered());
        self.owner.raise(now, goes, tally.steps())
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
            adopted,
            returns,
            local,
            diagnostics,
            seats,
            ..
        } = self;
        let ready = poll_fn(|cx| {
            let mut ready = {
                pinned!(stopped = stop.ready());
                stopped.poll(cx)
            }
            .is_ready();
            ready |= owner.port_wakes().register(cx).is_ready();
            ready |= local.register(cx, events).is_ready();
            ready |= seats.poll(cx).is_ready();
            let mut returned = false;
            for bound in bound.iter_mut().flatten() {
                ready |= bound.poll_lanes(cx).is_ready();
                returned |= bound.poll_returns(cx).is_ready();
            }
            for late in adopted.iter_mut().flatten() {
                returned |= late.poll(cx).is_ready();
            }
            if let Some(returns) = returns.as_ref() {
                returned |= returns.poll_waiting(cx).is_ready();
            }
            if returned {
                let mut tally = Tally::begin(diagnostics);
                let taken = Self::returns_of(owner, bound, returns.as_ref(), adopted, &mut tally);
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

    /// Serve no more, and wait until the port has given back every block that it copies into: those
    /// that lie with it empty, and those with a frame, which nobody reads any more. It ends at
    /// once where the port has none, whether its radio runs or is gone.
    ///
    /// Dropped, it has lost nothing: what came home is in the pool, and it may be asked again.
    pub async fn recall(&mut self) -> PlacesHome<B> {
        self.life = Life::Stopped;
        let (port, pool) = self.owner.port_and_pool();
        poll_fn(|cx| port.poll_home(cx, |place| pool.give(place.into_block()))).await;
        PlacesHome(PhantomData)
    }

    /// End a service whose port copies into its blocks: as [`Self::retire`], once they are `home`,
    /// so that the pool which comes back lacks none of them. What a socket still holds is awaited
    /// by [`serve_late_loans`] and the ways home, as ever.
    pub fn retire_whole(
        self,
        home: PlacesHome<B>,
    ) -> Ended<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L::Returned,
        L::Tag,
        S,
        X,
        K::Late,
    > {
        let PlacesHome(_) = home;
        self.ends()
    }

    /// End: nothing more is published, every known result goes to its place,
    /// each socket gets the request lane, with what the service never saw, and
    /// every owner comes back. Its owner calls this after [`Self::run`] ended
    /// or was cancelled.
    ///
    /// A port that copies into the network's blocks may have some of them, so its service is retired
    /// by [`Self::retire_whole`] alone:
    ///
    /// ```compile_fail,E0271
    /// use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};
    /// use oer_protocols_network_core::{Block, ImageNetwork};
    /// use oer_protocols_network_runtime::Service;
    /// type Net<P> = Service<'static, 'static, ImageNetwork<()>, 1536, 1, 1, 1, 1, 1, 1, 1, P>;
    /// type Copied = Block<'static, ImageNetwork<()>, 1536>;
    /// fn ends<P: FramePort + FrameSource<CopyPlace = Copied>>(service: Net<P>) {
    ///     let _ended = service.retire();
    /// }
    /// ```
    ///
    /// With the proof it does:
    ///
    /// ```
    /// use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};
    /// use oer_protocols_network_core::{Block, ImageNetwork};
    /// use oer_protocols_network_runtime::Service;
    /// type Net<P> = Service<'static, 'static, ImageNetwork<()>, 1536, 1, 1, 1, 1, 1, 1, 1, P>;
    /// type Copied = Block<'static, ImageNetwork<()>, 1536>;
    /// async fn ends<P: FramePort + FrameSource<CopyPlace = Copied>>(mut service: Net<P>) {
    ///     let home = service.recall().await;
    ///     let _ended = service.retire_whole(home);
    /// }
    /// ```
    pub fn retire(
        self,
    ) -> Ended<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L::Returned,
        L::Tag,
        S,
        X,
        K::Late,
    >
    where
        P: FrameSource<CopyPlace = NoPlace>,
    {
        self.ends()
    }

    fn ends(
        self,
    ) -> Ended<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L::Returned,
        L::Tag,
        S,
        X,
        K::Late,
    > {
        let mut this = self;
        // The lease leaves with the core: the watch ends here, as it would
        // at a drop.
        drop(this.watch.take());
        while this.take_returns(&mut Tally::off()) != Returned::Nothing {}
        let adopted = this.adopted;
        let returns = this.returns;
        let mut retired = this.owner.retire();
        let sockets = this
            .bound
            .map(|bound| bound.map(|bound| bound.finish(&mut retired)));
        let producers = this.local.retire(&mut retired.results);
        let seats = this.seats.retire(&mut retired);
        Ended {
            retired,
            sockets,
            seats,
            adopted,
            returns,
            producers,
        }
    }
}

/// Whether a socket got a block it is owed.
enum Granted {
    Block,
    Nothing,
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const LANE: usize, const CREDITS: usize, H>
    Bound<'a, 'm, B, SIZE, DEPTH, LANE, CREDITS, H>
{
    /// Tell the socket. Its answer lane holds all it can be owed: the
    /// reservations it may ask ahead, a close, and a stop.
    fn answer(&mut self, answer: Answer<'a, 'm, B, SIZE, DEPTH>) {
        let _room_is_proven = self.end.answers.try_send(answer);
    }

    /// Whether the open socket is owed a block.
    fn waiting(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.reserving != 0)
    }

    /// Grant the open socket one block it is owed, if one is free: only now
    /// does the block count toward the group.
    fn reserve<const BLOCKS: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>) -> Granted {
        let Some(open) = self.open.as_mut().filter(|open| open.reserving != 0) else {
            return Granted::Nothing;
        };
        let Ok(block) = pool.take_as(self.group) else {
            return Granted::Nothing;
        };
        open.reserving = open.reserving.saturating_sub(1);
        self.answer(Answer::Reserved(block));
        Granted::Block
    }

    /// The socket's close ended.
    fn closed(&mut self) {
        self.answer(Answer::Closed);
    }

    /// A datagram of `tag` the core never took ended with `sent`.
    fn unsent(&self, tag: u8, sent: Sent) {
        self.ended(tag, sent);
    }

    /// The command of `tag` ended.
    fn ended(&self, tag: u8, sent: Sent) {
        self.end.credits.tell(tag, sent);
    }

    /// The socket was dropped: its accepted commands end, and every block
    /// in its lanes goes back to the pool.
    fn abort<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        P: FramePort,
        T: Copy,
        S: Serves,
        X: Streams<'m, B, SIZE>,
    >(
        &mut self,
        inbound: Inbound<'a, 'm, B, SIZE, DEPTH, LANE>,
        owner: &mut NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            T,
            S,
            X,
        >,
    ) {
        let this = &*self;
        drain_requests(&this.end.requests, owner.pool(), |tag| {
            this.ended(tag, Sent::Ended(Outcome::Closed));
        });
        if let Some(Open { id, .. }) = self.open.take() {
            self.closing = owner.close(id).ok();
        }
        inbound.drain(owner.pool());
        self.delivery = Delivery::Abandoned;
    }

    /// Hand results and arrivals back.
    fn hand_back<
        const SOCKETS: usize,
        const RECEIVED: usize,
        const NEIGHBORS: usize,
        const BLOCKS: usize,
        P: FramePort,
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
            P,
            T,
            S,
            X,
        >,
        count: &impl Count,
    ) {
        // Only what the core told ended: running commands are not looked at.
        while let Some(work) = owner.next_end(&self.ends, count) {
            if self
                .closing
                .as_ref()
                .is_some_and(|close| close.work() == work)
            {
                if let Some(close) = self.closing.take() {
                    let _socket_closed = owner.take_result(close);
                }
                self.closed();
                continue;
            }
            // The generation decides: a told end that is not this right's
            // command leaves the right where it is.
            let Some(slot) = self.commands.get_mut(work.place()).filter(|slot| {
                slot.as_ref()
                    .is_some_and(|(command, _)| command.work() == work)
            }) else {
                continue;
            };
            let Some((command, tag)) = slot.take() else {
                continue;
            };
            let sent = match owner.take_result(command) {
                CommandState::Finished(outcome) => Sent::Ended(outcome),
                // An end is told once it is a result, so this keeps its right.
                CommandState::Running(command) => {
                    *slot = Some((command, tag));
                    continue;
                }
                CommandState::Gone => Sent::Ended(Outcome::Unknown),
            };
            self.ended(tag, sent);
        }
        if self.delivery == Delivery::Blocked {
            self.delivery = Delivery::Flowing;
        }
        if let Some(Open { id: socket, .. }) = &self.open {
            while let Some(permit) = self.end.arrivals.try_reserve() {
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
        let mut ready = {
            pinned!(requests = self.end.requests.ready());
            requests.poll(cx)
        }
        .is_ready();
        if self.delivery != Delivery::Abandoned {
            ready |= {
                pinned!(abandon = self.end.abandon.ready());
                abandon.poll(cx)
            }
            .is_ready();
        }
        if self.delivery == Delivery::Blocked {
            ready |= {
                pinned!(arrivals = self.end.arrivals.ready());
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

    /// Ready if lent buffers came back; `cx` hears the next.
    fn poll_returns(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.lent
            .as_ref()
            .map_or(Poll::Pending, |lent| lent.poll(cx))
    }

    /// The core retired: write what it decided into the places, say so, and
    /// hand on the lanes the service stops reading.
    fn finish<const SOCKETS: usize, const BLOCKS: usize, P, T: Copy, S, X>(
        self,
        retired: &mut Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>,
    ) -> LateSocket<'a, 'm, B, SIZE, DEPTH, LANE> {
        let Self {
            end,
            lent,
            mut commands,
            delivery,
            ..
        } = self;
        let abandoned = delivery == Delivery::Abandoned;
        for (command, tag) in commands.iter_mut().filter_map(Option::take) {
            let sent = match retired.results.take(command) {
                CommandState::Finished(outcome) => Sent::Ended(outcome),
                CommandState::Running(_) | CommandState::Gone => Sent::Ended(Outcome::Unknown),
            };
            end.credits.tell(tag, sent);
        }
        let ServiceEnd {
            requests,
            answers,
            abandon,
            ending,
            ..
        } = end;
        let mut dropped = abandoned;
        if let Some(inbound) = abandon.try_receive() {
            drain_requests(&requests, &mut retired.pool, |_| {});
            inbound.drain(&mut retired.pool);
            dropped = true;
        } else if !abandoned {
            let _room_is_proven = answers.try_send(Answer::Stopped(requests));
        } else {
            // The client abandoned the socket: no answer is sent.
        }
        drop(ending);
        let mut loans = lent.map(LentEnd::into_late);
        // What came back before the end is the retired pool's at once.
        if let Some(loans) = &mut loans {
            loans.collect(retired.pool.loans());
        }
        LateSocket {
            abandon,
            dropped,
            loans,
        }
    }
}
