//! A local producer: work the network owner pulls from it, declares in the
//! core and lets it fill in the port's slot, all within the owner's turn.
//!
//! The service asks [`Produce::offer`] and makes each offer one
//! [`NetworkOwner::declare`](oer_protocols_network_core::NetworkOwner::declare),
//! the acceptance point: a refusal goes back through [`Produce::refused`],
//! and an accepted work has exactly one outcome, through [`Produce::ended`].
//! When the port gives the work a slot, [`Produce::fill`] writes its data
//! there, once, with no await between. The producer owns its data until
//! then; the core holds a place and no block.

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_protocols_network_contracts_ethernet::FramePort;
use oer_protocols_network_core::{
    Count, DatagramSize, Declined, Ends, Flow, Hears, Looks, NetworkOwner, OpenRefused, Outcome,
    Payload, Remote, SendRefusal, Serves, SocketEnd, SocketId, Streams, TagState, Undelivered,
    Whose, WorkId,
};

use crate::boundary::Bell;
use crate::observation::{LocalEvent, ServiceEvent};
use crate::service::TURN_FRAMES;

/// A source of datagrams the network owner calls in its own turn, on its own
/// hart: each call is synchronous and short.
///
/// The producer owns its data. Each work is named by a [`Self::Tag`] the
/// producer chooses, and a [`Work`] the service gives at acceptance. A
/// producer never reuses what an open tag names within one
/// [`Self::generation`]: it overwrites such data only in a new generation, or
/// keeps it until the work ends.
pub trait Produce {
    /// Names the data of one offer: typically its generation and its place.
    type Tag: Copy;

    /// The generation of the source. Any overwrite of what open tags name
    /// moves it; at its next turn the service then withdraws every declared
    /// work whose tag is [stale](Self::state).
    fn generation(&self) -> u32;

    /// Whether `tag`'s data is still the producer's to send. The service asks
    /// after a generation change and about a held offer; a fill answers it
    /// itself ([`Self::fill`]).
    fn state(&self, tag: Self::Tag) -> TagState;

    /// The next datagram to declare, or when to ask again. An offer handed
    /// here is answered once: by [`Self::refused`], or, once declared, by one
    /// [`Self::ended`].
    ///
    /// # Errors
    /// [`Next`]: nothing now.
    fn offer(&mut self, now: Instant) -> Result<Offer<Self::Tag>, Next>;

    /// Write every octet of `work`'s data into `data`, the declared length
    /// in the port's slot, front to back: what it writes is summed as it is
    /// written, so no pass reads it again. A fill consumes nothing: a
    /// refusal after it, by the device, means a later fill of the same work.
    ///
    /// The fill is the guarantee of identity: it finds the data of `work`'s
    /// tag once, and writes it only while it is the producer's to send, as
    /// [`Self::state`] would say; data a later generation or another datagram
    /// took the place of is never written for this work.
    ///
    /// # Errors
    /// [`Declined`]: the work ends [`Outcome::Declined`]. The tag's data is no
    /// longer the producer's: [`Declined::Stale`], nothing written. A fill
    /// that leaves part of `data` unwritten is declined as
    /// [`Declined::Unwritable`].
    fn fill(
        &mut self,
        now: Instant,
        work: Work<Self::Tag>,
        data: &mut Payload<'_>,
    ) -> Result<(), Declined>;

    /// The offer of `tag` was not declared, for `reason`. A final refusal
    /// ([`SendRefusal::TooLong`], [`SendRefusal::NoRoute`],
    /// [`SendRefusal::Stale`]) is the offer's one answer: the producer takes
    /// it out of what it offers until its own conditions change. A temporary
    /// one ([`SendRefusal::NoPlace`], [`SendRefusal::NeighborsFull`],
    /// [`SendRefusal::NoAddress`]) holds the producer's offers until what it
    /// lacks is released (a place, the neighbor counter, the address
    /// version), or until the
    /// held offer is stale: its generation moved or it is
    /// [stale](Self::state). The producer keeps the refused data.
    fn refused(&mut self, tag: Self::Tag, reason: SendRefusal);

    /// `work` ended with `outcome`, its one answer. Its data leaves the
    /// producer here, and the service sends it no second time.
    fn ended(&mut self, work: Work<Self::Tag>, outcome: Outcome);

    /// A datagram this producer's socket sent did not arrive, as somebody on the way
    /// says: a hint, of which [`Undelivered`] says how far it goes. No work is
    /// named, as its work ended before.
    fn undelivered(&mut self, word: Undelivered);

