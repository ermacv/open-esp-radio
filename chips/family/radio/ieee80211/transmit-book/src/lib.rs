//! TRIAL (tasks/701, the form of 9cad984e as read in 10e05071; not for
//! merge): the book of a port's transmit buffers.
//!
//! The port holds `N` buffers for the installation's life. The book keeps
//! their order in plain data: the engine's record a buffer, carried and
//! never read; a link a buffer; a list a logical queue; the free list.
//! Every buffer is in exactly one list. A logical queue sends through one
//! hardware queue, fixed where the book is made.
//!
//! A lay takes the free list's head, lets the producer write the buffer
//! through the device and links it at its queue's tail. A publication
//! gives the device the queue's frames by index from its head, as many as
//! join, in one pass; they stay in the list. The device links them as
//! they come; the book counts them as it gives them and makes the chain's
//! value, its [`Chain`]: its logical queue and its count, with which the
//! linked chain alone starts. The device
//! carries that value as a type it cannot make and gives it back at its
//! settlement with the hardware's observation: the book walks that many
//! frames from that queue's head, an acknowledged one moved to the free
//! list, a kept one marked Retry where it lies.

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

use oer_portable_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_port::trial::{
    Delivery, Joins, NoBuffer, NotSettled, Ppdu, Published, Settlement, TxPort, Withdrawn,
};

/// A hardware queue's air now: one view a state.
pub enum AirNow<F, A, E> {
    /// No chain out: the free view.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// The book's value of a chain out: the logical queue it went from and
/// how many frames the book gave. Only the book makes it; a device carries
/// it as its generic `C`, plain data, from the send to the settlement.
#[derive(Clone, Copy)]
pub struct Chain<const Q: usize> {
    queue: Index<Q>,
    count: usize,
}

/// What a settlement answers: the free view, the chain's value `C` the
/// device was given at the send and the hardware's observation `O`.
pub struct Settled<F, C, O> {
    /// The hardware queue's free view.
    pub free: F,
    /// The chain's value, given back.
    pub chain: C,
    /// What the hardware observed of the chain's end.
    pub observation: O,
}

/// The chip HAL's atoms over `N` buffers of `BYTES` bytes and `H` hardware
/// queues, a chain out carried as `C`: plain data, which the device's
/// views hold as their state holds it.
pub trait Device<const N: usize, const BYTES: usize, const H: usize, C: Copy> {
    /// What the hardware observes of a chain's end.
    type Observation;
    /// A hardware queue's free view.
    type Free<'d>: Free<N, C, OnAir = Self::OnAir<'d>>
    where
        Self: 'd;
    /// A chain on the air.
    type OnAir<'d>: OnAir<Ended = Self::Ended<'d>>
    where
        Self: 'd;
    /// An ended chain.
    type Ended<'d>: Ended<C, Free = Self::Free<'d>, Observation = Self::Observation>
    where
        Self: 'd;

    /// The air of `hardware` now.
    fn air(
        &mut self,
        hardware: Index<H>,
    ) -> AirNow<Self::Free<'_>, Self::OnAir<'_>, Self::Ended<'_>>;

    /// Lay a frame in `buffer`, which no list but the free list held and no
    /// chain holds: `write` writes its bytes and answers their length.
    fn lay(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8]) -> Length<BYTES>);
}

/// A hardware queue's free view: it alone writes a waiting frame and
/// links a chain.
pub trait Free<const N: usize, C>: Sized {
    /// The chain linked and not yet started.
    type Linked: Linked<C, OnAir = Self::OnAir>;
    /// The chain on the air.
    type OnAir;

    /// Lend the MPDU of the frame in `buffer`, which the hardware sent and
    /// no chain holds, to `write`: its bytes, for another send.
    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8]));

    /// Link `first` alone, as a single MPDU.
    fn link_single(self, first: Index<N>) -> Self::Linked;

    /// Link `first` and each of `rest`, in their order, as one aggregate.
    fn link_aggregate(self, first: Index<N>, rest: impl Iterator<Item = Index<N>>) -> Self::Linked;
}

/// A linked chain: it alone starts, with the book's value of it.
pub trait Linked<C>: Sized {
    /// The chain on the air.
    type OnAir;

    /// Start the chain, carrying `chain` to its settlement.
    fn start(self, chain: C) -> Self::OnAir;
}

