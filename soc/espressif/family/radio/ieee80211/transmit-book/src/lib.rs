//! The book of a port's transmit buffers.
//!
//! The port holds `N` buffers for the installation's life. The book keeps
//! their order in plain data: what each buffer is ([`Buffer`]), and of a laid
//! one its frame whole, the memory, the engine's record and what the device
//! answered of its lay, carried and never read; a link a buffer; a
//! list a logical queue of the engine's ([`TxQueuePlace`]), of which there are
//! `QUEUES`; the free list. Every buffer
//! is in exactly one list or lent. A queue's
//! access category sends through one of the device's `H` hardware queues,
//! fixed where the book is placed, so several lists send through one: a
//! frame waits behind its own queue's alone.
//!
//! A lending takes the free list's head and gives its memory out, for a queue's next
//! frame ([`Room`]). It comes back once, unused, and is free, or for a lay, whose
//! writer is given the front's octets; the device completes the buffer, and it is
//! linked at its queue's tail. So a queue's order is that of its lays. A publication
//! asks the engine's [`Publish`] of the head's record which PPDU it begins
//! and, for an aggregate, of each next record whether it joins. A chain is of one seal: a frame
//! of another than the head's ends it, and the engine is not asked about it. The key is asked
//! as a sealed chain starts, and an open one starts without a question. The
//! device links the frames as they come, by index, and they stay in their
//! list. The book counts them as it gives them and makes the chain's
//! value, its [`Chain`]: its queue and its count, with which the linked
//! chain alone starts. The device carries that value as a type it cannot
//! make, holds the publication the chain was linked with by its kind, and
//! gives both back at the settlement with the chain's end ([`Sent`]): the
//! book walks that many frames from that queue's head, one that leaves
//! moved to the free list, one kept marked Retry where it lies.
//!
//! The chain out of a queue is its list's first frames, so a withdrawal of
//! the frame after them touches nothing the hardware reads, and waits for
//! no air.
//!
//! A list keeps its length as it links and unlinks a buffer, so a read of
//! a queue answers at once. The device's stop ends each chain on the
//! air as aborted and leaves every list as it was: the engine settles
//! those chains and withdraws what rests.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests;

use core::ops::Deref;
use oer_portable_memory_dma::arena::{Home, Keeps, Loan};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, Behind, ByCategory, ByContender, CHAIN_FRAMES, ChainKey, ChainLength,
    Contention, Delivery, Elsewhere, Exchange, FrameRoom, Frames, FrontLength, HardwareIs,
    Ieee80211Capabilities, InterfaceRole, Joins, Laying, LayingBlock, NoBuffer, NotLaid, Ppdu,
    Prepared, Protection, Publish, Published, QueueNow, RemainingLifetime, Seal, Sent, SentOf,
    Settlement, SinglePpdu, Start, TxContender, TxPort, TxQueue, TxQueuePlace, TxQueueSet, TxTypes,
    UnitOffset,
};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;

/// A hardware queue's air as a read of it answers, with the value of the
/// chain out the device carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AirIs<C> {
    /// No chain out.
    Free,
    /// The chain `C` is on the air.
    Sending(C),
    /// The chain `C` ended: its settlement comes first.
    Ended(C),
}

/// The book's value of a chain out: the engine's queue `Q` it went from and
/// how many frames the book gave. Only the book makes it; a device carries
/// it as its generic `C`, plain data, from the send to the settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chain<Q> {
    queue: Q,
    count: ChainLength,
}

/// What a settlement answers, its hardware queue free from then on: the chain's
/// value `C` the device was given at the send, and the chain as it went, `W`
/// ([`SentBy`]).
pub struct Settled<C, W, N> {
    /// The chain's value, given back.
    pub chain: C,
    /// The chain that was ready behind it, which goes now or is none.
    pub next: Option<N>,
    /// What went of the publication the chain was linked with, and how it
    /// ended: of one kind, by type.
    pub sent: W,
}

/// The chip's atoms over `N` buffers of `BYTES` bytes and `H` hardware
/// queues, a chain out carried as `C` and sent as the engine's
/// publications at rates of the capabilities `K`. A publication is of the call that links and starts
/// its chain; what the device's state of a queue holds from there to the settlement is what went of
/// it, as plain values. Its stop ends each chain on the air: the chain has ended
/// aborted.
pub trait Device<const N: usize, const BYTES: usize, const H: usize, C: Copy, K>:
    DeviceTypes
{
    /// A hardware queue's free view.
    type Free<'d>: Links<N, K, Laid = Self::Laid, Memory = Self::Memory, Linked: Linked<C>>
    where
        Self: 'd;
    /// The view of a hardware queue with a chain out, behind which one may be ready.
    type Behind<'d>: Links<N, K, Laid = Self::Laid, Memory = Self::Memory, Linked: Rests<C>>
    where
        Self: 'd;
    /// An ended chain.
    type Ended<'d>: Ended<C, Sent = SentBy<Self>>
    where
        Self: 'd;

    /// What the air of `hardware` is now, with the value of its chain out,
    /// read and changing nothing.
    fn air_is(&self, hardware: Index<H>) -> AirIs<C>;

    /// The free view of `hardware`; `None`: a chain is out.
    fn free(&mut self, hardware: Index<H>) -> Option<Self::Free<'_>>;

    /// The value of the chain that is ready on `hardware`, read and changing nothing.
    fn ready_is(&self, hardware: Index<H>) -> Option<C>;

    /// The view of `hardware` with a chain out that has not ended as the device knows; what was
    /// ready there is none. `None`: no such chain is.
    fn behind(&mut self, hardware: Index<H>) -> Option<Self::Behind<'_>>;

    /// What is ready on `hardware` is none.
    fn unready(&mut self, hardware: Index<H>);

    /// A chain that ended and is not settled, one the stop ended among
    /// them. Which hardware queue ended is the hardware's to say: it is
    /// asked once a call, of all the chains on the air. The end
    /// stays where it lies, in the hardware or in the device's state, until
    /// the settlement takes it, so a view let go loses none. `None`: no chain ended.
    fn ended(&mut self) -> Option<Self::Ended<'_>>;

    /// Lay a frame of the interface `I`, which goes with `seal` and whose MPDU of `length` octets
    /// is written in `memory`, that of `buffer`, which no list and no chain holds: the device
    /// writes what goes around the MPDU. The answer is what a chain this frame goes in needs of the
    /// lay, which the book keeps beside the frame's record and gives with
    /// the frame at each link.
    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<N>,
        memory: &mut Self::Memory,
        seal: Seal,
        length: Length<BYTES>,
    ) -> Self::Laid;

    /// Lend the MPDU of the frame laid in `memory`, that of a buffer which no chain
    /// holds, to `write`: its bytes, as long as `laid`, the lay's answer, says, and no
    /// more. The air of every hardware queue is as it is: a buffer that no chain
    /// holds the hardware does not read.
    fn rewrite(
        &mut self,
        frame: (Index<N>, Self::Laid),
        memory: &mut Self::Memory,
        write: impl FnOnce(&mut [u8]),
    );
}

