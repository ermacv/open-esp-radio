//! The book of a port's transmit buffers.
//!
//! The port holds `N` buffers for the installation's life. The book keeps
//! their order in plain data: what each buffer is, and of a laid
//! one its frame whole, the memory, the engine's record and what the device
//! answered of its lay, carried and never read; a
//! list a logical queue of the engine's ([`TxQueuePlace`]), of which there are
//! `QUEUES`; the free list. **What a buffer is says which list it is on**, and it names the next one there
//! ([`Buffers`]): every buffer is in exactly one list or out. A queue's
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
//! value, its [`Chain`]: its queue, its count and its last frame, with which the linked
//! chain alone starts. The device carries that value as a type it cannot
//! make, holds the publication the chain was linked with by its kind, and
//! gives both back at the settlement with the chain's end ([`Sent`]): the
//! book walks that many frames from that queue's head, one that leaves
//! moved to the free list, one kept marked Retry where it lies.
//!
//! The chain out of a queue is its list's first frames, so a withdrawal of
//! the frame after them, which is the one behind the chain's last, touches nothing the hardware reads, and
//! waits for no air.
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

mod buffers;
mod chain;
#[cfg(test)]
mod tests;

use core::ops::Deref;

use buffers::{Buffers, Lies, Lying, Out};
pub use chain::Chain;
use oer_portable_memory_dma::arena::{Home, Keeps, Loan};
use oer_portable_values_bounded::{Index, IndexOctet, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, BeforePayload, Behind, ByCategory, ByContender, CHAIN_FRAMES, ChainKey,
    ChainLength, Contention, Delivery, Elsewhere, Exchange, FrameRoom, Frames, Front, FrontLength,
    HardwareIs, Ieee80211Capabilities, InterfaceRole, Joins, Laying, LayingBlock, NoBuffer,
    NotLaid, Ppdu, Prepared, Protection, Publish, Published, QueueNow, RemainingLifetime, Seal,
    Sent, SentOf, Settlement, SinglePpdu, Start, TxContender, TxPort, TxQueue, TxQueuePlace,
    TxTypes, UnitOffset,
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

/// A buffer lent: its memory, which it is by, and the front its frame has. Two
/// words over a device whose memory is a reference.
#[must_use = "a buffer that is let go is lost to its port until the installation's \
              retirement, which waits for it and never ends"]
pub struct Room<M, const N: usize> {
    memory: M,
    at: IndexOctet<N>,
    front: FrontLength,
}

impl<M: AsMut<[u8]>, const N: usize> FrameRoom for Room<M, N> {
    #[optimize(speed)] fn front(&self) -> BeforePayload {
        self.front.length()
    }

    #[optimize(speed)] fn octets(&mut self) -> &mut [u8] {
        self.memory.as_mut()
    }
}

/// A buffer lent for no queue: its memory and which it is, two words over a device whose memory
/// is a reference.
#[must_use = "a buffer that is let go is lost to its port"]
pub struct Block<M, const N: usize> {
    memory: M,
    at: IndexOctet<N>,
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
        let ours = M::FROM.saturating_add(self.front.get());
        if held.begins().saturating_add(payload.get()) != ours {
            return Err(Elsewhere);
        }
        held.exchange(self.memory.whole());
        Ok(())
    }
}

