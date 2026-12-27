//! The one owner of a core, its pool and its port.

use crate::block::{CopyPlaces, PlaceOfBlocks};
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, CopiedFrame, FramePort, FrameSource, Keep, Lent, More, PortWakes, Taken, Way,
};
use oer_protocols_network_wire::ip::Dscp;

use crate::block::{Block, CoreBrand, Group, Pool};
use crate::dhcp::server::{NoServer, Serves};
use crate::diagnostics::{Count, counted};
use crate::interface::Interface;
use crate::loans::{Loan, NotLent};
use crate::machine::{
    Arrival, CommandId, CommandState, Configuration, Core, DatagramSize, Declined, Demand, Ends,
    Evicted, Eviction, FillFailed, Flow, Grant, NetEvent, OpenRefused, Outcome, Queued, Remote,
    RetiredResults, SendRefusal, SendRefused, SocketId, StaleSocket, TagState, Undelivered, WorkId,
};
use crate::payload::Payload;
use crate::tcp::table::{NoTcp, Streams};
use crate::tcp::{
    Accepted, ConnectRefused, ConnectionId, ConnectionOptions, Connects, End, ListenOptions,
    ListenRefused, ListenerId, NoBlock, NotEnded, Progress, Read, Stored, WindowBlocks,
    WriteRefused,
};

/// What a retired core hands on, each to its own owner.
#[derive(Debug)]
pub struct Retired<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const BLOCKS: usize,
    P,
    T = (),
    S = NoServer,
    X = NoTcp,
