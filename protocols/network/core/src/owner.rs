//! The one owner of a core and its pool, which is lent the port for each use of it.

use crate::block::{CopyPlaces, PlaceOfBlocks};
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, CopiedFrame, FramePort, FrameSource, Keep, Lent, More, Reaches, Taken, Way,
};
use oer_protocols_network_wire::address::Ipv4Group;
use oer_protocols_network_wire::dns::Name;
use oer_protocols_network_wire::ip::Dscp;

use crate::block::{Block, CoreBrand, Group, Pool};
use crate::dhcp::server::{NoServer, Serves};
use crate::diagnostics::{Count, counted};
use crate::dns::{Asker, Looked, Looks, Names, NoNames};
use crate::groups::Hears;
use crate::groups::{Memberships, NoGroups};
use crate::interface::Interface;
use crate::loans::{Loan, NotLent};
use crate::machine::{
    Alike, Arrival, Configuration, Core, CoreRoom, DatagramSize, Declined, Demand, Ends, Evicted,
    Eviction, FillFailed, FirstSocket, Flow, Grant, JoinRefused, LinkNews, NetEvent, OpenRefused,
    Outcome, Queued, Remote, SendRefusal, SendRefused, SentTo, SocketEnd, SocketId, StaleSocket,
    TagState, TimeToLive, Undelivered, Went, WorkId,
};
use crate::neighbor::NeighborWrites;
use crate::payload::Payload;
use crate::tcp::table::{NoTcp, Streams};
use crate::tcp::{
    Accepted, ConnectRefused, ConnectionId, ConnectionOptions, Connects, End, ListenOptions,
    ListenRefused, ListenerId, NoBlock, NotEnded, Progress, Read, Stored, WindowBlocks,
    WriteRefused,
};

/// A frame that was written in the port's buffer.
#[derive(Debug, Eq, PartialEq)]
pub struct Transmitted<T, const CREDITS: usize> {
    /// The datagram that ended [`Outcome::Accepted`](crate::Outcome::Accepted) with this frame, if it is one's.
    pub ended: Option<Went<T, CREDITS>>,
    /// The DSCP that its header has.
    pub dscp: Dscp,
}

/// What a look for a received frame found.
#[derive(Debug)]
pub enum Intake<'m, B, H> {
    /// No frame waited.
    Empty,
    /// A frame was read, and its buffer stayed the port's.
    Read,
    /// A datagram for a lending socket, in its buffer, with its loan.
    Lent(LentDatagram<'m, B, H>),
}

impl<B, H> Intake<'_, B, H> {
    /// Whether a frame was there.
    pub const fn found(&self) -> bool {
        !matches!(self, Self::Empty)
    }
}

/// A datagram a lending socket receives in the port's buffer. The buffer goes
/// back to the port when `frame` drops; `loan` goes back to the pool's
/// [`Loans`](crate::Loans) only then, so a credit frees once its memory has.
#[derive(Debug)]
pub struct LentDatagram<'m, B, H> {
    /// Its socket's, as [`SocketId::flow`] names it.
    pub flow: Flow,
    pub remote: Remote,
    pub to: SentTo,
    /// Where the datagram's data lies in the frame's Ethernet payload.
    pub data: core::ops::Range<usize>,
    pub frame: H,
    pub loan: Loan<'m, B>,
}

/// Why a grant sent nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsent {
    /// The port has no buffer to lend now: what waits stays ready, and a buffer wakes who
    /// registered.
    NoBuffer,
    /// Nothing waits any more for whom the buffer is: it went back unused.
    NothingWaits,
    /// No link of the port reaches the station: the work ended, and a datagram's outcome is
    /// [`Outcome::Unreachable`](crate::Outcome::Unreachable).
    Nowhere,
    /// The granted work ended, or is no longer that work, its peer's address
    /// among it: a final refusal of this grant, not of the work, which a
    /// new demand shows again.
    Stale,
    /// The frame did not fit the buffer: the same frame would meet the same, so its work
    /// ended, and a datagram's outcome is [`Outcome::Rejected`](crate::Outcome::Rejected).
    SlotTooShort,
    /// The producer declined to fill a declared work: it ended
    /// [`Outcome::Declined`](crate::Outcome::Declined).
    Declined,
}