/// A laid frame as the book gives it to a chain: its place, what its lay answered, and the memory of
/// its buffer, in which the device writes what goes around the MPDU of this chain.
pub struct Laid<'m, M, L, const N: usize> {
    /// The place, which is the buffer's in the book.
    pub at: Index<N>,
    /// What the lay answered.
    pub laid: L,
    /// The buffer's memory, which no chain holds yet.
    pub memory: &'m mut M,
}

/// The view of a hardware queue that links a chain: the free queue's, whose chain starts
/// ([`Linked`]), or that of one with a chain out, whose chain rests behind it ([`Rests`]). What it
/// links holds the publication's plain values, and nothing of the call that made them.
pub trait Links<const N: usize, K>: Sized {
    /// The chain linked, and neither started nor at rest.
    type Linked;
    /// An aggregate whose frames are being linked.
    type Linking: Linking<N, Laid = Self::Laid, Memory = Self::Memory, Linked = Self::Linked>;
    /// What a lay answered of its frame.
    type Laid;
    /// The memory of a buffer.
    type Memory;

    /// Link `frame` alone, as a single MPDU sent as `plan` says.
    fn link_single<'c>(
        self,
        frame: Laid<'_, Self::Memory, Self::Laid, N>,
        plan: &SinglePpdu<'c, K>,
    ) -> Self::Linked;

    /// Link the first frame of one aggregate sent as `plan` says; behind it comes the one at
    /// `next`, or none.
    fn link_aggregate<'c>(
        self,
        first: Laid<'_, Self::Memory, Self::Laid, N>,
        next: Option<Index<N>>,
        plan: &AggregatePpdu<'c, K>,
    ) -> Self::Linking;
}

/// An aggregate whose frames are being linked, in their order.
pub trait Linking<const N: usize>: Sized {
    /// The chain linked and not yet started.
    type Linked;
    /// What a lay answered of its frame.
    type Laid;
    /// The memory of a buffer.
    type Memory;

    /// Link the frame that the one before named as its next; behind it comes the one at `next`, or
    /// none.
    fn frame(&mut self, frame: Laid<'_, Self::Memory, Self::Laid, N>, next: Option<Index<N>>);

    /// The chain, its last frame linked: the one behind which none came.
    fn linked(self) -> Self::Linked;
}

/// A linked chain: it alone starts, with the book's value of it.
pub trait Linked<C>: Sized {
    /// Start the chain behind the exchange `protection`, sealed by `key`, or open when there is
    /// none, with `contention`, its category's AIFSN and the backoff drawn for this
    /// start, and `lifetime`, the time its frames have left to live,
    /// carrying `chain` to its settlement. The device writes them with
    /// the start and keeps `protection` alone, in what it says went.
    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        protection: Protection,
        key: Option<ChainKey>,
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    );
}

/// A chain linked behind one that is out: it alone becomes ready.
pub trait Rests<C>: Sized {
    /// The chain is ready, to go behind the exchange `protection`, sealed by `key`, carrying `chain`.
    /// It is started at the settlement of the one before it ([`Settled::next`]), or never.
    fn rest(self, chain: C, protection: Protection, key: Option<ChainKey>);
}

/// A ready chain whose hardware queue is free, the one before it settled there. Let go, it is none.
pub trait Next<C>: Sized {
    /// The chain's value.
    fn chain(&self) -> C;

    /// Start it, as [`Linked::start`] does.
    fn start<K: Ieee80211Capabilities>(
        self,
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    );
}

/// An ended chain.
pub trait Ended<C>: Sized {
    /// The chain as it went.
    type Sent;
    /// The chain that was ready behind it.
    type Next: Next<C>;
    /// The chain detached under the hardware's proof, its value and its
    /// publication given back with its end. `None`: nothing to
    /// settle yet. Either its frames are on the air after all, and the
    /// chain ends once more; or the hardware held the chain, which it must
    /// not do: the device raised the port's indication, and its hardware
    /// queue gives nothing until the stop, so no later [`Device::ended`]
    /// gives this chain before it.
    ///
    /// All that the hardware says of the end is read by then: the start of [`Settled::next`] writes the
    /// same words over.
    fn settle(self) -> Option<Settled<C, Self::Sent, Self::Next>>;
}