    /// Make `cx` the one the source's next change wakes, as `interest`
    /// names: with [`Interest::Offers`] new data too; with
    /// [`Interest::Changes`] only a move of [`Self::generation`] or an open
    /// or held tag gone [stale](Self::state), never new data alone. Return
    /// whether data waits that [`Self::offer`] has not handed out, looked at
    /// after registering, so data that comes between the two is missed by
    /// neither. The service reads [`Self::generation`] and
    /// [`Self::state`] itself for the changes. Ready is not also a wake.
    fn register(&mut self, cx: &mut Context<'_>, interest: Interest) -> Poll<()>;
}

/// What a waiting service can act on, which its producer's wake is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interest {
    /// The service asks for offers at its next turn: new data is a reason
    /// to wake.
    Offers,
    /// The service cannot declare a next offer now: a refused offer holds,
    /// or its open works are at the turn's budget. What frees it is a place,
    /// the neighbor counter, the address version or a publication, each in a
    /// turn of its own; the
    /// producer wakes only when it makes an open or held work stale.
    Changes,
}

/// A datagram a producer has ready: where it goes, its length and its tag.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Offer<T> {
    pub remote: Remote,
    /// The UDP payload's octets.
    pub length: DatagramSize,
    pub tag: T,
}

/// When a producer with nothing to offer has more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// At this time: the service's wait ends then.
    At(Instant),
    /// When the producer's own wake comes ([`Produce::register`]).
    Idle,
}

/// One accepted work: the identity the service gave it, and the producer's
/// tag of its data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work<T> {
    pub id: WorkId,
    pub tag: T,
}

/// The end flag of a producer's service, in storage the image lends: set
/// once the service will call its producer no more, by the network's end or the service's
/// drop. A new bind takes it back.
#[derive(Default)]
pub struct LocalEnd {
    ended: Bell,
}

impl LocalEnd {
    #[must_use]
    pub const fn new() -> Self {
        Self { ended: Bell::new() }
    }

    /// Whether the service ended: every outcome it knew came first.
    pub fn is_ended(&self) -> bool {
        self.ended.count() != 0
    }

    /// Wait until the service ended. The flag has one waiter's cell: one
    /// task waits here at a time.
    pub async fn ended(&self) {
        poll_fn(|cx| self.ended.poll(cx)).await;
    }
}

/// Sets the end flag when it goes, with the service's drop. The network's end
/// sets it too, after every outcome.
struct Ending<'a>(&'a LocalEnd);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.ended.ring();
    }
}

impl core::fmt::Debug for Ending<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Ending")
    }
}

/// Why a producer's socket did not open. A refusal changes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalRefused {
    /// The core refused the socket.
    Open(OpenRefused),
    /// The producer has its socket already.
    Bound,
}

/// What a held offer waits for.
#[derive(Clone, Copy, Debug)]
enum Waits {
    /// One of the producer's places to free.
    Place,
    /// The core's neighbor change counter to move from this value.
    Neighbors(u32),
    /// The interface's address version to move from this value.
    Address(u32),
}

/// A temporary refusal's hold: it belongs to the refused offer.
#[derive(Clone, Copy, Debug)]
struct Hold<T> {
    tag: T,
    generation: u32,
    waits: Waits,
}

/// Whether a producer's flow takes part in the rest of a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    In,
    /// A fill declined: out for the rest of the turn.
    Out,
}

/// How a producer's last offer step ended.
enum Asked<T> {
    /// The producer said it had no more.
    Exhausted,
    /// The producer said when it has more.
    At(Instant),
    /// At the turn's budget, which no wake of the producer's names.
    Spent,
    /// At an offer that was refused for now.
    Held(Hold<T>),
}

/// A producer's socket and what the service keeps with it.
struct Binding<B, T> {
    socket: SocketId<B>,
    /// The works open: declared, with no outcome given yet. Each one's
    /// record, its tag in it, is its core place.
    open: usize,
    /// The generation the open works were last checked against.
    generation: u32,
    asked: Asked<T>,
    /// Whether a fill declined this turn, which leaves the producer's flow
    /// out of the rest of it.
    part: Part,
}

/// Whether a producer is bound.
enum Stands<B, T> {
    Unbound,
    Bound(Binding<B, T>),
}

/// A service's producer, by value, with what the service keeps of it: its
/// socket, its open works and their tags, its hold, and the guard of its end
/// flag.
pub struct Producer<'a, B, P: Produce, const CREDITS: usize> {
    producer: P,
    stands: Stands<B, P::Tag>,
    /// Last, so it goes after the producer.
    ending: Ending<'a>,
}