impl<M: AsMut<[u8]>, const N: usize> FrameRoom for Block<M, N> {
    fn front(&self) -> BeforePayload {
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

/// The book of `N` buffers for `QUEUES` queues `Q` of the engine over `H`
/// hardware queues, the engine's records `R`, the device's `L` of each
/// lay and its memory `M` of each buffer. Placed where it lives and reached by `&mut`.
pub struct Book<Q: TxQueue, R, M, L, const N: usize, const H: usize, const QUEUES: usize> {
    /// The buffers, each with its frame, on their lists.
    buffers: Buffers<Q, R, M, L, N, QUEUES>,
    /// Each contender's hardware queue; two may have one.
    hardware: ByContender<Index<H>>,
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
            buffers: Buffers::EMPTY,
            hardware: ByContender {
                categories: ByCategory {
                    background: first,
                    best_effort: first,
                    video: first,
                    voice: first,
                },
                beacon: first,
            },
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

    /// The memory of the buffer at `at`, to be read as it lies; `None` while it is
    /// lent.
    pub fn memory(&self, at: Index<N>) -> Option<&M> {
        self.buffers.memory(at)
    }

    /// The buffers lent for a queue's frames and not come back, the disowned among them.
    #[optimize(speed)] pub fn rooms_out(&self) -> Length<N> {
        self.buffers.rooms_out()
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
}

impl<Q: TxQueuePlace<QUEUES>, R, M, L, const N: usize, const H: usize, const QUEUES: usize>
    Book<Q, R, M, L, N, H, QUEUES>
{
    /// The buffer at `at` has its `memory` and is free: given once a buffer, by the
    /// device as it is claimed, and again as it comes back.
    pub fn give(&mut self, at: Index<N>, memory: M) {
        self.buffers.give(at, memory);
    }

    /// The buffer at `at` with its `memory`, for frames that somebody encodes whole: given once a buffer in place
    /// of [`Self::give`], to one who has a block for good, from one installation to the next.
    pub fn block(&mut self, at: Index<N>, memory: M) -> Block<M, N> {
        self.buffers.block(at);
        Block {
            memory,
            at: IndexOctet::of(at),
        }
    }
}

/// A chain linked, with what its start needs of its publication.
struct Joined<L, Q, const N: usize> {
    linked: L,
    chain: Chain<Q, N>,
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
    /// Link the frames of `queue` behind the chain `ahead` of it, which is out, or from its first, by `links`, as
    /// many as `publication` takes. `None`: nothing waits there, or it chose none for the first.
    #[optimize(speed)] fn link<'c, K, F: Links<N, K, Laid = L, Memory = M>>(
        &mut self,
        links: F,
        queue: Q,
        ahead: Option<Chain<Q, N>>,
        publication: &mut impl Publish<'c, R, K>,
    ) -> Option<Joined<F::Linked, Q, N>> {
        let first = self.waits(queue, ahead)?;
        // A frame of another seal than the head's ends the chain before it: a chain names one key,
        // or none.
        let seal = self.buffers.frame(first)?.frame.seal;
        // The frame behind the one at `at`, and its record.
        let behind = |book: &Self, at: Index<N>| {
            let next = book.buffers.frame(at)?.behind?;
            (book.buffers.frame(next)?.frame.seal == seal).then_some(next)
        };
        let next = behind(self, first);
        let record = |at: Index<N>| Some(&self.buffers.frame(at)?.frame.record);
        let ppdu = publication.first(record(first)?, next.and_then(record))?;
        // The book counts the frames as it gives them: the first, then each that joins it, at most
        // a chain's `CHAIN_FRAMES` in all, so that the count is exact.
        let mut chain = Chain::of(queue, first);
        let linked = match &ppdu {
            Ppdu::Single(plan) => links.link_single(self.frame(first)?, plan),
            Ppdu::Aggregate(plan) => {
                let mut joining = |book: &Self, chain: &Chain<Q, N>| {
                    if chain.count().get() >= CHAIN_FRAMES {
                        return None;
                    }
                    let next = behind(book, chain.last())?;
                    let record = &book.buffers.frame(next)?.frame.record;
                    (publication.joins(record) == Joins::Yes).then_some(next)
                };
                let mut next = joining(self, &chain);
                let mut linking = links.link_aggregate(self.frame(first)?, next, plan);
                while let Some(at) = next {
                    chain = chain.joined(at);
                    next = joining(self, &chain);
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
            Seal::Ccmp128 => Some(publication.key(&self.buffers.frame(first)?.frame.record)),
        };
        Some(Joined {
            linked,
            chain,
            protection,
            key,
        })
    }

    /// The frame at `at` with its buffer's memory. `None` is not a case: a frame is given that was
    /// seen to lie there, and nothing takes it meanwhile.
    #[optimize(speed)] fn frame(&mut self, at: Index<N>) -> Option<Laid<'_, M, L, N>> {
        let Lying { frame: lies, .. } = self.buffers.frame_mut(at)?;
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
        ended: Chain<Q, N>,
        ready: Chain<Q, N>,
        sent: &'b S,
    ) -> Option<Behind<'b, Q, R, S>> {
        let first = self.buffers.first(ended.queue())?;
        let next = if ready.queue() == ended.queue() {
            self.waits(ended.queue(), Some(ended))?
        } else {
            self.buffers.first(ready.queue())?
        };
        Some(Behind {
            ended: self.chain(ended, first)?,
            sent,
            ready: self.chain(ready, next)?,
        })
    }

    /// `chain` by its records, from its `first` on: the first's and the last's are read, a line of the cache each,
    /// and none between them.
    fn chain(&self, chain: Chain<Q, N>, first: Index<N>) -> Option<Frames<'_, Q, R>> {
        let record = |at: Index<N>| Some(&self.buffers.frame(at)?.frame.record);
        Some(Frames {
            queue: chain.queue(),
            head: record(first)?,
            last: record(chain.last())?,
            count: chain.count(),
        })
    }