/// A buffer as a list keeps it: an octet, since an engine has a list a peer
/// and TID.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Place<const N: usize>(u8);

impl<const N: usize> Place<N> {
    const FIRST: Self = Self(0);

    const fn of(at: Index<N>) -> Self {
        Self(at.to_u8())
    }

    /// The buffer, whose octet it is.
    fn at(self) -> Index<N> {
        Index::residue(usize::from(self.0))
    }
}

/// A list over the buffers: its first and last buffers and its length, an
/// octet each. The two buffers are read only while the length is not zero.
#[derive(Clone, Copy)]
struct List<const N: usize> {
    head: Place<N>,
    tail: Place<N>,
    length: u8,
}

impl<const N: usize> List<N> {
    const EMPTY: Self = Self {
        head: Place::FIRST,
        tail: Place::FIRST,
        length: 0,
    };

    /// How many buffers it has.
    const fn length(self) -> Length<N> {
        Length::clamped(self.length as usize)
    }

    /// `at` linked at the tail.
    fn push(&mut self, links: &mut [Place<N>; N], at: Index<N>) {
        let place = Place::of(at);
        if self.length == 0 {
            self.head = place;
        } else {
            *self.tail.at().slot(links) = place;
        }
        self.tail = place;
        self.length = self.length().increment().to_u8();
    }

    /// `at`, whose list buffer before is `before`, unlinked.
    fn unlink(&mut self, links: &mut [Place<N>; N], before: Option<Index<N>>, at: Index<N>) {
        let next = at.read(links);
        match before {
            None => self.head = next,
            Some(before) => {
                *before.slot(links) = next;
                if self.tail == Place::of(at) {
                    self.tail = Place::of(before);
                }
            }
        }
        self.length = self.length().decrement().to_u8();
    }
}

/// A frame that lies in its buffer: what a queue's list holds, whole.
struct Lies<R, M, L> {
    /// The buffer's memory.
    memory: M,
    /// What the device answered of the lay, given with the frame to each chain it goes in: carried
    /// and never read here.
    laid: L,
    /// What it was laid with: every frame of a chain has the same.
    seal: Seal,
    /// The engine's record, carried and never read here.
    record: R,
}

/// What a buffer is: its memory `M` lies here while it is free or has a frame, and is somebody's
/// while it is out, for one of the engine's queues `Q` or for none.
///
/// A queue's list holds buffers with a frame, and the free list free ones: that follows from the
/// order of the book's own calls, and a list holds indices. Whoever walks a list asks each buffer
/// for its frame ([`Self::lies`]), and the walk ends where there is none.
// Its own tag and no gap in `M`'s values: the first variant is zero whatever `M` is.
#[repr(u8)]
enum Buffer<Q, R, M, L> {
    /// Out, for nobody: free as it comes back. The first, so that a new book is zeros.
    Disowned,
    /// Free.
    Free(M),
    /// Laid, or in a chain.
    Lies(Lies<R, M, L>),
    /// Out, for this queue's next frame.
    Lent(Q),
    /// Out, for a frame that somebody encodes whole, of no queue yet.
    Block,
}

/// Whom a buffer that is taken is for.
enum Out<Q> {
    /// This queue's next frame.
    For(Q),
    /// A frame that somebody encodes whole.
    Encoded,
}

impl<Q, R, M, L> Buffer<Q, R, M, L> {
    /// The frame that lies in it.
    const fn lies(&self) -> Option<&Lies<R, M, L>> {
        match self {
            Self::Lies(lies) => Some(lies),
            Self::Free(_) | Self::Lent(_) | Self::Disowned | Self::Block => None,
        }
    }

    /// The same, to be written.
    const fn lies_mut(&mut self) -> Option<&mut Lies<R, M, L>> {
        match self {
            Self::Lies(lies) => Some(lies),
            Self::Free(_) | Self::Lent(_) | Self::Disowned | Self::Block => None,
        }
    }
}

/// A buffer lent: its memory, which it is by, and the front its frame has. Two
/// words over a device whose memory is a reference.
#[must_use = "a buffer that is let go is lost to its port until the installation's \
              retirement, which waits for it and never ends"]
pub struct Room<M, const N: usize> {
    memory: M,
    at: Place<N>,
    front: u8,
}

impl<M: AsMut<[u8]>, const N: usize> FrameRoom for Room<M, N> {
    fn front(&self) -> FrontLength {
        Length::clamped(usize::from(self.front))
    }

    fn octets(&mut self) -> &mut [u8] {
        self.memory.as_mut()
    }
}

/// A buffer lent for no queue: its memory and which it is, two words over a device whose memory
/// is a reference.
#[must_use = "a buffer that is let go is lost to its port"]
pub struct Block<M, const N: usize> {
    memory: M,
    at: Place<N>,
}

/// Of one arena with the received units: a unit's buffer is any of them.
impl<M, H, const N: usize, const BYTES: usize> Exchange<Loan<H, BYTES>> for Room<M, N>
where
    M: AsMut<[u8]> + Keeps<H::Brand, BYTES>,
    H: Home,
{
    fn exchange(
        &mut self,
        held: &mut Loan<H, BYTES>,
        payload: UnitOffset,
    ) -> Result<(), Elsewhere> {
        let ours = M::FROM.saturating_add(self.front().get());
        if held.begins().saturating_add(payload.get()) != ours {
            return Err(Elsewhere);
        }
        held.exchange(self.memory.whole());
        Ok(())
    }
}

impl<M: AsMut<[u8]>, const N: usize> FrameRoom for Block<M, N> {
    fn front(&self) -> FrontLength {
        Length::ZERO
    }

    fn octets(&mut self) -> &mut [u8] {
        self.memory.as_mut()
    }
}