impl<'a, B, P: Produce, const CREDITS: usize> Producer<'a, B, P, CREDITS> {
    /// `producer`, owned by value, for the service to call in its own turns once
    /// it is bound. `end` is the image's flag the service's end sets.
    pub const fn new(producer: P, end: &'a LocalEnd) -> Self {
        Self {
            producer,
            stands: Stands::Unbound,
            ending: Ending(end),
        }
    }

    pub(crate) const fn bound(&self) -> bool {
        matches!(self.stands, Stands::Bound(_))
    }

    pub(crate) fn bind(&mut self, socket: SocketId<B>) {
        self.ending.0.ended.take();
        self.stands = Stands::Bound(Binding {
            socket,
            open: 0,
            generation: 0,
            asked: Asked::Exhausted,
            part: Part::In,
        });
    }
}

impl<B, T: Copy> Binding<B, T> {
    /// Give `producer` each end that the core tells, and each word of a datagram that the network
    /// did not deliver. `count` hears each end told.
    fn deliver(
        &mut self,
        producer: &mut impl Produce<Tag = T>,
        owner: &mut impl Owner<B, T>,
        count: &impl Count,
    ) {
        // Only what the core told ended, each with its tag, once: open works
        // are not looked at.
        while let Some((id, tag, outcome)) = owner.next_declared_end(&self.socket.ends(), count) {
            self.open = self.open.saturating_sub(1);
            producer.ended(Work { id, tag }, outcome);
        }
        while let Some(word) = owner.next_undelivered(&self.socket) {
            producer.undelivered(word);
        }
    }
}

/// The next that `next` gives of a declared work. A producer's socket sends no other, and nobody hears of its close.
fn declared_end<T, const CREDITS: usize>(
    next: impl FnMut() -> Option<SocketEnd<T, CREDITS>>,
) -> Option<(WorkId, T, Outcome)> {
    core::iter::from_fn(next).find_map(|end| match end {
        SocketEnd::Work {
            work,
            whose: Whose::Produced(tag),
            outcome,
        } => Some((work, tag, outcome)),
        SocketEnd::Work {
            whose: Whose::Credit(_),
            ..
        }
        | SocketEnd::Closed => None,
    })
}

impl<T: Copy> Hold<T> {
    /// Whether what it waits for came.
    fn released<B>(&self, open: usize, credits: usize, owner: &impl Owner<B, T>) -> bool {
        match self.waits {
            Waits::Place => open < credits,
            Waits::Neighbors(seen) => owner.neighbors_changed() != seen,
            Waits::Address(seen) => owner.address_version() != seen,
        }
    }

    /// Whether the offer that was refused is no longer the producer's.
    fn stale(&self, producer: &impl Produce<Tag = T>) -> bool {
        self.generation != producer.generation() || producer.state(self.tag) == TagState::Stale
    }
}

/// When a producer is asked for offers next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextOffers {
    /// At the next turn, which no wake of the producer's asks for: the last one
    /// stopped asking, and its hold or its budget freed since.
    Now,
    /// Once a wake or its own time says so.
    Woken,
}

pub(crate) mod sealed {
    use super::{
        Context, Count, DatagramSize, Declined, Ends, EventSink, Flow, Instant, NextOffers,
        Outcome, Part, Payload, Poll, Remote, SendRefusal, ServiceEvent, SocketId, TagState,
        Undelivered, WorkId,
    };

    /// What a producer's part of the service asks of the core, whose place
    /// is each declared work's one record, its tag `T` in it.
    pub trait Owner<B, T> {
        fn declare(
            &mut self,
            now: Instant,
            socket: &SocketId<B>,
            remote: Remote,
            length: DatagramSize,
            tag: T,
        ) -> Result<WorkId, SendRefusal>;
        fn withdraw_declared(
            &mut self,
            socket: &SocketId<B>,
            state: impl FnMut(&T) -> TagState,
        ) -> usize;
        fn next_declared_end(
            &mut self,
            ends: &Ends<B>,
            count: &impl Count,
        ) -> Option<(WorkId, T, Outcome)>;
        fn next_undelivered(&mut self, socket: &SocketId<B>) -> Option<Undelivered>;
        fn neighbors_changed(&self) -> u32;
        fn address_version(&self) -> u32;
    }

