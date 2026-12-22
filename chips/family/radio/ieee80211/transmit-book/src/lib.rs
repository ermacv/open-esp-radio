//! The book of a port's transmit buffers.
//!
//! The port holds `N` buffers for the installation's life. The book keeps
//! their order in plain data: the engine's record a buffer and what the
//! device answered of its lay, carried and never read; a link a buffer; a
//! list an access category, the engine's
//! logical queue; the free list. Every buffer is in exactly one list. An
//! access category sends through one of the device's `H` hardware queues,
//! fixed where the book is placed.
//!
//! A lay takes the free list's head, lets the producer write the buffer
//! through the device and links it at its category's tail. A publication
//! asks the engine's [`Publish`] of the head's record which PPDU it begins
//! and, for an aggregate, of each next record whether it joins; the
//! device links the frames as they come, by index, and they stay in their
//! list. The book counts them as it gives them and makes the chain's
//! value, its [`Chain`]: its category and its count, with which the linked
//! chain alone starts. The device carries that value as a type it cannot
//! make, holds the publication the chain was linked with by its kind, and
//! gives both back at the settlement with the chain's end ([`Sent`]): the
//! book walks that many frames from that category's head, one that leaves
//! moved to the free list, one kept marked Retry where it lies.
//!
//! A list keeps its length as it links and unlinks a buffer, so a read of
//! a category answers at once. The device's stop ends each chain on the
//! air as aborted and leaves every list as it was: the engine settles
//! those chains and withdraws what rests.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests;

use core::mem::MaybeUninit;

use oer_portable_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_port::{
    ByCategory, CHAIN_FRAMES, ChainLength, Contention, Delivery, HardwareIs, Ieee80211Capabilities,
    InterfaceRole, Joins, NoBuffer, Ppdu, Publish, Published, QueueNow, RemainingLifetime, Sent,
    SentOf, Settlement, TxPort, TxTypes, Withdrawn,
};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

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

/// The book's value of a chain out: the access category it went from and
/// how many frames the book gave. Only the book makes it; a device carries
/// it as its generic `C`, plain data, from the send to the settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chain {
    queue: WmmAccessCategory,
    count: ChainLength,
}

/// What a settlement answers: the free view, the chain's value `C` the
/// device was given at the send, and the chain as it went, `W`
/// ([`SentBy`]).
pub struct Settled<F, C, W> {
    /// The hardware queue's free view.
    pub free: F,
    /// The chain's value, given back.
    pub chain: C,
    /// The publication the chain was linked with, given back, and how it
    /// ended: of one kind, by type.
    pub sent: W,
}

/// The chip's atoms over `N` buffers of `BYTES` bytes and `H` hardware
/// queues, a chain out carried as `C` and sent as the engine's
/// publications, a single's `S` or an aggregate's `A`: plain data, which
/// the device's state of a queue holds by its kind from the link to the
/// settlement. Its stop ends each chain on the air: the chain has ended
/// aborted.
pub trait Device<const N: usize, const BYTES: usize, const H: usize, C: Copy, S, A>:
    DeviceTypes
{
    /// A hardware queue's free view.
    type Free<'d>: Free<N, C, S, A, Laid = Self::Laid>
    where
        Self: 'd;
    /// An ended chain.
    type Ended<'d>: Ended<C, Free = Self::Free<'d>, Sent = SentBy<Self, S, A>>
    where
        Self: 'd;

    /// What the air of `hardware` is now, with the value of its chain out,
    /// read and changing nothing.
    fn air_is(&self, hardware: Index<H>) -> AirIs<C>;

    /// The free view of `hardware`; `None`: a chain is out.
    fn free(&mut self, hardware: Index<H>) -> Option<Self::Free<'_>>;

    /// A chain that ended and is not settled, one the stop ended among
    /// them. Which hardware queue ended is the hardware's to say: it is
    /// asked once a call, of all the chains on the air. The end
    /// stays where it lies, in the hardware or in the device's state, until
    /// the settlement takes it, so a view let go loses none. `None`: no chain ended.
    fn ended(&mut self) -> Option<Self::Ended<'_>>;

    /// Lay a frame of `link` in `buffer`, which no list but the free list
    /// held and no chain holds: `write` writes its bytes and answers their
    /// length. The answer is what a chain this frame goes in needs of the
    /// lay, which the book keeps beside the frame's record and gives with
    /// the frame at each link.
    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<N>,
        link: &Self::Link<I>,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Self::Laid;
}