/// Which of the works that wait a port is told of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tells {
    /// What is owed to control, each connection, and each socket's first. The port has heard of the datagrams behind
    /// it as they came ([`NetworkOwner::tell`]), and keeps that until it lends a buffer for them, whose answer says
    /// whether more wait ([`FramePort`]).
    Firsts,
    /// All: a neighbor was found, a link came or went, a buffer went back without its frame, or the port is another.
    All,
}

/// What a port said to a datagram that it was told of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    /// It lends a buffer: whatever else goes from this socket to that remote is told by it.
    Raised,
    /// It waits for its neighbor or its link, and [`Tells::All`] tells of it then.
    Waits,
    /// No link reaches its station, so it ended.
    Ended,
}

/// Tell `port` that `grant`'s work waits, and hear whether there is a way for it.
fn raised<B, P: FramePort>(port: &mut P, grant: &Grant<B>) -> Way {
    let (destination, dscp) = grant.goes_to();
    port.raise(destination, P::priority(dscp))
}

/// Whether a buffer for `asked` is for a frame of that DSCP to `destination`.
fn is_for<P: FramePort>(asked: Asked, (destination, dscp): (Eui48, Dscp)) -> bool {
    asked.has(destination, P::priority(dscp))
}

/// Where a walk over the works that may go goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Onward {
    /// Behind the last one, if there was one.
    Here,
    /// Behind this datagram at the first of each other neighbor's in its socket, and then at the next source.
    NextWay(Option<(RowIndex, RowIndex)>),
    /// At the next source's first.
    NextSource,
}