    /// A service's producers: none (`()`), or one [`super::Producer`].
    pub trait Local<B, const CREDITS: usize> {
        /// What the core keeps of each declared work for its producer.
        type Tag: Copy;

        /// A turn begins: no fill declined in it yet. Whether the producer's flow took part in the last one to its
        /// end.
        fn turn_begins(&mut self) -> Part;

        /// The offer step: withdraw what a new generation left stale,
        /// deliver what ended, then ask and declare within the hold rules
        /// and the turn's budget.
        fn offers(
            &mut self,
            now: Instant,
            owner: &mut impl Owner<B, Self::Tag>,
            events: &mut impl EventSink<ServiceEvent>,
            count: &impl Count,
        );

        /// Fill `work`'s data, named by `tag`, in the port's slot, while it
        /// is current.
        ///
        /// # Errors
        /// [`Declined`].
        fn fill(
            &mut self,
            now: Instant,
            work: WorkId,
            tag: Self::Tag,
            data: &mut Payload<'_>,
        ) -> Result<(), Declined>;

        /// The port took `work`'s frame: its one outcome, `Accepted`, given
        /// in the publication itself.
        fn accepted(&mut self, work: WorkId, tag: Self::Tag);

        /// A fill declined: the producer's flow is out of the rest of the
        /// turn.
        fn declined(&mut self);

        /// The flow the rest of the turn leaves out.
        fn filtered(&self) -> Option<Flow>;

        /// Deliver every outcome the core knows. `count`
        /// hears each end told.
        fn deliver(
            &mut self,
            owner: &mut impl Owner<B, Self::Tag>,
            events: &mut impl EventSink<ServiceEvent>,
            count: &impl Count,
        );

        /// Register the producer for what the service can act on now;
        /// ready if some is here already.
        fn register(
            &mut self,
            cx: &mut Context<'_>,
            events: &mut impl EventSink<ServiceEvent>,
        ) -> Poll<()>;

        /// When the producer said it has more.
        fn deadline(&self) -> Option<Instant>;

        /// When the producer is asked for offers next.
        fn next_offers(&self, owner: &impl Owner<B, Self::Tag>) -> NextOffers;

        /// The network ended: each open work's outcome, and then the end flag. It is bound anew for
        /// the next run.
        fn ends(&mut self, owner: &mut impl Owner<B, Self::Tag>);
    }
}

use sealed::{Local, Owner};

/// A service's producers: `()` for none, at no cost, or one [`Producer`].
pub trait Producers<B, const CREDITS: usize>: Local<B, CREDITS> {}

impl<B, const CREDITS: usize> Producers<B, CREDITS> for () {}

impl<B, P: Produce, const CREDITS: usize> Producers<B, CREDITS> for Producer<'_, B, P, CREDITS> {}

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
> Owner<B, T> for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    fn declare(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        length: DatagramSize,
        tag: T,
    ) -> Result<WorkId, SendRefusal> {
        Self::declare(self, now, socket, remote, length, tag)
    }

    fn withdraw_declared(
        &mut self,
        socket: &SocketId<B>,
        state: impl FnMut(&T) -> TagState,
    ) -> usize {
        Self::withdraw_declared(self, socket, state)
    }

    fn next_declared_end(
        &mut self,
        ends: &Ends<B>,
        count: &impl Count,
    ) -> Option<(WorkId, T, Outcome)> {
        declared_end(|| self.next_end(ends, count))
    }

    fn next_undelivered(&mut self, socket: &SocketId<B>) -> Option<Undelivered> {
        Self::next_undelivered(self, socket)
    }

    fn neighbors_changed(&self) -> u32 {
        Self::neighbors_changed(self)
    }

    fn address_version(&self) -> u32 {
        Self::address_version(self)
    }
}

/// The core as its producer asks it, with the port that hears of each work as it is declared.
pub(crate) struct Telling<'a, O, P> {
    pub(crate) owner: &'a mut O,
    pub(crate) port: &'a mut P,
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
    P: FramePort,