    /// The oldest frame of `queue` that waits: the one behind the chain `out` of it, or its first.
    #[optimize(speed)] fn waits(&self, queue: Q, out: Option<Chain<Q, N>>) -> Option<Index<N>> {
        match out {
            Some(chain) => self.buffers.frame(chain.last())?.behind,
            None => self.buffers.first(queue),
        }
    }
}

/// The reads of a port's queues, which ask the device nothing but what the air of a hardware queue
/// is: a port that lends its device to its writes alone answers them by these.
impl<Q: TxQueuePlace<QUEUES>, R, M, L, const N: usize, const H: usize, const QUEUES: usize>
    Book<Q, R, M, L, N, H, QUEUES>
{
    /// [`TxPort::held`].
    #[optimize(speed)] pub const fn held(&self) -> &Q::Set {
        self.buffers.held()
    }

    /// [`TxPort::queue`], `air` what [`Device::air_is`] answers.
    #[optimize(speed)] pub fn queue(&self, queue: Q, air: impl FnOnce(Index<H>) -> AirIs<Chain<Q, N>>) -> QueueNow<N> {
        let (laid, lent) = self.buffers.counts(queue);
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
            AirIs::Sending(chain) | AirIs::Ended(chain) if chain.queue() == queue => chain.count(),
            AirIs::Free | AirIs::Sending(_) | AirIs::Ended(_) => ChainLength::ZERO,
        };
        QueueNow { laid, lent, out }
    }

    /// [`TxPort::ready`], `ready` what [`Device::ready_is`] answers.
    #[optimize(speed)] pub fn ready(
        &self,
        contender: TxContender,
        ready: impl FnOnce(Index<H>) -> Option<Chain<Q, N>>,
    ) -> Option<Q> {
        ready(*self.hardware.at(contender)).map(|chain| chain.queue())
    }

    /// [`TxPort::air`], `air` what [`Device::air_is`] answers.
    #[optimize(speed)] pub fn air(
        &self,
        contender: TxContender,
        air: impl FnOnce(Index<H>) -> AirIs<Chain<Q, N>>,
    ) -> HardwareIs {
        match air(*self.hardware.at(contender)) {
            AirIs::Free => HardwareIs::Free,
            AirIs::Sending(_) | AirIs::Ended(_) => HardwareIs::Out,
        }
    }

    /// [`TxPort::buffers_free`].
    #[optimize(speed)] pub const fn buffers_free(&self) -> Length<N> {
        self.buffers.free()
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
    type Memory: AsMut<[u8]> + 'static;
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
    /// The chain out of `queue`.
    fn out<K, const BYTES: usize>(&self, queue: Q) -> Option<Chain<Q, N>>
    where
        D: Device<N, BYTES, H, Chain<Q, N>, K>,
    {
        match self
            .device
            .air_is(*self.book.hardware.at(queue.contender()))
        {
            AirIs::Sending(chain) | AirIs::Ended(chain) => {
                (chain.queue() == queue).then_some(chain)
            }
            AirIs::Free => None,
        }
    }

    /// A frame of `queue` that waits is withdrawn or written: a chain that is ready of it is none first,
    /// since its frames are linked as they lie.
    fn touches_what_waits<K, const BYTES: usize>(&mut self, queue: Q)
    where
        D: Device<N, BYTES, H, Chain<Q, N>, K>,
    {
        let hardware = *self.book.hardware.at(queue.contender());
        if matches!(self.device.ready_is(hardware), Some(chain) if chain.queue() == queue) {
            self.device.unready(hardware);
        }
    }

    /// Lend the frame at `at`, which waits, to `write`; the one that lies behind it.
    fn lends<K, const BYTES: usize>(
        &mut self,
        at: Index<N>,
        write: impl FnOnce(&mut R, &mut [u8]),
    ) -> Option<Index<N>>
    where
        D: Device<N, BYTES, H, Chain<Q, N>, K>,
    {
        let Lying {
            frame: lies,
            behind,
        } = self.book.buffers.frame_mut(at)?;
        let Lies {
            memory,
            laid,
            record,
            ..
        } = lies;
        self.device
            .rewrite((at, *laid), memory, |mpdu| write(record, mpdu));
        behind
    }
}