/// The sole owner of a core and its pool: the core takes and gives
/// values, and one method joins a frame, the port's buffer and the
/// core's commitment, so no frame leaves unknown to the core.
#[derive(Debug)]
pub struct NetworkOwner<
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
    core: Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
    pool: Pool<'m, B, SIZE>,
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
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, NoTcp, N, G>
{
    /// The owner of `brand`'s core, which carries no connections.
    pub fn new(
        room: &'m mut CoreRoom<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
    ) -> Self {
        Self::with_tcp(room, brand, interface, pool, NoTcp)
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
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, Memberships<'m>>
{
    /// See [`Core::join_group`].
    ///
    /// # Errors
    /// [`JoinRefused`].
    pub fn join_group(
        &mut self,
        socket: &SocketId<B>,
        group: Ipv4Group,
    ) -> Result<(), JoinRefused> {
        self.core.join_group(socket, group)
    }

    /// See [`Core::leave_group`].
    ///
    /// # Errors
    /// [`StaleSocket`].
    pub fn leave_group(
        &mut self,
        socket: &SocketId<B>,
        group: Ipv4Group,
    ) -> Result<(), StaleSocket> {
        self.core.leave_group(socket, group)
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
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// The owner of `brand`'s core, whose connections are `tcp`'s.
    #[inline(always)]
    pub fn with_tcp(
        room: &'m mut CoreRoom<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        tcp: X,
    ) -> Self {
        Self {
            core: Core::with_tcp(room, brand, interface, tcp),
            pool,
        }
    }

    /// [`Self::with_tcp`], with a socket that is open from here on: the brand's
    /// ([`CoreBrand::socket`]). No socket is open before it, so its port is free, and that there is
    /// a place for it is known when this compiles. Whether a DHCP server of the interface's has the
    /// port is the caller's to know ([`Serves::PORT`]).
    #[inline(always)]
    pub fn with_first(
        room: &'m mut CoreRoom<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T>,
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        tcp: X,
        first: FirstSocket<B>,
    ) -> Self {
        Self {
            core: Core::with_first(room, brand, interface, tcp, first),
            pool,
        }
    }

    /// Tell the port of the datagram `work` of `socket`, which the core just took.
    #[inline(never)]
    pub fn tell<P: FramePort>(
        &mut self,
        port: &mut P,
        now: Instant,
        socket: &SocketId<B>,
        work: WorkId,
    ) -> Told {
        let Some(demand) = self.core.demand_of(now, socket, work) else {
            return Told::Waits;
        };
        let grant = demand.grant();
        match raised(port, &grant) {
            Way::Raised(_) => Told::Raised,
            Way::Later => Told::Waits,
            Way::Nowhere => {
                self.core
                    .reject(now, &grant, Outcome::Unreachable, &mut self.pool);
                Told::Ended
            }
        }
    }

    /// Tell the port of the works that may go, as many as `tells` says, and end those that no link of it reaches: a
    /// datagram [`Outcome::Unreachable`](crate::Outcome::Unreachable). The first that waits comes
    /// back, for [`Self::publish`].
    #[inline(never)]
    pub fn raise<P: FramePort, C: Count + ?Sized>(
        &mut self,
        port: &mut P,
        now: Instant,
        (tells, goes): (Tells, impl Fn(&Demand<B>) -> bool),
        count: &C,
    ) -> Option<Grant<B>> {
        let Self { core, pool } = self;
        // Certainly no work: nothing is walked.
        if core.idle() {
            return None;
        }
        loop {
            let mut demands = core.demands(now, count);
            // Leave the next that may go in `into`, and tell the port of it: its way, and none
            // behind the last.
            let mut follows = |into: &mut Option<Grant<B>>, onward: Onward| {
                match onward {
                    Onward::Here => {}
                    Onward::NextWay(last) => demands.next_way(last),
                    Onward::NextSource => demands.next_source(),
                }
                loop {
                    *into = None;
                    demands.step(into);
                    let grant = into.as_ref()?;
                    if goes(grant.demand()) {
                        return Some(raised(port, grant));
                    }
                }
            };
            let mut first = None;
            let mut other = None;
            let mut way = follows(&mut first, Onward::Here)?;
            loop {
                let onward = match way {
                    // All that waits belongs there, or waits for the one link.
                    Way::Raised(asked) if asked.is_any() => return first,
                    Way::Later => return first,
                    Way::Raised(_) if tells == Tells::Firsts => Onward::NextSource,
                    Way::Raised(_) => {
                        Onward::NextWay(other.as_ref().or(first.as_ref()).and_then(Grant::datagram))
                    }
                    Way::Nowhere => break,
                };
                let Some(next) = follows(&mut other, onward) else {
                    return first;
                };
                way = next;
            }
            // The one that no link reaches is the last that was left. Each pass ends one work, so
            // the walk behind it is shorter.
            if let Some(grant) = other.or(first) {
                core.reject(now, &grant, Outcome::Unreachable, pool);
            }
        }
    }

    /// Fill the next buffer that the port lends for what was [raised](Self::raise): with what `next`
    /// expects if the buffer is for it, or else with the first work of [`Self::demands`] that it
    /// is for. The frame is written there, and the
    /// core commits it before the buffer is answered. A declared work's
    /// data is `produce`'s to write, in the slot itself, once its headers are
    /// there; no other work calls it. It ends `Accepted` in
    /// this call and comes back in [`Transmitted::ended`] with its tag: its
    /// producer's one outcome, which no later end tells again. `count` hears the frame once it
    /// was written whole ([`Count::materialised`]).
    ///
    /// The port is told how many more wait that the buffer could have held: of the works that `goes`
    /// admits the first is what `next` expects from here on, and what its source has is counted, with what
    /// `behind` says lies on its way to that socket and was not taken yet.
    ///
    /// # Errors
    /// [`Unsent`]: without a buffer `next` is as it was, and else it expects nothing.
    pub fn publish<P: FramePort, C: Count + ?Sized>(
        &mut self,
        port: &mut P,
        now: Instant,
        next: &mut Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        (goes, behind): (impl Fn(&Demand<B>) -> bool, impl Fn(Flow) -> usize),
        count: &C,
    ) -> Result<Transmitted<T, CREDITS>, Unsent> {
        let another =
            |core: &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
             asked: Asked,
             next: &mut Option<Grant<B>>| {
                let takes =
                    |demand: &Demand<B>| is_for::<P>(asked, demand.goes_to()) && goes(demand);
                core.first(now, (asked.reaches, None), takes, count, next);
            };
        self.fill(port, now, (next, another), produce, (&goes, &behind), count)
    }

    /// Send the work that `next` has and no other, if the port lends a buffer for it now: for a port with
    /// one link and no order of its own. What goes behind it is in `next` then, as [`Self::publish`] leaves it.
    ///
    /// # Errors
    /// [`Unsent`].
    pub fn transmit<P: FramePort, C: Count + ?Sized>(
        &mut self,
        port: &mut P,
        now: Instant,
        next: &mut Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<T, CREDITS>, Unsent> {
        if let Some(grant) = next
            && raised(port, grant) == Way::Nowhere
        {
            self.core
                .reject(now, grant, Outcome::Unreachable, &mut self.pool);
            *next = None;
            return Err(Unsent::Nowhere);
        }
        let none = |_: &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
                    _,
                    next: &mut Option<Grant<B>>| *next = None;
        self.fill(port, now, (next, none), produce, (&goes, &|_| 0), count)
    }

    /// Fill the next buffer that the port lends with what `next` expects, or, where the buffer is not for that,
    /// with what `another` finds for it.
    fn fill<P: FramePort, C: Count + ?Sized>(
        &mut self,
        port: &mut P,
        now: Instant,
        (next, another): (
            &mut Option<Grant<B>>,
            impl FnOnce(
                &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
                Asked,
                &mut Option<Grant<B>>,
            ),
        ),
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        (goes, behind): (impl Fn(&Demand<B>) -> bool, impl Fn(Flow) -> usize),
        count: &C,
    ) -> Result<Transmitted<T, CREDITS>, Unsent> {
        let Self { core, pool } = self;
        // What the call below says, if the port has a buffer.
        let mut sent = Err(Unsent::NoBuffer);
        let lent = port.lend(|asked, slot| {
            // A grant stays where it lies: it is the longest of what goes round here.
            if !next
                .as_ref()
                .is_some_and(|grant| is_for::<P>(asked, grant.goes_to()))
            {
                another(core, asked, next);
            }
            let Some(grant) = &*next else {
                sent = Err(Unsent::NothingWaits);
                return Answer::Unused;
            };
            // Its frame is left before the walk below, which would lie on it.
            let unsent = match core.write_frame(now, grant, slot, produce) {
                Some(Ok(frame)) => {
                    counted(count, Count::materialised);
                    let (flow, (_, dscp)) = (grant.flow(), grant.goes_to());
                    let near = match asked.reaches {
                        Reaches::Station(_) => core.way(grant),
                        _ => None,
                    };
                    let ended = core.commit(now, grant, pool);
                    sent = Ok(Transmitted { ended, dscp });
                    let takes =
                        |demand: &Demand<B>| is_for::<P>(asked, demand.goes_to()) && goes(demand);
                    core.first(now, (asked.reaches, near), takes, count, next);
                    let of = next.as_ref().map_or(flow, Grant::flow);
                    let (runs, alike) = match (next.as_ref(), asked.reaches) {
                        (Some(next), Reaches::Everyone) => (core.source_of(next), Alike::All),
                        (Some(next), _) => core.waits_as(next),
                        (None, Reaches::Everyone) => (0, Alike::All),
                        (None, _) => (0, of.map_or(Alike::All, |of| core.rests(of))),
                    };
                    // What lies on its way to a socket is for nobody yet: it is counted while all that the socket has
                    // is for this buffer's.
                    let lies = match alike {
                        Alike::All => of.map_or(0, &behind),
                        Alike::Some => 0,
                    };
                    let lies = u8::try_from(lies).unwrap_or(u8::MAX);
                    let more = More::of(runs.saturating_add(lies));
                    return Answer::Written { frame, more };
                }
                Some(Err(FillFailed::SlotTooShort)) => {
                    core.reject(now, grant, Outcome::Rejected, pool);
                    Unsent::SlotTooShort
                }
                Some(Err(FillFailed::Declined(_))) => {
                    core.decline(grant, pool);
                    Unsent::Declined
                }
                // The work is no longer that one: nothing of it ends here.
                None => Unsent::Stale,
            };
            *next = None;
            sent = Err(unsent);
            Answer::Unused
        });
        match lent {
            Lent::One => sent,
            Lent::None => Err(Unsent::NoBuffer),
        }
    }

    /// Advance to `now`; see [`Core::tick`]. What waited too long ends.
    pub fn tick(
        &mut self,
        port: &impl FramePort,
        now: Instant,
        events: &mut impl EventSink<NetEvent>,
    ) {
        self.core.tick(now, &mut self.pool, events);
        if self.core.oldest().is_some_and(|until| until <= now) {
            let sleeps = |station| port.sleeps(station);
            self.core.expire(now, sleeps, &mut self.pool, events);
        }
    }

    /// Tell the core the port's link at `now`; see [`Core::link`].
    pub fn observe_link(&mut self, port: &impl FrameSource, now: Instant) -> LinkNews {
        self.core.link(now, port.link())
    }

    /// Whether a link of the port came or went since [`Self::observe_link`]: a port that reads its links with its
    /// frames has them in the middle of a turn.
    pub fn link_news(&self, port: &impl FrameSource) -> LinkNews {
        self.core.link_news(port.link())
    }

    /// See [`Core::configuration`].
    pub fn configuration(&self) -> Configuration {
        self.core.configuration()
    }

    /// See [`Core::configuration_changes`].
    pub const fn configuration_changes(&self) -> u32 {
        self.core.configuration_changes()
    }

    /// How often a socket's datagrams were prepared.
    #[cfg(test)]
    pub(crate) const fn prepares(&self) -> usize {
        self.core.prepares()
    }

    /// See [`Core::address_version`].
    pub const fn address_version(&self) -> u32 {
        self.core.address_version()
    }

    /// See [`Core::poll_deadline`].
    pub fn poll_deadline(&self) -> Option<Instant> {
        self.core.poll_deadline()
    }

    /// See [`Core::idle`].
    pub fn idle(&self) -> bool {
        self.core.idle()
    }

    /// See [`Core::walks_alike`].
    #[cfg(test)]
    pub(crate) fn walks_alike(&self, now: Instant) -> bool {
        self.core.walks_alike(now)
    }

    /// See [`Core::demands`].
    pub fn demands<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> impl Iterator<Item = Demand<B>> + Clone + 's {
        self.core.demands(now, count)
    }

    /// The ready work as the chain of iterators it was, for the test that
    /// compares the walk with it.
    #[cfg(test)]
    pub(crate) fn demands_chain<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> impl Iterator<Item = Demand<B>> + 's {
        self.core.demands_chain(now, count)
    }

    /// See [`Core::poll_demand`].
    pub fn poll_demand(&self, now: Instant) -> Option<Demand<B>> {
        self.core.poll_demand(now)
    }

    /// Take one received frame; see [`Core::input`].
    pub fn input(&mut self, now: Instant, frame: &[u8], events: &mut impl EventSink<NetEvent>) {
        self.core.input(now, frame, &mut self.pool, events);
    }

    /// Take one frame from the port, if one waits. A datagram for a lending
    /// socket keeps its buffer only with a loan of that socket's credit,
    /// taken before the port hands the buffer over; without one it is
    /// dropped with [`NotLent`] counted, and its buffer stays the port's.
    /// `count` hears a refusal for want of credit with the loans then out
    /// ([`Count::no_credit`]).
    pub fn take_frame<P, C: Count + ?Sized>(
        &mut self,
        port: &mut P,
        now: Instant,
        events: &mut impl EventSink<NetEvent>,
        count: &C,
    ) -> Intake<'m, B, P::Held>
    where
        P: FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    {
        let core = &mut self.core;
        let pool = &mut self.pool;
        let mut lent = None;
        let taken = port.take_frame(|frame, holding| {
            let Some(to) = core.input_view(now, frame, holding, pool, events) else {
                return Keep::Drop;
            };
            match pool.loans().lend(to.lender) {
                Ok(loan) => {
                    lent = Some((to, loan));
                    Keep::Keep
                }
                Err(refused) => {
                    if refused == NotLent::NoCredit {
                        counted(count, |count| count.no_credit(pool.loans().outstanding()));
                    }
                    report(events, || NetEvent::NotLent(refused));
                    Keep::Drop
                }
            }
        });
        match (taken, lent) {
            // A port that was asked to keep what it did not show: there is no such loan.
            (Taken::Copied(frame), _) => {
                let CopiedFrame {
                    destination,
                    source,
                    ether_type,
                    length,
                    place,
                } = frame;
                let place = place.into_block(pool);
                let frame = CopiedFrame {
                    destination,
                    source,
                    ether_type,
                    length,
                    place,
                };
                core.input_block(now, frame, pool, events);
                Intake::Read
            }
            (Taken::Returned(place), _) => {
                let block = place.into_block(pool);
                pool.give(block);
                Intake::Read
            }
            (Taken::Empty, None) => Intake::Empty,
            (Taken::Kept(frame), Some((to, loan))) => Intake::Lent(LentDatagram {
                flow: to.flow,
                remote: to.remote,
                to: to.to,
                data: to.data,
                frame,
                loan,
            }),
            // A port that kept what it was not asked to: the buffer goes back
            // with the drop.
            (Taken::Kept(_frame), None) => Intake::Read,
            // A port that kept nothing it was asked to: the loan ends here.
            (Taken::Empty | Taken::Read, Some((_, loan))) => {
                pool.loans().give_back(loan);
                Intake::Read
            }
            (Taken::Read, None) => Intake::Read,
        }
    }

    /// Give the port blocks to copy into, for as many frames as it has a cell for, counted toward
    /// `group`: never the pool's last one, which control work needs.
    pub fn give_places<P>(&mut self, port: &mut P, group: Group<B>, _right: CopyPlaces<SIZE>)
    where
        P: FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    {
        let pool = &mut self.pool;
        port.take_places(|| {
            P::CopyPlace::of(|| {
                if pool.free() > 1 {
                    pool.away(group).ok()
                } else {
                    None
                }
            })
        });
    }

    /// See [`Core::open`].
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open(&mut self, port: u16, dscp: Dscp) -> Result<SocketId<B>, OpenRefused> {
        self.core.open(port, dscp)
    }

    /// See [`Core::open_local`].
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open_local(&mut self, port: u16, dscp: Dscp) -> Result<SocketId<B>, OpenRefused> {
        self.core.open_local(port, dscp)
    }

    /// See [`Core::declare`].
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
        self.core.declare(now, socket, remote, length, tag)
    }

    /// See [`Core::withdraw_declared`].
    pub fn withdraw_declared(
        &mut self,
        socket: &SocketId<B>,
        state: impl FnMut(&T) -> TagState,
    ) -> usize {
        self.core.withdraw_declared(socket, state)
    }

    /// See [`Core::next_end`].
    pub fn next_end<C: Count + ?Sized>(
        &mut self,
        ends: &Ends<B>,
        count: &C,
    ) -> Option<SocketEnd<T, CREDITS>> {
        self.core.next_end(ends, count)
    }

    /// The writes of the neighbors until now.
    pub fn neighbor_writes(&self) -> NeighborWrites {
        self.core.neighbor_writes()
    }

    /// See [`Core::neighbors_changed`].
    pub const fn neighbors_changed(&self) -> u32 {
        self.core.neighbors_changed()
    }

    /// See [`Core::send`].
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
        self.core.send(now, socket, remote, block, credit)
    }

    /// See [`Core::receive`].
    ///
    /// # Errors
    /// [`StaleSocket`].
    pub fn receive(
        &mut self,
        socket: &SocketId<B>,
    ) -> Result<Option<Arrival<'m, B, SIZE>>, StaleSocket> {
        self.core.receive(socket)
    }

    /// See [`Core::next_undelivered`].
    pub fn next_undelivered(&mut self, socket: &SocketId<B>) -> Option<Undelivered> {
        self.core.next_undelivered(socket)
    }

    /// See [`Core::close`].
    ///
    /// # Errors
    /// [`StaleSocket`].
    pub fn close(&mut self, socket: SocketId<B>) -> Result<(), StaleSocket> {
        self.core.close(socket, &mut self.pool)
    }

    /// See [`Core::open_lending`]: the credit is granted from this owner's
    /// pool.
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open_lending(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
        credit: usize,
    ) -> Result<SocketId<B>, OpenRefused> {
        self.core
            .open_lending(port, dscp, group, credit, &mut self.pool)
    }

    /// See [`Core::open_in`].
    ///
    /// # Errors
    /// [`OpenRefused`].
    pub fn open_in(
        &mut self,
        port: u16,
        dscp: Dscp,
        group: Group<B>,
    ) -> Result<SocketId<B>, OpenRefused> {
        self.core.open_in(port, dscp, group)
    }

    /// See [`Core::to_hosts_within`].
    ///
    /// # Errors
    /// [`StaleSocket`].
    pub fn to_hosts_within(
        &mut self,
        socket: &SocketId<B>,
        time: TimeToLive,
    ) -> Result<(), StaleSocket> {
        self.core.to_hosts_within(socket, time)
    }

    /// See [`Core::to_groups_within`].
    ///
    /// # Errors
    /// [`StaleSocket`].
    pub fn to_groups_within(
        &mut self,
        socket: &SocketId<B>,
        time: TimeToLive,
    ) -> Result<(), StaleSocket> {
        self.core.to_groups_within(socket, time)
    }

    /// See [`Core::queued`].
    pub fn queued(&self) -> impl Iterator<Item = Queued<B>> + '_ {
        self.core.queued()
    }

    /// See [`Core::evict`].
    pub fn evict(&mut self, queued: Queued<B>, eviction: Eviction) -> Evicted {
        self.core.evict(queued, eviction, &mut self.pool)
    }

    /// The pool, for blocks to fill and blocks to give back.
    pub const fn pool(&mut self) -> &mut Pool<'m, B, SIZE> {
        &mut self.pool
    }

    /// See [`Core::begun`].
    #[cfg(test)]
    pub(crate) fn begun(&self) -> impl core::fmt::Debug + '_
    where
        B: core::fmt::Debug,
        T: core::fmt::Debug,
    {
        self.core.begun()
    }

    /// See [`Core::ends`].
    pub fn ends(&mut self) {
        self.core.ends(&mut self.pool);
    }

    /// See [`Core::begins`].
    pub fn begins(&mut self) {
        self.core.begins();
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
    G: Hears,
>
    NetworkOwner<
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        T,
        S,
        X,
        &'m mut Names<'m, B>,
        G,
    >
{
    /// See [`Core::look_up`].
    pub fn look_up(&mut self, now: Instant, asker: &Asker<B>, name: Name<'_>) {
        self.core.look_up(now, asker, name);
    }

    /// See [`Core::looked`].
    pub fn looked(&mut self, asker: &Asker<B>) -> Option<Looked> {
        self.core.looked(asker)
    }

    /// See [`Core::look_no_more`].
    pub fn look_no_more(&mut self, asker: &Asker<B>) {
        self.core.look_no_more(asker);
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
    G: Hears,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// The end of a connection behind [`Self::ends`], which gave it one if nothing else had:
    /// [`Ending::Retired`](crate::Ending::Retired). A peer's close is said only if all before it was
    /// read.
    pub fn leave(&mut self, id: ConnectionId<B>) -> End {
        self.core.leave(id, &mut self.pool)
    }

    /// See [`Core::connect`].
    ///
    /// # Errors
    /// [`ConnectRefused`].
    pub fn connect(
        &mut self,
        now: Instant,
        remote: Remote,
        options: ConnectionOptions,
        window: WindowBlocks,
    ) -> Result<ConnectionId<B>, ConnectRefused> {
        self.core
            .connect(now, remote, options, window, &mut self.pool)
    }

    /// See [`Core::listen`].
    ///
    /// # Errors
    /// [`ListenRefused`].
    pub fn listen(
        &mut self,
        port: u16,
        options: ListenOptions,
    ) -> Result<ListenerId<B>, ListenRefused> {
        self.core.listen(port, options)
    }

    /// See [`Core::accept`].
    pub fn accept(&mut self, id: &ListenerId<B>, window: WindowBlocks) -> Option<Accepted<B>> {
        self.core.accept(id, window, &self.pool)
    }

    /// See [`Core::unlisten`].
    pub fn unlisten(
        &mut self,
        now: Instant,
        id: ListenerId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        self.core.unlisten(now, id, &mut self.pool, events);
    }

    /// See [`Core::write`].
    ///
    /// # Errors
    /// [`WriteRefused`], with the block.
    pub fn write(
        &mut self,
        now: Instant,
        id: &ConnectionId<B>,
        block: Block<'m, B, SIZE>,
    ) -> Result<(), WriteRefused<'m, B, SIZE>> {
        self.core.write(now, id, block)
    }

    /// See [`Core::read`].
    ///
    /// # Errors
    /// [`NoBlock`]: there is text, and it needs a block that the pool has not: the
    /// next read after one came back has it.
    pub fn read(&mut self, id: &ConnectionId<B>) -> Result<Read<'m, B, SIZE>, NoBlock> {
        self.core.read(id, &mut self.pool)
    }

    /// See [`Core::finish`].
    pub fn finish(&mut self, now: Instant, id: &ConnectionId<B>) {
        self.core.finish(now, id, &mut self.pool);
    }

    /// See [`Core::abort`].
    pub fn abort(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) -> End {
        self.core.abort(now, id, &mut self.pool, events)
    }

    /// See [`Core::progress`].
    pub fn progress(&self, id: &ConnectionId<B>) -> Progress {
        self.core.progress(id)
    }

    /// See [`Core::stored`].
    pub fn stored(&self, id: &ConnectionId<B>) -> Stored {
        self.core.stored(id)
    }

    /// See [`Core::take_end`].
    ///
    /// # Errors
    /// [`NotEnded`], with the connection.
    pub fn take_end(&mut self, id: ConnectionId<B>) -> Result<End, NotEnded<B>> {
        self.core.take_end(id, &mut self.pool)
    }
}