> Owner<B, T>
    for Telling<
        '_,
        NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
        P,
    >
{
    fn declare(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        length: DatagramSize,
        tag: T,
    ) -> Result<WorkId, SendRefusal> {
        let work = self.owner.declare(now, socket, remote, length, tag)?;
        // One that ended for want of a way is told as every end is.
        self.owner.tell(self.port, now, socket, work);
        Ok(work)
    }

    fn withdraw_declared(
        &mut self,
        socket: &SocketId<B>,
        state: impl FnMut(&T) -> TagState,
    ) -> usize {
        self.owner.withdraw_declared(socket, state)
    }

    fn next_declared_end(
        &mut self,
        ends: &Ends<B>,
        count: &impl Count,
    ) -> Option<(WorkId, T, Outcome)> {
        declared_end(|| self.owner.next_end(ends, count))
    }

    fn next_undelivered(&mut self, socket: &SocketId<B>) -> Option<Undelivered> {
        self.owner.next_undelivered(socket)
    }

    fn neighbors_changed(&self) -> u32 {
        self.owner.neighbors_changed()
    }

    fn address_version(&self) -> u32 {
        self.owner.address_version()
    }
}

impl<B, const CREDITS: usize> Local<B, CREDITS> for () {
    type Tag = ();

    #[inline(always)]
    fn turn_begins(&mut self) -> Part {
        Part::In
    }

    #[inline(always)]
    fn offers(
        &mut self,
        _now: Instant,
        _owner: &mut impl Owner<B, Self::Tag>,
        _events: &mut impl EventSink<ServiceEvent>,
        _count: &impl Count,
    ) {
    }

    /// No work of a service without a producer is declared, so no frame
    /// asks for this.
    #[inline(always)]
    fn fill(
        &mut self,
        _now: Instant,
        _work: WorkId,
        _tag: (),
        _data: &mut Payload<'_>,
    ) -> Result<(), Declined> {
        Err(Declined::Stale)
    }

    /// No work of a service without a producer is declared.
    #[inline(always)]
    fn accepted(&mut self, _work: WorkId, _tag: ()) {}

    #[inline(always)]
    fn declined(&mut self) {}

    #[inline(always)]
    fn filtered(&self) -> Option<Flow> {
        None
    }

    #[inline(always)]
    fn deliver(
        &mut self,
        _owner: &mut impl Owner<B, Self::Tag>,
        _events: &mut impl EventSink<ServiceEvent>,
        _count: &impl Count,
    ) {
    }

    #[inline(always)]
    fn register(
        &mut self,
        _cx: &mut Context<'_>,
        _events: &mut impl EventSink<ServiceEvent>,
    ) -> Poll<()> {
        Poll::Pending
    }

    #[inline(always)]
    fn deadline(&self) -> Option<Instant> {
        None
    }

    #[inline(always)]
    fn next_offers(&self, _owner: &impl Owner<B, ()>) -> NextOffers {
        NextOffers::Woken
    }

    #[inline(always)]
    fn ends(&mut self, _owner: &mut impl Owner<B, ()>) {}
}