/// A hardware queue's free view: it alone writes a waiting frame and
/// links a chain.
pub trait Free<const N: usize, C, S, A>: Sized {
    /// The chain linked and not yet started.
    type Linked: Linked<C>;
    /// What a lay answered of its frame.
    type Laid;

    /// Lend the MPDU of the frame in `buffer`, which the hardware sent and
    /// no chain holds, to `write`: its bytes, for another send.
    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8]));

    /// Link the frame `first`, its buffer and what its lay answered, alone,
    /// as a single MPDU sent as `plan` says.
    fn link_single(self, first: (Index<N>, Self::Laid), plan: &S) -> Self::Linked;

    /// Link the frame `first` and each of `rest`, in their order, each its
    /// buffer and what its lay answered, as one aggregate sent as `plan`
    /// says.
    fn link_aggregate(
        self,
        first: (Index<N>, Self::Laid),
        rest: impl Iterator<Item = (Index<N>, Self::Laid)>,
        plan: &A,
    ) -> Self::Linked;
}

/// A linked chain: it alone starts, with the book's value of it.
pub trait Linked<C>: Sized {
    /// Start the chain with `contention`, its category's AIFSN and the backoff drawn for this
    /// start, and `lifetime`, the time its frames have left to live,
    /// carrying `chain` to its settlement. The device writes the three with
    /// the start and keeps none.
    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    );
}

/// An ended chain.
pub trait Ended<C>: Sized {
    /// The free view.
    type Free;
    /// The chain as it went.
    type Sent;
    /// The chain detached under the hardware's proof, its value and its
    /// publication given back with its end. `None`: nothing to
    /// settle yet. Either its frames are on the air after all, and the
    /// chain ends once more; or the hardware held the chain, which it must
    /// not do: the device raised the port's indication, and its hardware
    /// queue gives nothing until the stop, so no later [`Device::ended`]
    /// gives this chain before it.
    fn settle(self) -> Option<Settled<Self::Free, C, Self::Sent>>;
}

/// A list over the buffers: its first and last buffers and its length. The
/// two buffers are read only while the length is not zero.
#[derive(Clone, Copy)]
struct List<const N: usize> {
    head: Index<N>,
    tail: Index<N>,
    length: Length<N>,
}

impl<const N: usize> List<N> {
    const EMPTY: Self = Self {
        head: Index::FIRST,
        tail: Index::FIRST,
        length: Length::ZERO,
    };

    /// `at` linked at the tail.
    fn push(&mut self, links: &mut [Index<N>; N], at: Index<N>) {
        if self.length.get() == 0 {
            self.head = at;
        } else {
            *self.tail.slot(links) = at;
        }
        self.tail = at;
        self.length = self.length.increment();
    }

    /// `at`, whose list buffer before is `before` and after is `next`,
    /// unlinked.
    fn unlink(
        &mut self,
        links: &mut [Index<N>; N],
        before: Option<Index<N>>,
        at: Index<N>,
        next: Index<N>,
    ) {
        match before {
            None => self.head = next,
            Some(before) => {
                *before.slot(links) = next;
                if self.tail == at {
                    self.tail = before;
                }
            }
        }
        self.length = self.length.decrement();
    }
}

/// The book of `N` buffers for the four access categories over `H`
/// hardware queues, the engine's records `R` and the device's `L` of each
/// lay. Placed where it lives and reached by `&mut`.
pub struct Book<R, L, const N: usize, const H: usize> {
    /// Each buffer's record: the engine's, carried and never read here.
    records: [R; N],
    /// What the device answered of each buffer's last lay, given with the
    /// frame to each chain it goes in: carried and never read here. As a
    /// record, the default stands in a buffer no lay wrote, which no list
    /// but the free one holds, and so reaches no link.
    laid: [L; N],
    /// Each buffer's next in its list: read only within the list's length.
    links: [Index<N>; N],
    /// Each access category's list.
    queues: ByCategory<List<N>>,
    /// Each access category's hardware queue.
    hardware: ByCategory<Index<H>>,
    /// The buffers no access category holds.
    free: List<N>,
}