> {
    /// Its results, whenever their observers come.
    pub results: RetiredResults<B, SOCKETS, CREDITS, T>,
    pub pool: Pool<'m, B, SIZE, BLOCKS>,
    pub brand: CoreBrand<B>,
    pub port: P,
    /// The interface's DHCP server with its leases, if it had one: the next
    /// core of this interface goes on with it.
    pub server: Option<S>,
    /// Its connections' table, with an end for each, or [`NoTcp`].
    pub tcp: X,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const BLOCKS: usize,
    P,
    T,
    S,
    X: Connects<'m, B, SIZE>,
> Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>
{
    /// The end of a connection of the core, which the retirement gave it if
    /// nothing else had: [`Ending::Retired`](crate::Ending::Retired). A peer's
    /// close is said only if all before it was read.
    pub fn take_end(&mut self, id: ConnectionId<B>) -> End {
        self.tcp.leave(id, &mut self.pool)
    }
}

/// A frame that was written in the port's buffer.
#[derive(Debug, Eq, PartialEq)]
pub struct Transmitted<B, T> {
    /// The declared work that ended `Accepted` with this frame, with its producer's tag.
    pub ended: Option<(WorkId, T)>,
    /// What goes next, as the port was told that more waits.
    pub goes_next: Option<Grant<B>>,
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

/// Tell `port` that `grant`'s work waits, and hear whether there is a way for it.
fn raised<B, P: FramePort>(port: &mut P, grant: &Grant<B>) -> Way {
    let (destination, dscp) = grant.goes_to();
    port.raise(destination, P::priority(dscp))
}

/// Whether a buffer for `asked` is for a frame of that DSCP to `destination`.
fn is_for<P: FramePort>(asked: Asked, (destination, dscp): (Eui48, Dscp)) -> bool {
    asked.has(destination, P::priority(dscp))
}

/// The sole owner of a core, its pool and its port: the core takes and gives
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
    const BLOCKS: usize,
    P,
    T = (),
    S = NoServer,
    X = NoTcp,
> {
    core: Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X>,
    pool: Pool<'m, B, SIZE, BLOCKS>,
    port: P,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S>
{
    /// The owner of `brand`'s core, which carries no connections.
    pub fn new(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE, BLOCKS>,
        port: P,
    ) -> Self {
        Self::with_tcp(brand, interface, pool, port, NoTcp)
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
    const BLOCKS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
    /// The owner of `brand`'s core, whose connections are `tcp`'s.
    #[inline(always)]
    pub fn with_tcp(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE, BLOCKS>,
        port: P,
        tcp: X,
    ) -> Self {
        Self {
            core: Core::with_tcp(brand, interface, tcp),
            pool,
            port,
        }
    }

    /// Tell the port of every work that may go, and end those that no link of it reaches: a
    /// datagram [`Outcome::Unreachable`](crate::Outcome::Unreachable). The first that waits comes
    /// back, for [`Self::publish`].
    #[inline(never)]
    pub fn raise<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Option<Grant<B>> {
        let Self { core, pool, port } = self;
        // Certainly no work: nothing is walked.
        if core.idle() {
            return None;
        }
        loop {
            let mut first = None;
            let mut nowhere = None;
            for demand in core.demands(now, count).filter(|demand| goes(demand)) {
                let grant = demand.grant();
                let way = raised(port, &grant);
                if way == Way::Nowhere {
                    nowhere = Some(grant);
                    break;
                }
                first.get_or_insert(grant);
                match way {
                    // All that waits belongs there, or waits for the one link.
                    Way::Raised(asked) if asked.is_any() => break,
                    Way::Later => break,
                    Way::Raised(_) | Way::Nowhere => {}
                }
            }
            match nowhere {
                // Each pass ends one work, so the walk behind it is shorter.
                Some(grant) => core.reject(now, &grant, Outcome::Unreachable, pool),
                None => return first,
            }
        }
    }

    /// Fill the next buffer that the port lends for what was [raised](Self::raise): with
    /// `expected` if the buffer is for it, or else with the first work of [`Self::demands`] that it
    /// is for. The frame is written there, and the
    /// core commits it before the buffer is answered. A declared work's
    /// data is `produce`'s to write, in the slot itself, once its headers are
    /// there; no other work calls it. It ends `Accepted` in
    /// this call and comes back in [`Transmitted::ended`] with its tag: its
    /// producer's one outcome, which no later end tells again. `count` hears the frame once it
    /// was written whole ([`Count::materialised`]).
    ///
    /// The port is told whether more waits that the buffer could have held, of the works that
    /// `goes` admits; the first of them comes back, to be expected next.
    ///
    /// # Errors
    /// [`Unsent`].
    pub fn publish<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        expected: Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<B, T>, Unsent> {
        let picks = |core: &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X>,
                     asked: Asked| {
            expected
                .filter(|grant| is_for::<P>(asked, grant.goes_to()))
                .or_else(|| {
                    let takes =
                        |demand: &Demand<B>| is_for::<P>(asked, demand.goes_to()) && goes(demand);
                    core.first(now, takes, count).map(Demand::grant)
                })
        };
        self.fill(now, picks, produce, &goes, count)
    }

    /// Send the granted work and no other, if the port lends a buffer for it now: for a port with
    /// one link and no order of its own.
    ///
    /// # Errors
    /// [`Unsent`].
    pub fn transmit<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        grant: Grant<B>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<B, T>, Unsent> {
        if raised(&mut self.port, &grant) == Way::Nowhere {
            self.core
                .reject(now, &grant, Outcome::Unreachable, &mut self.pool);
            return Err(Unsent::Nowhere);
        }
        let picks = |_: &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X>,
                     asked: Asked| {
            Some(grant).filter(|grant| is_for::<P>(asked, grant.goes_to()))
        };
        self.fill(now, picks, produce, &goes, count)
    }

    /// Fill the next buffer that the port lends with the work that `picks` finds for it.
    fn fill<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        picks: impl FnOnce(
            &Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X>,
            Asked,
        ) -> Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<B, T>, Unsent> {
        let Self { core, pool, port } = self;
        // What the call below says, if the port has a buffer.
        let mut sent = Err(Unsent::NoBuffer);
        let lent = port.lend(|asked, slot| {
            let Some(grant) = picks(core, asked) else {
                sent = Err(Unsent::NothingWaits);
                return Answer::Unused;
            };
            // Its frame is left before the walk below, which would lie on it.
            match core.write_frame(now, &grant, slot, produce) {
                Some(Ok(frame)) => {
                    counted(count, Count::materialised);
                    let ended = core.commit(now, grant, pool);
                    let takes =
                        |demand: &Demand<B>| is_for::<P>(asked, demand.goes_to()) && goes(demand);
                    let next = core.first(now, takes, count).map(Demand::grant);
                    let more = if next.is_some() { More::Yes } else { More::No };
                    sent = Ok(Transmitted {
                        ended,
                        goes_next: next,
                    });
                    Answer::Written { frame, more }
                }
                Some(Err(FillFailed::SlotTooShort)) => {
                    core.reject(now, &grant, Outcome::Rejected, pool);
                    sent = Err(Unsent::SlotTooShort);
                    Answer::Unused
                }
                Some(Err(FillFailed::Declined(_))) => {
                    core.decline(&grant, pool);
                    sent = Err(Unsent::Declined);
                    Answer::Unused
                }
                // The work is no longer that one: nothing of it ends here.
                None => {
                    sent = Err(Unsent::Stale);
                    Answer::Unused
                }
            }
        });
        match lent {
            Lent::One => sent,
            Lent::None => Err(Unsent::NoBuffer),
        }
    }

    /// Advance to `now`; see [`Core::tick`]. What waited too long ends.
    pub fn tick(&mut self, now: Instant, events: &mut impl EventSink<NetEvent>) {
        self.core.tick(now, &mut self.pool, events);
        if self.core.oldest().is_some_and(|until| until <= now) {
            let port = &self.port;
            let sleeps = |station| port.sleeps(station);
            self.core.expire(now, sleeps, &mut self.pool, events);
        }
    }

    /// Tell the core the port's link at `now`; see [`Core::link`].
    pub fn observe_link(&mut self, now: Instant)
    where
        P: FrameSource,
    {
        self.core.link(now, self.port.link());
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
    ) -> impl Iterator<Item = Demand<B>> + Clone + 's {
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
    pub fn take_frame<C: Count + ?Sized>(
        &mut self,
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
        let taken = self.port.take_frame(|frame, holding| {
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
                let frame = CopiedFrame {
                    destination,
                    source,
                    ether_type,
                    length,
                    place: place.into_block(),
                };
                core.input_block(now, frame, pool, events);
                Intake::Read
            }
            (Taken::Returned(place), _) => {
                pool.give(place.into_block());
                Intake::Read
            }
            (Taken::Empty, None) => Intake::Empty,
            (Taken::Kept(frame), Some((to, loan))) => Intake::Lent(LentDatagram {
                flow: to.flow,
                remote: to.remote,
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
    pub fn give_places(&mut self, group: Group<B>, _right: CopyPlaces<SIZE>)
    where
        P: FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    {
        let pool = &mut self.pool;
        self.port.take_places(|| {
            P::CopyPlace::of(|| {
                if pool.free() > 1 {
                    pool.take_as(group).ok()
                } else {
                    None
                }
            })
        });
    }

    /// The port, and the pool that the blocks it copies into come home to: for whoever waits for
    /// them, since the core waits for nothing.
    pub const fn port_and_pool(&mut self) -> (&mut P, &mut Pool<'m, B, SIZE, BLOCKS>) {
        (&mut self.port, &mut self.pool)
    }

    /// End a burst of publications.
    pub fn flush(&mut self) {
        self.port.flush();
    }

    /// The port's wakes, for whoever waits on it: the core waits for nothing.
    pub const fn port_wakes(&mut self) -> &mut impl PortWakes
    where
        P: PortWakes,
    {
        &mut self.port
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

    /// See [`Core::next_declared_end`].
    pub fn next_declared_end<C: Count + ?Sized>(
        &mut self,
        ends: &Ends<B>,
        count: &C,
    ) -> Option<(WorkId, T, Outcome)> {
        self.core.next_declared_end(ends, count)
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
    ) -> Result<CommandId<B>, SendRefused<'m, B, SIZE>> {
        self.core.send(now, socket, remote, block)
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
    pub fn close(&mut self, socket: SocketId<B>) -> Result<CommandId<B>, StaleSocket> {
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

    /// See [`Core::queued`].
    pub fn queued(&self) -> impl Iterator<Item = Queued<B>> + '_ {
        self.core.queued()
    }

    /// See [`Core::evict`].
    pub fn evict(&mut self, queued: Queued<B>, eviction: Eviction) -> Evicted {
        self.core.evict(queued, eviction, &mut self.pool)
    }

    /// See [`Core::take_result`].
    pub fn take_result(&mut self, command: CommandId<B>) -> CommandState<B> {
        self.core.take_result(command)
    }

    /// See [`Core::next_end`].
    pub fn next_end<C: Count + ?Sized>(&mut self, ends: &Ends<B>, count: &C) -> Option<WorkId> {
        self.core.next_end(ends, count)
    }

    /// See [`Core::drop_observer`].
    pub fn drop_observer(&mut self, command: CommandId<B>) {
        self.core.drop_observer(command);
    }

    /// The pool, for blocks to fill and blocks to give back.
    pub const fn pool(&mut self) -> &mut Pool<'m, B, SIZE, BLOCKS> {
        &mut self.pool
    }

    /// The port, to read.
    pub const fn port(&self) -> &P {
        &self.port
    }

    /// End the core: results, pool, the next core's brand and the port all
    /// come back. See [`Core::retire`].
    pub fn retire(self) -> Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X> {
        let Self {
            core,
            mut pool,
            port,
            ..
        } = self;
        let (results, brand, server, tcp) = core.retire(&mut pool);
        Retired {
            results,
            pool,
            brand,
            port,
            server,
            tcp,
        }
    }

    #[cfg(test)]
    pub(crate) const fn port_mut(&mut self) -> &mut P {
        &mut self.port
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
    const BLOCKS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
    X: Connects<'m, B, SIZE>,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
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