/// The first `count` of a buffer's `octets`, or as many as it has: what lies past them is let go.
fn first(octets: &mut [u8], count: usize) -> &mut [u8] {
    let mut octets = octets.iter_mut();
    if let Some(last) = octets.len().saturating_sub(count).checked_sub(1) {
        octets.nth_back(last);
    }
    octets.into_slice()
}

/// One of the engine's queues: its frames, and how many buffers are lent for it.
#[derive(Clone, Copy)]
struct Line<const N: usize> {
    list: List<N>,
    lent: u8,
}

impl<const N: usize> Line<N> {
    const EMPTY: Self = Self {
        list: List::EMPTY,
        lent: 0,
    };

    /// Whether it has neither a frame nor a buffer lent.
    const fn is_empty(self) -> bool {
        self.list.length == 0 && self.lent == 0
    }

    /// How many buffers are lent for it.
    const fn lent(self) -> Length<N> {
        Length::clamped(self.lent as usize)
    }
}

/// The book of `N` buffers for `QUEUES` queues `Q` of the engine over `H`
/// hardware queues, the engine's records `R`, the device's `L` of each
/// lay and its memory `M` of each buffer. Placed where it lives and reached by `&mut`.
pub struct Book<Q: TxQueue, R, M, L, const N: usize, const H: usize, const QUEUES: usize> {
    /// What each buffer is, with the frame that lies in it.
    buffers: [Buffer<Q, R, M, L>; N],
    /// Each buffer's next in its list: read only within the list's length.
    links: [Place<N>; N],
    /// Each queue's list and its buffers lent.
    queues: [Line<N>; QUEUES],
    /// The queues whose line is not empty: changed with the line, by [`Self::line`] alone.
    held: Q::Set,
    /// Each contender's hardware queue; two may have one.
    hardware: ByContender<Index<H>>,
    /// The buffers no queue holds.
    free: List<N>,
}

/// A new book where it will live: a constant, so that its static holds it from the start and
/// nothing makes it in a frame. It is zeros, and its static lies in the zeroed memory.
pub struct BookPlace<Q: TxQueue, R, M, L, const N: usize, const H: usize, const QUEUES: usize>(
    Book<Q, R, M, L, N, H, QUEUES>,
);

impl<Q: TxQueue, R: Copy, M, L: Copy, const N: usize, const H: usize, const QUEUES: usize>
    BookPlace<Q, R, M, L, N, H, QUEUES>
{
    /// The book of buffers that are all out, for nobody.
    pub const EMPTY: Self = {
        let first = Index::FIRST;
        Self(Book {
            buffers: [const { Buffer::Disowned }; N],
            links: [Place::FIRST; N],
            queues: [Line::EMPTY; QUEUES],
            held: Q::Set::EMPTY,
            hardware: ByContender {
                categories: ByCategory {
                    background: first,
                    best_effort: first,
                    video: first,
                    voice: first,
                },
                beacon: first,
            },
            free: List::EMPTY,
        })
    };
}

impl<Q: TxQueue, R: Copy, M, L: Copy, const N: usize, const H: usize, const QUEUES: usize>
    Book<Q, R, M, L, N, H, QUEUES>
{
    /// The book in its `place`, every buffer out, for nobody, until its memory is
    /// given ([`Self::give`]); each
    /// contender sends through its hardware queue of `hardware`.
    pub fn place(
        place: &mut BookPlace<Q, R, M, L, N, H, QUEUES>,
        hardware: ByContender<Index<H>>,
    ) -> &mut Self {
        let BookPlace(book) = place;
        book.hardware = hardware;
        book
    }

    /// The buffer at `at` has its `memory` and is free: given once a buffer, by the
    /// device as it is claimed, and again as it comes back.
    pub fn give(&mut self, at: Index<N>, memory: M) {
        *at.slot(&mut self.buffers) = Buffer::Free(memory);
        self.free.push(&mut self.links, at);
    }

    /// The memory of the buffer at `at`, to be read as it lies; `None` while it is
    /// lent.
    pub fn memory(&self, at: Index<N>) -> Option<&M> {
        match at.entry(&self.buffers) {
            Buffer::Free(memory) | Buffer::Lies(Lies { memory, .. }) => Some(memory),
            Buffer::Lent(_) | Buffer::Disowned | Buffer::Block => None,
        }
    }

    /// The buffers lent for a queue's frames and not come back, the disowned among them.
    pub fn rooms_out(&self) -> Length<N> {
        let out =
            |buffer: &&Buffer<Q, R, M, L>| matches!(buffer, Buffer::Lent(_) | Buffer::Disowned);
        Length::clamped(self.buffers.iter().filter(out).count())
    }

    /// The buffer at `at` with its `memory`, for frames that somebody encodes whole: given once a buffer in place
    /// of [`Self::give`], to one who has a block for good, from one installation to the next.
    pub fn block(&mut self, at: Index<N>, memory: M) -> Block<M, N> {
        *at.slot(&mut self.buffers) = Buffer::Block;
        Block {
            memory,
            at: Place::of(at),
        }
    }

    /// The proof that every buffer that was lent is home. A block is its holder's and none of them.
    ///
    /// # Errors
    ///
    /// How many are out ([`Self::rooms_out`]).
    pub fn home(&self) -> Result<BuffersHome<'_>, Length<N>> {
        let out = self.rooms_out();
        if out == Length::ZERO {
            Ok(BuffersHome {
                of: core::marker::PhantomData,
            })
        } else {
            Err(out)
        }
    }

    /// The first free buffer is out, for `whom`: its memory and its place. `None`: none is free.
    fn take(&mut self, whom: Out<Q>) -> Option<(M, Place<N>)> {
        if self.free.length == 0 {
            return None;
        }
        let place = self.free.head;
        let at = place.at();
        self.free.unlink(&mut self.links, None, at);
        let buffer = at.slot(&mut self.buffers);
        // Looked at in its place first: one that is put back would be copied whole, twice a frame.
        let Buffer::Free(_) = buffer else {
            // The free list holds free buffers.
            return None;
        };
        let Buffer::Free(memory) = core::mem::replace(buffer, Buffer::Disowned) else {
            return None;
        };
        *buffer = match whom {
            Out::For(queue) => Buffer::Lent(queue),
            Out::Encoded => Buffer::Block,
        };
        Some((memory, place))
    }

    /// The frame that lies in the buffer at `at`, of `memory`, is the last of the queue at
    /// `queue`. Its record goes to its place from the engine's answer, by no place between.
    fn lies(&mut self, queue: Q, at: Index<N>, memory: M, (laid, seal): (L, Seal), record: R)
    where
        Q: TxQueuePlace<QUEUES>,
    {
        *at.slot(&mut self.buffers) = Buffer::Lies(Lies {
            memory,
            laid,
            seal,
            record,
        });
        self.line(queue, |line, links| line.list.push(links, at));
    }

    /// The frame in the buffer at `at`, which is of `queue`, behind the one at `before`, leaves it,
    /// and the buffer is free.
    fn leaves(&mut self, queue: Q, before: Option<Index<N>>, at: Index<N>)
    where
        Q: TxQueuePlace<QUEUES>,
    {
        let buffer = at.slot(&mut self.buffers);
        // As in [`Self::take`].
        let Buffer::Lies(_) = buffer else {
            // A queue's list holds buffers with a frame.
            return;
        };
        let Buffer::Lies(Lies { memory, .. }) = core::mem::replace(buffer, Buffer::Disowned) else {
            return;
        };
        self.line(queue, |line, links| line.list.unlink(links, before, at));
        self.give(at, memory);
    }

    /// The frames of the queue at `queue`, oldest first: their buffers and
    /// records.
    fn frames(&self, queue: Index<QUEUES>) -> impl Iterator<Item = (Index<N>, &R)> + '_ {
        let Line { list, .. } = queue.read(&self.queues);
        let mut at = list.head;
        (0..list.length).map_while(move |_| {
            let here = at.at();
            at = here.read(&self.links);
            Some((here, &here.entry(&self.buffers).lies()?.record))
        })
    }
}