impl<Q, R, D, K, const N: usize, const BYTES: usize, const H: usize, const QUEUES: usize>
    TxPort<Q, R, K, BYTES, N> for Port<'_, Q, R, D, N, H, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
    K: Ieee80211Capabilities,
    D: Device<N, BYTES, H, Chain<Q, N>, K>,
{
    #[optimize(speed)] fn lend(&mut self, queue: Q::Lent, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        let taken = self.book.buffers.take(Out::For(queue));
        let (memory, at) = taken.ok_or(NoBuffer)?;
        Ok(Room { memory, at, front })
    }

    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer> {
        let taken = self.book.buffers.take(Out::Encoded);
        let (memory, at) = taken.ok_or(NoBuffer)?;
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
                let buffers = &mut self.book.buffers;
                buffers.lies(queue, at, memory, (laid, seal), record);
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

    #[optimize(speed)] fn lay<I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(Q::Lent, Front<'_>) -> Result<Laying<R, BYTES>, T>,
    ) -> Result<(), NotLaid<T>> {
        const {
            if BYTES < DataHeaderTemplate::MAX_PREFIX_LEN {
                panic!("a buffer holds the longest front");
            }
        }
        let Room {
            mut memory,
            at,
            front,
        } = room;
        let at = at.at();
        let Some(queue) = self.book.buffers.came_back(at) else {
            self.book.give(at, memory);
            return Err(NotLaid::Disowned);
        };
        let Laying {
            seal,
            record,
            length,
        } = match write(queue, Front::of(memory.as_mut(), front)) {
            Ok(laying) => laying,
            Err(refused) => {
                self.book.give(at, memory);
                return Err(NotLaid::Refused(refused));
            }
        };
        let laid = self.device.lay::<I>(at, &mut memory, seal, length);
        let buffers = &mut self.book.buffers;
        buffers.lies(queue.into(), at, memory, (laid, seal), record);
        Ok(())
    }

    fn unused(&mut self, room: Self::Room) {
        let Room { memory, at, .. } = room;
        let _: Option<Q::Lent> = self.book.buffers.came_back(at.at());
        self.book.give(at.at(), memory);
    }

    fn rooms_out(&self) -> Length<N> {
        self.book.rooms_out()
    }

    fn buffers_free(&self) -> Length<N> {
        self.book.buffers_free()
    }

    fn disown(&mut self, queue: Q::Lent) {
        self.book.buffers.disown(queue);
    }

    #[optimize(speed)] fn publish<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Published {
        let book = &mut *self.book;
        let Some(free) = self.device.free(*book.hardware.at(queue.contender())) else {
            return Published::Busy;
        };
        let Some(Joined {
            linked,
            chain,
            protection,
            key,
        }) = book.link(free, queue, None, publication)
        else {
            return Published::Nothing;
        };
        let mut frames = book.buffers.frames(queue).map(|(_, lies)| &lies.record);
        let Some(head) = frames.next() else {
            return Published::Nothing;
        };
        // The contention and the lifetime are asked once, here, as the chain
        // starts: one draw a start; the lifetime of the frames it linked.
        let contention = publication.contention();
        let rest = frames.take(chain.count().get().saturating_sub(1));
        let lifetime = publication.lifetime(head, rest);
        linked.start(chain, protection, key, contention, lifetime);
        Published::Sent
    }

    fn prepare<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Prepared {
        let book = &mut *self.book;
        let hardware = *book.hardware.at(queue.contender());
        let ahead = match self.device.air_is(hardware) {
            AirIs::Free => return Prepared::Free,
            AirIs::Sending(chain) | AirIs::Ended(chain) => {
                (chain.queue() == queue).then_some(chain)
            }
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

    #[optimize(speed)] fn settle<T: Settlement<R>>(
        &mut self,
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<K>>,
        ended: impl FnOnce(Q, SentOf<Self>) -> T,
    ) -> Option<T> {
        let book = &mut *self.book;
        let (chain, sent, went) = 'settled: {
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
        let queue = chain.queue();
        let mut settlement = ended(queue, sent);
        let mut before = None;
        let mut next = book.buffers.first(queue);
        for _ in 0..chain.count().get() {
            let Some(at) = next else {
                break;
            };
            // The settlement writes the record of a frame it keeps.
            let Some(Lying {
                frame: lies,
                behind,
            }) = book.buffers.frame_mut(at)
            else {
                break;
            };
            next = behind;
            let delivery = match went {
                NextIs::None => settlement.frame(&mut lies.record),
                NextIs::OnTheAir => {
                    settlement.left(&mut lies.record);
                    Delivery::Leaves
                }
            };
            match delivery {
                Delivery::Leaves => {
                    book.buffers.leaves(queue, before, at);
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
        // The chain's frames, which the hardware reads, are the first: the
        // oldest that waits is after them.
        let out = self.out::<K, BYTES>(queue);
        let book = &mut *self.book;
        let at = book.waits(queue, out)?;
        let record = book.buffers.frame(at)?.frame.record;
        book.buffers
            .leaves(queue, out.map(|chain| chain.last()), at);
        Some(record)
    }

    fn rewrite(&mut self, queue: Q, mut write: impl FnMut(&mut R, &mut [u8])) {
        self.touches_what_waits::<K, BYTES>(queue);
        // The chain's frames, which the hardware reads, are the first: those
        // that wait are after them.
        let out = self.out::<K, BYTES>(queue);
        let mut next = self.book.waits(queue, out);
        while let Some(at) = next {
            next = self.lends::<K, BYTES>(at, &mut write);
        }
    }

    fn rewrite_head(&mut self, queue: Q, write: impl FnOnce(&mut R, &mut [u8])) {
        self.touches_what_waits::<K, BYTES>(queue);
        let out = self.out::<K, BYTES>(queue);
        if let Some(at) = self.book.waits(queue, out) {
            self.lends::<K, BYTES>(at, write);
        }
    }
}