impl<B, P: Produce, const CREDITS: usize> Local<B, CREDITS> for Producer<'_, B, P, CREDITS> {
    type Tag = P::Tag;

    fn turn_begins(&mut self) -> Part {
        match &mut self.stands {
            Stands::Bound(binding) => core::mem::replace(&mut binding.part, Part::In),
            Stands::Unbound => Part::In,
        }
    }

    fn offers(
        &mut self,
        now: Instant,
        owner: &mut impl Owner<B, Self::Tag>,
        events: &mut impl EventSink<ServiceEvent>,
        count: &impl Count,
    ) {
        let Self {
            producer, stands, ..
        } = self;
        let Stands::Bound(binding) = stands else {
            return;
        };
        let generation = producer.generation();
        if generation != binding.generation {
            binding.generation = generation;
            let withdrawn = owner.withdraw_declared(&binding.socket, |tag| producer.state(*tag));
            for _ in 0..withdrawn {
                report(events, || ServiceEvent::Local(LocalEvent::Withdrawn));
            }
        }
        // What a withdrawal or a tick ended frees its place first.
        binding.deliver(producer, owner, count);
        // A hold belongs to its refused offer: a stale one gives way.
        if let Asked::Held(hold) = &binding.asked
            && !hold.released(binding.open, CREDITS, owner)
            && !hold.stale(producer)
        {
            return;
        }
        for _ in 0..TURN_FRAMES {
            if binding.open >= TURN_FRAMES {
                break;
            }
            let offer = match producer.offer(now) {
                Ok(offer) => offer,
                Err(Next::At(at)) => {
                    binding.asked = Asked::At(at);
                    return;
                }
                Err(Next::Idle) => {
                    binding.asked = Asked::Exhausted;
                    return;
                }
            };
            report(events, || ServiceEvent::Local(LocalEvent::Offered));
            match owner.declare(now, &binding.socket, offer.remote, offer.length, offer.tag) {
                // Its place keeps its tag: the work's one record.
                Ok(_work) => binding.open = binding.open.saturating_add(1),
                Err(reason) => {
                    producer.refused(offer.tag, reason);
                    let waits = match reason {
                        SendRefusal::NoPlace => Waits::Place,
                        SendRefusal::NeighborsFull => Waits::Neighbors(owner.neighbors_changed()),
                        SendRefusal::NoAddress => Waits::Address(owner.address_version()),
                        SendRefusal::TooLong | SendRefusal::NoRoute | SendRefusal::Stale => {
                            report(events, || ServiceEvent::Local(LocalEvent::Refused));
                            continue;
                        }
                    };
                    report(events, || ServiceEvent::Local(LocalEvent::Held));
                    binding.asked = Asked::Held(Hold {
                        tag: offer.tag,
                        generation,
                        waits,
                    });
                    return;
                }
            }
        }
        // The budget is spent with more to ask: the next turn asks again.
        binding.asked = Asked::Spent;
    }

    fn fill(
        &mut self,
        now: Instant,
        work: WorkId,
        tag: P::Tag,
        data: &mut Payload<'_>,
    ) -> Result<(), Declined> {
        // The core's place gave the tag; the guarantee of identity is the
        // fill's own: it finds the tag's data once and declines what is no
        // longer the producer's.
        self.producer.fill(now, Work { id: work, tag }, data)
    }

    fn accepted(&mut self, work: WorkId, tag: P::Tag) {
        if let Stands::Bound(binding) = &mut self.stands {
            binding.open = binding.open.saturating_sub(1);
        }
        self.producer
            .ended(Work { id: work, tag }, Outcome::Accepted);
    }

    fn declined(&mut self) {
        if let Stands::Bound(binding) = &mut self.stands {
            binding.part = Part::Out;
        }
    }

    fn filtered(&self) -> Option<Flow> {
        match &self.stands {
            Stands::Bound(Binding {
                socket,
                part: Part::Out,
                ..
            }) => Some(socket.flow()),
            Stands::Bound(_) | Stands::Unbound => None,
        }
    }

    fn deliver(
        &mut self,
        owner: &mut impl Owner<B, Self::Tag>,
        _events: &mut impl EventSink<ServiceEvent>,
        count: &impl Count,
    ) {
        if let Stands::Bound(binding) = &mut self.stands {
            binding.deliver(&mut self.producer, owner, count);
        }
    }

    fn register(
        &mut self,
        cx: &mut Context<'_>,
        events: &mut impl EventSink<ServiceEvent>,
    ) -> Poll<()> {
        let Stands::Bound(binding) = &self.stands else {
            return Poll::Pending;
        };
        let hold = match &binding.asked {
            Asked::Held(hold) => Some(hold),
            Asked::Exhausted | Asked::At(_) | Asked::Spent => None,
        };
        // Held, or at the budget of open works, the service asks nothing at
        // its next turn: what frees it comes in a turn of its own.
        let interest = if hold.is_some() || binding.open >= TURN_FRAMES {
            Interest::Changes
        } else {
            Interest::Offers
        };
        report(events, || ServiceEvent::Local(LocalEvent::Waits(interest)));
        let data = self.producer.register(cx, interest).is_ready();
        // What the next turn acts on, read after registering: new data while
        // it would ask, a new generation, or a hold gone stale.
        let changed = self.producer.generation() != binding.generation;
        let stale = hold.is_some_and(|hold| hold.stale(&self.producer));
        if (interest == Interest::Offers && data) || changed || stale {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match &self.stands {
            Stands::Bound(Binding {
                asked: Asked::At(at),
                ..
            }) => Some(*at),
            Stands::Bound(_) | Stands::Unbound => None,
        }
    }

    fn next_offers(&self, owner: &impl Owner<B, P::Tag>) -> NextOffers {
        let Stands::Bound(binding) = &self.stands else {
            return NextOffers::Woken;
        };
        let now = match &binding.asked {
            Asked::Exhausted | Asked::At(_) => false,
            Asked::Spent => true,
            Asked::Held(hold) => {
                hold.released(binding.open, CREDITS, owner) || hold.stale(&self.producer)
            }
        };
        if now && binding.open < TURN_FRAMES {
            NextOffers::Now
        } else {
            NextOffers::Woken
        }
    }

    fn ends(&mut self, owner: &mut impl Owner<B, P::Tag>) {
        self.deliver(owner, &mut (), &());
        self.stands = Stands::Unbound;
        // After every outcome.
        self.ending.0.ended.ring();
    }
}