impl<Q: TxQueuePlace<QUEUES>, R, M, L, const N: usize, const H: usize, const QUEUES: usize>
    Book<Q, R, M, L, N, H, QUEUES>
{
    /// Change the line of `queue`, its frames' links beside it: whether it holds anything is said anew.
    fn line<T>(
        &mut self,
        queue: Q,
        change: impl FnOnce(&mut Line<N>, &mut [Place<N>; N]) -> T,
    ) -> T {
        let line = queue.place().slot(&mut self.queues);
        let done = change(line, &mut self.links);
        if line.is_empty() {
            self.held.remove(queue);
        } else {
            self.held.insert(queue);
        }
        done
    }

    /// The buffer at `at` came back: the queue it was lent for, which has one fewer
    /// out; `None` when nobody owned it.
    fn came_back(&mut self, at: Index<N>) -> Option<Q> {
        let Buffer::Lent(queue) = *at.entry(&self.buffers) else {
            return None;
        };
        self.line(queue, |line, _| line.lent = line.lent().decrement().to_u8());
        Some(queue)
    }
}

/// A chain linked, with what its start needs of its publication.
struct Joined<L, Q> {
    linked: L,
    chain: Chain<Q>,
    protection: Protection,
    key: Option<ChainKey>,
}

/// Where the chain is that was ready behind one that ended.
#[derive(Clone, Copy)]
enum NextIs {
    OnTheAir,
    None,
}

impl<
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
    M,
    L: Copy,
    const N: usize,
    const H: usize,
    const QUEUES: usize,