impl<R: Copy + Default, L: Copy + Default, const N: usize, const H: usize> Book<R, L, N, H> {
    /// The book placed in `place`, every buffer free; each access
    /// category sends through its hardware queue of `hardware`.
    pub fn place(place: &mut MaybeUninit<Self>, hardware: ByCategory<Index<H>>) -> &mut Self {
        let book = place.write(Self {
            records: [R::default(); N],
            laid: [L::default(); N],
            links: Index::every(),
            queues: ByCategory::from_fn(|_| List::EMPTY),
            hardware,
            free: List::EMPTY,
        });
        for at in Index::<N>::every() {
            book.free.push(&mut book.links, at);
        }
        book
    }

    /// The frames of `queue`, oldest first: their buffers and records.
    fn frames(&self, queue: WmmAccessCategory) -> impl Iterator<Item = (Index<N>, &R)> + '_ {
        let list = *self.queues.at(queue);
        let mut at = list.head;
        (0..list.length.get()).map(move |_| {
            let here = at;
            at = here.read(&self.links);
            (here, here.entry(&self.records))
        })
    }
}

/// A device's types, apart from its geometry: what [`TxTypes`] of its port
/// names.
pub trait DeviceTypes {
    /// The link of the interface `I` a frame is laid for: what the device
    /// writes of the interface and its key beside the frame.
    type Link<I: InterfaceRole>;
    /// The evidence of a single's acknowledgement.
    type Ack;
    /// The evidence of an aggregate's BlockAck.
    type BlockAck;
    /// The air's denial.
    type Denial;
    /// What a lay answers of its frame, for each chain the frame goes in.
    type Laid: Copy + Default;
}

/// An ended chain of the device `D`, as its settlement tells it.
pub type SentBy<D, S, A> =
    Sent<S, A, <D as DeviceTypes>::Ack, <D as DeviceTypes>::BlockAck, <D as DeviceTypes>::Denial>;

/// The port's transmit side: the book and the device, lent together.
pub struct Port<'a, R, D: DeviceTypes, const N: usize, const H: usize> {
    /// The book.
    pub book: &'a mut Book<R, D::Laid, N, H>,
    /// The device.
    pub device: &'a mut D,
}

impl<R, D: DeviceTypes, const N: usize, const H: usize> TxTypes for Port<'_, R, D, N, H> {
    type Link<I: InterfaceRole> = D::Link<I>;
    type Ack = D::Ack;
    type BlockAck = D::BlockAck;
    type Denial = D::Denial;
}

impl<R, D, S, A, const N: usize, const BYTES: usize, const H: usize>
    TxPort<WmmAccessCategory, R, S, A, BYTES, N> for Port<'_, R, D, N, H>