/// A chain on the air.
pub trait OnAir: Sized {
    /// The ended chain.
    type Ended;
    /// The end, if the hardware reports it; the view back if not.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    fn ended(self) -> Result<Self::Ended, Self>;
}

/// An ended chain.
pub trait Ended<C>: Sized {
    /// The free view.
    type Free;
    /// What the hardware observed of the end.
    type Observation;
    /// The chain detached under the hardware's proof, its value given back
    /// with the observation.
    ///
    /// # Errors
    ///
    /// The view back when the hardware held the chain, which it must not
    /// do: the port's indication raised, the air ended until the stop.
    fn settle(self) -> Result<Settled<Self::Free, C, Self::Observation>, Self>;
}

/// A list over the buffers: its first and last buffers and its length. The
/// two buffers are read only while the length is not zero.
#[derive(Clone, Copy)]
struct List<const N: usize> {
    head: Index<N>,
    tail: Index<N>,
    length: usize,
}

impl<const N: usize> List<N> {
    const EMPTY: Self = Self {
        head: Index::FIRST,
        tail: Index::FIRST,
        length: 0,
    };

    /// `at` linked at the tail.
    fn push(&mut self, links: &mut [Index<N>; N], at: Index<N>) {
        if self.length == 0 {
            self.head = at;
        } else {
            *self.tail.slot(links) = at;
        }
        self.tail = at;
        self.length = self.length.saturating_add(1);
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
        self.length = self.length.saturating_sub(1);
    }
}

/// The book of `N` buffers for `Q` logical queues over `H` hardware
/// queues, the engine's records `R`.
pub struct Book<R, const N: usize, const Q: usize, const H: usize> {
    /// Each buffer's record: the engine's, carried and never read here.
    records: [R; N],
    /// Each buffer's next in its list: read only within the list's length.
    links: [Index<N>; N],
    /// Each logical queue's list.
    queues: [List<N>; Q],
    /// Each logical queue's hardware queue.
    hardware: [Index<H>; Q],
    /// The buffers no logical queue holds.
    free: List<N>,
}

impl<R: Copy + Default, const N: usize, const Q: usize, const H: usize> Book<R, N, Q, H> {
    /// Every buffer free; logical queue `q` sends through `hardware[q]`.
    pub fn new(hardware: [Index<H>; Q]) -> Self {
        let mut links = Index::every();
        let mut free = List::EMPTY;
        for at in Index::<N>::every() {
            free.push(&mut links, at);
        }
        Self {
            records: [R::default(); N],
            links,
            queues: [List::EMPTY; Q],
            hardware,
            free,
        }
    }

    /// The frames of `queue`, oldest first: their buffers and records.
    fn frames(&self, queue: Index<Q>) -> impl Iterator<Item = (Index<N>, &R)> + '_ {
        let list = queue.read(&self.queues);
        let mut at = list.head;
        (0..list.length).map(move |_| {
            let here = at;
            at = here.read(&self.links);
            (here, here.entry(&self.records))
        })
    }

    /// The records of `queue`'s frames, oldest first.
    #[cfg(test)]
    fn records(&self, queue: Index<Q>) -> impl Iterator<Item = R> + '_ {
        self.frames(queue).map(|(_, record)| *record)
    }

    /// The buffers of `queue`'s list, oldest first, and of the free list.
    #[cfg(test)]
    fn lists(
        &self,
    ) -> (
        [impl Iterator<Item = Index<N>> + '_; Q],
        impl Iterator<Item = Index<N>> + '_,
    ) {
        (
            core::array::from_fn(|q| self.walk(Index::<Q>::residue(q).read(&self.queues))),
            self.walk(self.free),
        )
    }

    #[cfg(test)]
    fn walk(&self, list: List<N>) -> impl Iterator<Item = Index<N>> + '_ {
        let mut at = list.head;
        (0..list.length).map(move |_| {
            let here = at;
            at = here.read(&self.links);
            here
        })
    }
}

/// A device's proof that its hardware queues were taken down: no chain is
/// out and the hardware reads no buffer. Only the device's stop makes one.
pub trait Stopped {}

impl<R: Copy + Default, const N: usize, const Q: usize, const H: usize> Book<R, N, Q, H> {
    /// After the device's stop, every frame of every logical queue to
    /// `not_sent`, oldest first a queue, in the queues' order, as not sent;
    /// every buffer free.
    pub fn empty(&mut self, _stopped: &impl Stopped, mut not_sent: impl FnMut(Index<Q>, R)) {
        for queue in Index::<Q>::every() {
            let list = queue.read(&self.queues);
            let mut at = list.head;
            for _ in 0..list.length {
                let next = at.read(&self.links);
                not_sent(queue, at.read(&self.records));
                self.free.push(&mut self.links, at);
                at = next;
            }
            *queue.slot(&mut self.queues) = List::EMPTY;
        }
    }
}