> Book<Q, R, M, L, N, H, QUEUES>
{
    /// Link the frames of `queue` behind the first `ahead` of it, which a chain out has, by `links`, as
    /// many as `publication` takes. `None`: nothing waits there, or it chose none for the first.
    fn link<'c, K, F: Links<N, K, Laid = L, Memory = M>>(
        &mut self,
        links: F,
        queue: Q,
        ahead: ChainLength,
        publication: &mut impl Publish<'c, R, K>,
    ) -> Option<Joined<F::Linked, Q>> {
        let list = queue.place().read(&self.queues).list;
        let laid = list.length();
        if laid.get() <= ahead.get() {
            return None;
        }
        let mut first = list.head.at();
        for _ in 0..ahead.get() {
            first = first.read(&self.links).at();
        }
        // A frame of another seal than the head's ends the chain before it: a chain names one key,
        // or none.
        let seal = first.entry(&self.buffers).lies()?.seal;
        // The frame behind the one at `at`, the `count`th that waits, and its record.
        let waiting = laid.get().saturating_sub(ahead.get());
        let behind = |book: &Self, at: Index<N>, count: usize| {
            let next = (count < waiting).then(|| at.read(&book.links).at())?;
            (next.entry(&book.buffers).lies()?.seal == seal).then_some(next)
        };
        let next = behind(self, first, 1);
        let record = |at: Index<N>| Some(&at.entry(&self.buffers).lies()?.record);
        let ppdu = publication.first(record(first)?, next.and_then(record))?;
        // The book counts the frames as it gives them: the first, then each that joins it, at most
        // a chain's `CHAIN_FRAMES` in all, so that the count is exact.
        let mut count = ChainLength::constant::<1>();
        let linked = match &ppdu {
            Ppdu::Single(plan) => links.link_single(self.frame(first)?, plan),
            Ppdu::Aggregate(plan) => {
                let mut joining = |book: &Self, at, count: ChainLength| {
                    if count.get() >= CHAIN_FRAMES {
                        return None;
                    }
                    let next = behind(book, at, count.get())?;
                    let record = &next.entry(&book.buffers).lies()?.record;
                    (publication.joins(record) == Joins::Yes).then_some(next)
                };
                let mut next = joining(self, first, count);
                let mut linking = links.link_aggregate(self.frame(first)?, next, plan);
                while let Some(at) = next {
                    count = count.increment();
                    next = joining(self, at, count);
                    if let Some(frame) = self.frame(at) {
                        linking.frame(frame, next);
                    }
                }
                linking.linked()
            }
        };
        let protection = publication.protection();
        let key = match seal {
            Seal::Open => None,
            Seal::Ccmp128 => Some(publication.key(&first.entry(&self.buffers).lies()?.record)),
        };
        Some(Joined {
            linked,
            chain: Chain { queue, count },
            protection,
            key,
        })
    }

    /// The frame at `at` with its buffer's memory. `None` is not a case: a frame is given that was
    /// seen to lie there, and nothing takes it meanwhile.
    fn frame(&mut self, at: Index<N>) -> Option<Laid<'_, M, L, N>> {
        let lies = at.slot(&mut self.buffers).lies_mut()?;
        Some(Laid {
            at,
            laid: lies.laid,
            memory: &mut lies.memory,
        })
    }

    /// The chain `ended`, which was `sent` so, and the one that is `ready` behind it, by their records:
    /// of one queue the second begins where the first ends.
    fn behind<'b, S>(
        &'b self,
        ended: Chain<Q>,
        ready: Chain<Q>,
        sent: &'b S,
    ) -> Option<Behind<'b, Q, R, S>> {
        let first = self.chain(ended, 0)?;
        let skip = if ready.queue == ended.queue {
            ended.count.get()
        } else {
            0
        };
        Some(Behind {
            ended: first,
            sent,
            ready: self.chain(ready, skip)?,
        })
    }

    /// `chain` by its records, `skip` frames of its queue before it. Its two records are read, and of
    /// the others the links alone: a record is a line of the cache each.
    fn chain(&self, Chain { queue, count }: Chain<Q>, skip: usize) -> Option<Frames<'_, Q, R>> {
        let behind =
            |from: Index<N>, steps: usize| (0..steps).fold(from, |at, _| at.read(&self.links).at());
        let list = queue.place().read(&self.queues).list;
        if skip.saturating_add(count.get()) > usize::from(list.length) {
            return None;
        }
        let head = behind(list.head.at(), skip);
        let last = behind(head, count.get().saturating_sub(1));
        let record = |at: Index<N>| Some(&at.entry(&self.buffers).lies()?.record);
        Some(Frames {
            queue,
            head: record(head)?,
            last: record(last)?,
            count,
        })
    }
}

/// The reads of a port's queues, which ask the device nothing but what the air of a hardware queue
/// is: a port that lends its device to its writes alone answers them by these.
impl<Q: TxQueuePlace<QUEUES>, R, M, L, const N: usize, const H: usize, const QUEUES: usize>
    Book<Q, R, M, L, N, H, QUEUES>
{
    /// [`TxPort::held`].
    pub const fn held(&self) -> &Q::Set {
        &self.held
    }

    /// [`TxPort::queue`], `air` what [`Device::air_is`] answers.
    pub fn queue(&self, queue: Q, air: impl FnOnce(Index<H>) -> AirIs<Chain<Q>>) -> QueueNow<N> {
        let line = queue.place().read(&self.queues);
        let (laid, lent) = (line.list.length(), line.lent());
        // The chain out counts for its own queue alone: another one of the
        // same hardware queue has no frame in it, nor has an empty one.
        if laid.get() == 0 {
            return QueueNow {
                laid,
                lent,
                out: ChainLength::ZERO,
            };
        }
        let out = match air(*self.hardware.at(queue.contender())) {
            AirIs::Sending(chain) | AirIs::Ended(chain) if chain.queue == queue => chain.count,
            AirIs::Free | AirIs::Sending(_) | AirIs::Ended(_) => ChainLength::ZERO,
        };
        QueueNow { laid, lent, out }
    }

    /// [`TxPort::ready`], `ready` what [`Device::ready_is`] answers.
    pub fn ready(
        &self,
        contender: TxContender,
        ready: impl FnOnce(Index<H>) -> Option<Chain<Q>>,
    ) -> Option<Q> {
        ready(*self.hardware.at(contender)).map(|chain| chain.queue)
    }

    /// [`TxPort::air`], `air` what [`Device::air_is`] answers.
    pub fn air(
        &self,
        contender: TxContender,
        air: impl FnOnce(Index<H>) -> AirIs<Chain<Q>>,
    ) -> HardwareIs {
        match air(*self.hardware.at(contender)) {
            AirIs::Free => HardwareIs::Free,
            AirIs::Sending(_) | AirIs::Ended(_) => HardwareIs::Out,
        }
    }

    /// [`TxPort::buffers_free`].
    pub const fn buffers_free(&self) -> Length<N> {
        self.free.length()
    }
}

/// The proof that every buffer of a book that was lent for a queue is home, the disowned too. It borrows the
/// book, so none goes out while it lives.
#[derive(Clone, Copy, Debug)]
pub struct BuffersHome<'b> {
    of: core::marker::PhantomData<&'b ()>,
}