where
    R: Copy + Default,
    S: Copy,
    A: Copy,
    D: Device<N, BYTES, H, Chain, S, A>,
{
    fn lay<I: InterfaceRole>(
        &mut self,
        queue: WmmAccessCategory,
        link: &Self::Link<I>,
        record: R,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Result<(), NoBuffer> {
        let book = &mut *self.book;
        let free = book.free;
        if free.length.get() == 0 {
            return Err(NoBuffer);
        }
        let at = free.head;
        let next = at.read(&book.links);
        book.free.unlink(&mut book.links, None, at, next);
        *at.slot(&mut book.laid) = self.device.lay(at, link, write);
        *at.slot(&mut book.records) = record;
        book.queues.at_mut(queue).push(&mut book.links, at);
        Ok(())
    }

    fn publish<K: Ieee80211Capabilities>(
        &mut self,
        queue: WmmAccessCategory,
        publication: &mut impl Publish<R, S, A, K>,
    ) -> Published {
        let book = &*self.book;
        let Some(free) = self.device.free(*book.hardware.at(queue)) else {
            return Published::Busy;
        };
        let mut frames = book.frames(queue).peekable();
        let Some((first, head)) = frames.next() else {
            return Published::Nothing;
        };
        let next = frames.peek().map(|&(_, record)| record);
        let Some(ppdu) = publication.first(head, next) else {
            return Published::Nothing;
        };
        // The book counts the frames as it gives them: the first, then each
        // the device takes, at most a chain's `CHAIN_FRAMES` in all, so that
        // the count is exact.
        let mut count = ChainLength::constant::<1>();
        let linked = match &ppdu {
            Ppdu::Single(plan) => free.link_single((first, first.read(&book.laid)), plan),
            Ppdu::Aggregate(plan) => free.link_aggregate(
                (first, first.read(&book.laid)),
                frames
                    .take_while(|(_, record)| publication.joins(record) == Joins::Yes)
                    .take(CHAIN_FRAMES.saturating_sub(1))
                    .map(|(at, _)| {
                        count = count.increment();
                        (at, at.read(&book.laid))
                    }),
                plan,
            ),
        };
        // The contention and the lifetime are asked once, here, as the chain
        // starts: one draw a start; the lifetime of the frames it linked.
        let contention = publication.contention();
        let rest = book
            .frames(queue)
            .skip(1)
            .take(count.get().saturating_sub(1))
            .map(|(_, record)| record);
        let lifetime = publication.lifetime(head, rest);
        linked.start(Chain { queue, count }, contention, lifetime);
        Published::Sent
    }

    fn settle<T: Settlement<R>>(
        &mut self,
        ended: impl FnOnce(WmmAccessCategory, SentOf<Self, S, A>) -> T,
    ) -> Option<T> {
        let book = &mut *self.book;
        let Settled {
            mut free,
            chain: Chain { queue, count },
            sent,
        } = 'settled: {
            // A chain with nothing to settle yet hides no other: the others
            // are asked, one a hardware queue at most.
            for _ in 0..H {
                if let Some(settled) = self.device.ended()?.settle() {
                    break 'settled settled;
                }
            }
            return None;
        };
        let mut settlement = ended(queue, sent);
        let mut before = None;
        let mut at = book.queues.at(queue).head;
        for _ in 0..count.get() {
            let next = at.read(&book.links);
            // The settlement writes the record of a frame it keeps.
            let record = at.slot(&mut book.records);
            match settlement.frame(record) {
                Delivery::Leaves => {
                    book.queues
                        .at_mut(queue)
                        .unlink(&mut book.links, before, at, next);
                    book.free.push(&mut book.links, at);
                }
                Delivery::Kept => {
                    free.rewrite(at, |mpdu| settlement.retry(record, mpdu));
                    before = Some(at);
                }
            }
            at = next;
        }
        Some(settlement)
    }

    fn queue(&self, queue: WmmAccessCategory) -> QueueNow<N> {
        // The chain out counts for its own access category alone: another
        // category on the same hardware queue has no frame in it.
        let of_queue = |chain: Chain| {
            if chain.queue == queue {
                chain.count
            } else {
                ChainLength::ZERO
            }
        };
        let (out, hardware) = match self.device.air_is(*self.book.hardware.at(queue)) {
            AirIs::Free => (ChainLength::ZERO, HardwareIs::Free),
            AirIs::Sending(chain) => (of_queue(chain), HardwareIs::Sending),
            AirIs::Ended(chain) => (of_queue(chain), HardwareIs::Ended),
        };
        QueueNow {
            laid: self.book.queues.at(queue).length,
            out,
            hardware,
        }
    }

    fn withdraw(
        &mut self,
        queue: WmmAccessCategory,
        mut chosen: impl FnMut(&R) -> bool,
    ) -> Withdrawn<R> {
        let book = &mut *self.book;
        if self.device.free(*book.hardware.at(queue)).is_none() {
            return Withdrawn::Busy;
        }
        let list = *book.queues.at(queue);
        let mut before = None;
        let mut at = list.head;
        for _ in 0..list.length.get() {
            let next = at.read(&book.links);
            let record = at.read(&book.records);
            if chosen(&record) {
                book.queues
                    .at_mut(queue)
                    .unlink(&mut book.links, before, at, next);
                book.free.push(&mut book.links, at);
                return Withdrawn::Taken(record);
            }
            before = Some(at);
            at = next;
        }
        Withdrawn::None
    }
}