/// The port's transmit side: the book and the device, lent together.
pub struct Port<'a, R, D, const N: usize, const Q: usize, const H: usize> {
    /// The book.
    pub book: &'a mut Book<R, N, Q, H>,
    /// The device.
    pub device: &'a mut D,
}

impl<R, D, const N: usize, const BYTES: usize, const Q: usize, const H: usize>
    TxPort<Index<Q>, Index<H>, R, D::Observation, BYTES> for Port<'_, R, D, N, Q, H>
where
    R: Copy + Default,
    D: Device<N, BYTES, H, Chain<Q>>,
{
    fn lay(
        &mut self,
        queue: Index<Q>,
        record: R,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Result<(), NoBuffer> {
        let book = &mut *self.book;
        let free = book.free;
        if free.length == 0 {
            return Err(NoBuffer);
        }
        let at = free.head;
        let next = at.read(&book.links);
        book.free.unlink(&mut book.links, None, at, next);
        self.device.lay(at, write);
        *at.slot(&mut book.records) = record;
        queue.slot(&mut book.queues).push(&mut book.links, at);
        Ok(())
    }

    fn publish(
        &mut self,
        queue: Index<Q>,
        ppdu: Ppdu,
        mut decide: impl FnMut(&R) -> Joins,
    ) -> Published {
        let book = &*self.book;
        let AirNow::Free(free) = self.device.air(queue.read(&book.hardware)) else {
            return Published::Busy;
        };
        let mut joining = book
            .frames(queue)
            .take_while(|(_, record)| decide(record) == Joins::Yes)
            .map(|(at, _)| at);
        let Some(first) = joining.next() else {
            return Published::Nothing;
        };
        // The book counts the frames as it gives them: the first, then each
        // the device takes.
        let mut count = 1_usize;
        let linked = match ppdu {
            Ppdu::Single => free.link_single(first),
            Ppdu::Aggregate => {
                free.link_aggregate(first, joining.inspect(|_| count = count.saturating_add(1)))
            }
        };
        linked.start(Chain { queue, count });
        Published::Sent
    }

    fn settle<S: Settlement<R>>(
        &mut self,
        category: Index<H>,
        ended: impl FnOnce(Index<Q>, D::Observation) -> S,
    ) -> Result<S, NotSettled> {
        let book = &mut *self.book;
        let end = match self.device.air(category) {
            AirNow::Free(_) => return Err(NotSettled::Free),
            AirNow::OnAir(on_air) => match on_air.ended() {
                Ok(end) => end,
                Err(_) => return Err(NotSettled::OnAir),
            },
            AirNow::Ended(end) => end,
        };
        let Ok(Settled {
            mut free,
            chain: Chain { queue, count },
            observation,
        }) = end.settle()
        else {
            return Err(NotSettled::Held);
        };
        let mut settlement = ended(queue, observation);
        let mut before = None;
        let mut at = queue.read(&book.queues).head;
        for _ in 0..count {
            let next = at.read(&book.links);
            let record = at.read(&book.records);
            match settlement.frame(&record) {
                Delivery::Acknowledged => {
                    queue
                        .slot(&mut book.queues)
                        .unlink(&mut book.links, before, at, next);
                    book.free.push(&mut book.links, at);
                    settlement.done(record);
                }
                Delivery::Kept => {
                    free.rewrite(at, |mpdu| settlement.retry(&record, mpdu));
                    before = Some(at);
                }
            }
            at = next;
        }
        Ok(settlement)
    }

    fn withdraw(&mut self, queue: Index<Q>, mut chosen: impl FnMut(&R) -> bool) -> Withdrawn<R> {
        let book = &mut *self.book;
        let AirNow::Free(_) = self.device.air(queue.read(&book.hardware)) else {
            return Withdrawn::Busy;
        };
        let mut before = None;
        let mut at = queue.read(&book.queues).head;
        for _ in 0..queue.read(&book.queues).length {
            let next = at.read(&book.links);
            let record = at.read(&book.records);
            if chosen(&record) {
                queue
                    .slot(&mut book.queues)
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