/// A device's types, apart from its geometry: what [`TxTypes`] of its port
/// names.
pub trait DeviceTypes {
    /// The evidence of a single's acknowledgement.
    type Ack;
    /// The evidence of an aggregate's BlockAck.
    type BlockAck;
    /// The air's denial.
    type Denial;
    /// The memory of one buffer, whose octets are its MPDU's room: the device gives it
    /// out once, to the book ([`Book::give`]), and has it back for a lay and a rewrite.
    type Memory: AsMut<[u8]>;
    /// What a lay answers of its frame, for each chain the frame goes in.
    type Laid: Copy;
}

/// An ended chain of the device `D`, as its settlement tells it.
pub type SentBy<D> =
    Sent<<D as DeviceTypes>::Ack, <D as DeviceTypes>::BlockAck, <D as DeviceTypes>::Denial>;

/// The port's transmit side: the book and the device, lent together.
pub struct Port<
    'a,
    Q: TxQueue,
    R,
    D: DeviceTypes,
    const N: usize,
    const H: usize,
    const QUEUES: usize,
> {
    /// The book.
    pub book: &'a mut Book<Q, R, D::Memory, D::Laid, N, H, QUEUES>,
    /// The device.
    pub device: &'a mut D,
}

impl<Q: TxQueue, R, D: DeviceTypes, const N: usize, const H: usize, const QUEUES: usize> TxTypes
    for Port<'_, Q, R, D, N, H, QUEUES>
{
    type Room = Room<D::Memory, N>;
    type Block = Block<D::Memory, N>;
    type Ack = D::Ack;
    type BlockAck = D::BlockAck;
    type Denial = D::Denial;
}

impl<Q, R, D, const N: usize, const H: usize, const QUEUES: usize> Port<'_, Q, R, D, N, H, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    D: DeviceTypes,
{
    /// A frame of `queue` that waits is withdrawn or written: a chain that is ready of it is none first,
    /// since its frames are linked as they lie.
    fn touches_what_waits<K, const BYTES: usize>(&mut self, queue: Q)
    where
        D: Device<N, BYTES, H, Chain<Q>, K>,
    {
        let hardware = *self.book.hardware.at(queue.contender());
        if matches!(self.device.ready_is(hardware), Some(chain) if chain.queue == queue) {
            self.device.unready(hardware);
        }
    }
}

impl<Q, R, D, K, const N: usize, const BYTES: usize, const H: usize, const QUEUES: usize>
    TxPort<Q, R, K, BYTES, N> for Port<'_, Q, R, D, N, H, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
    K: Ieee80211Capabilities,
    D: Device<N, BYTES, H, Chain<Q>, K>,
{
    fn lend(&mut self, queue: Q, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        let (memory, at) = self.book.take(Out::For(queue)).ok_or(NoBuffer)?;
        self.book
            .line(queue, |line, _| line.lent = line.lent().increment().to_u8());
        Ok(Room {
            memory,
            at,
            front: front.to_u8(),
        })
    }

    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer> {
        let (memory, at) = self.book.take(Out::Encoded).ok_or(NoBuffer)?;
        Ok(Block { memory, at })
    }

    fn lay_block<I: InterfaceRole, T>(
        &mut self,
        queue: Q,
        Block { mut memory, at }: Self::Block,
        length: Length<BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<R>, T>,
    ) -> Result<(), T> {
        let at = at.at();
        match write(first(memory.as_mut(), length.get())) {
            Ok(LayingBlock { seal, record }) => {
                let laid = self.device.lay::<I>(at, &mut memory, seal, length);
                self.book.lies(queue, at, memory, (laid, seal), record);
                Ok(())
            }
            Err(refused) => {
                self.book.give(at, memory);
                Err(refused)
            }
        }
    }

    fn block_unused(&mut self, Block { memory, at }: Self::Block) {
        self.book.give(at.at(), memory);
    }

    fn lay<I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(Q, &mut [u8]) -> Result<Laying<R, BYTES>, T>,
    ) -> Result<(), NotLaid<T>> {
        const {
            if BYTES < DataHeaderTemplate::MAX_PREFIX_LEN {
                panic!("a buffer holds the longest front");
            }
        }
        let front = room.front().get();
        let Room { mut memory, at, .. } = room;
        let at = at.at();
        let Some(queue) = self.book.came_back(at) else {
            self.book.give(at, memory);
            return Err(NotLaid::Disowned);
        };
        let octets = first(memory.as_mut(), front);
        let Laying {
            seal,
            record,
            length,
        } = match write(queue, octets) {
            Ok(laying) => laying,
            Err(refused) => {
                self.book.give(at, memory);
                return Err(NotLaid::Refused(refused));
            }
        };
        let laid = self.device.lay::<I>(at, &mut memory, seal, length);
        self.book.lies(queue, at, memory, (laid, seal), record);
        Ok(())
    }

    fn unused(&mut self, room: Self::Room) {
        let Room { memory, at, .. } = room;
        let _: Option<Q> = self.book.came_back(at.at());
        self.book.give(at.at(), memory);
    }

    fn rooms_out(&self) -> Length<N> {
        self.book.rooms_out()
    }

    fn buffers_free(&self) -> Length<N> {
        self.book.free.length()
    }

    fn disown(&mut self, queue: Q) {
        let book = &mut *self.book;
        book.line(queue, |line, _| line.lent = 0);
        for buffer in &mut book.buffers {
            if matches!(buffer, Buffer::Lent(of) if *of == queue) {
                *buffer = Buffer::Disowned;
            }
        }
    }

    fn publish<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Published {
        let book = &mut *self.book;
        let Some(free) = self.device.free(*book.hardware.at(queue.contender())) else {
            return Published::Busy;
        };
        let Some(Joined {
            linked,
            chain,
            protection,
            key,
        }) = book.link(free, queue, ChainLength::ZERO, publication)
        else {
            return Published::Nothing;
        };
        let mut frames = book.frames(queue.place()).map(|(_, record)| record);
        let Some(head) = frames.next() else {
            return Published::Nothing;
        };
        // The contention and the lifetime are asked once, here, as the chain
        // starts: one draw a start; the lifetime of the frames it linked.
        let contention = publication.contention();
        let rest = frames.take(chain.count.get().saturating_sub(1));
        let lifetime = publication.lifetime(head, rest);
        linked.start(chain, protection, key, contention, lifetime);
        Published::Sent
    }

    fn prepare<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Prepared {
        let book = &mut *self.book;
        let hardware = *book.hardware.at(queue.contender());
        let ahead = match self.device.air_is(hardware) {
            AirIs::Free => return Prepared::Free,
            AirIs::Sending(chain) | AirIs::Ended(chain) if chain.queue == queue => chain.count,
            AirIs::Sending(_) | AirIs::Ended(_) => ChainLength::ZERO,
        };
        let Some(behind) = self.device.behind(hardware) else {
            return Prepared::Nothing;
        };
        let Some(Joined {
            linked,
            chain,
            protection,
            key,
        }) = book.link(behind, queue, ahead, publication)
        else {
            return Prepared::Nothing;
        };
        linked.rest(chain, protection, key);
        Prepared::Ready
    }

    fn ready(&self, contender: TxContender) -> Option<Q> {
        self.book
            .ready(contender, |hardware| self.device.ready_is(hardware))
    }

    fn unprepare(&mut self, contender: TxContender) {
        self.device.unready(*self.book.hardware.at(contender));
    }

    fn settle<T: Settlement<R>>(
        &mut self,
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<K>>,
        ended: impl FnOnce(Q, SentOf<Self>) -> T,
    ) -> Option<T> {
        let book = &mut *self.book;
        let (Chain { queue, count }, sent, went) = 'settled: {
            // A chain with nothing to settle yet hides no other: the others
            // are asked, one a hardware queue at most.
            for _ in 0..H {
                if let Some(Settled {
                    chain,
                    next: ready,
                    sent,
                }) = self.device.ended()?.settle()
                {
                    let went = match ready {
                        Some(ready) if sent.answered() => {
                            match book.behind(chain, ready.chain(), &sent).and_then(next) {
                                Some(Start {
                                    contention,
                                    lifetime,
                                }) => {
                                    ready.start(contention, lifetime);
                                    NextIs::OnTheAir
                                }
                                None => NextIs::None,
                            }
                        }
                        Some(_) | None => NextIs::None,
                    };
                    break 'settled (chain, sent, went);
                }
            }
            return None;
        };
        let mut settlement = ended(queue, sent);
        let mut before = None;
        let mut next = queue.place().read(&book.queues).list.head;
        for _ in 0..count.get() {
            let at = next.at();
            next = at.read(&book.links);
            // The settlement writes the record of a frame it keeps.
            let Some(lies) = at.slot(&mut book.buffers).lies_mut() else {
                break;
            };
            let delivery = match went {
                NextIs::None => settlement.frame(&mut lies.record),
                NextIs::OnTheAir => {
                    settlement.left(&mut lies.record);
                    Delivery::Leaves
                }
            };
            match delivery {
                Delivery::Leaves => {
                    book.leaves(queue, before, at);
                }
                Delivery::Kept => {
                    let record = &lies.record;
                    self.device
                        .rewrite((at, lies.laid), &mut lies.memory, |mpdu| {
                            settlement.retry(record, mpdu);
                        });
                    before = Some(at);
                }
            }
        }
        Some(settlement)
    }

    fn held(&self) -> impl Deref<Target = Q::Set> {
        self.book.held()
    }

    fn queue(&self, queue: Q) -> QueueNow<N> {
        self.book
            .queue(queue, |hardware| self.device.air_is(hardware))
    }

    fn air(&self, contender: TxContender) -> HardwareIs {
        self.book
            .air(contender, |hardware| self.device.air_is(hardware))
    }

    fn withdraw(&mut self, queue: Q) -> Option<R> {
        self.touches_what_waits::<K, BYTES>(queue);
        let now = TxPort::<Q, R, K, BYTES, N>::queue(self, queue);
        if now.waiting().get() == 0 {
            return None;
        }
        let book = &mut *self.book;
        let Line { list, .. } = queue.place().read(&book.queues);
        // The chain's frames, which the hardware reads, are the first: the
        // oldest that waits is after them.
        let mut before = None;
        let mut at = list.head.at();
        for _ in 0..now.out.get() {
            before = Some(at);
            at = at.read(&book.links).at();
        }
        let record = at.entry(&book.buffers).lies()?.record;
        book.leaves(queue, before, at);
        Some(record)
    }

    fn rewrite(&mut self, queue: Q, mut write: impl FnMut(&mut R, &mut [u8])) {
        self.touches_what_waits::<K, BYTES>(queue);
        let now = TxPort::<Q, R, K, BYTES, N>::queue(self, queue);
        let book = &mut *self.book;
        let Line { list, .. } = queue.place().read(&book.queues);
        // The chain's frames, which the hardware reads, are the first: those
        // that wait are after them.
        let mut next = list.head;
        for position in 0..now.laid.get() {
            let at = next.at();
            next = at.read(&book.links);
            if position < now.out.get() {
                continue;
            }
            let Some(Lies {
                memory,
                laid,
                record,
                ..
            }) = at.slot(&mut book.buffers).lies_mut()
            else {
                break;
            };
            self.device
                .rewrite((at, *laid), memory, |mpdu| write(record, mpdu));
        }
    }
}
