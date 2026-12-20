//! TRIAL (tasks/701, the form of 1ed01683; not for merge): the engine's
//! book of one transmit queue.
//!
//! A frame lies in one place at a time: a slot of the book while it waits,
//! the port's chain while it is on the air, and back. A slot is `Free` or a
//! frame with its record and its buffer's handle; a frame on the air is in
//! no slot, and its record went down with its handle. A slot's index is its
//! frame's age modulo the book's capacity: from `next`, the slot the next
//! frame takes, the walk over the capacity meets the frames oldest first,
//! gaps (a withdrawn or sent frame's slot) passed over.
//!
//! The book's three operations of a publication and its end: take the
//! oldest frames in order, after a look that decides which of them join
//! ([`Book::joining`], then [`Book::take_oldest`]); take back what the
//! chain returns ([`settle`]); put the kept frames back before the waiting
//! ones, each into its own slot, which is older than every waiting frame
//! ([`Book::put_back`]).

use oer_portable_bounded::Index;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, EndedChain, FrameAccess, FreeAir, OnAirChain, OneQueuePort,
};

#[cfg(test)]
mod tests;

/// What the engine keeps of a frame while it lives, and what goes down
/// with its buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<const CAP: usize> {
    /// The MSDU the frame carries.
    pub msdu: u16,
    /// The sequence number it goes with.
    pub sequence: u16,
    /// Its own slot: its age modulo the capacity.
    pub slot: Index<CAP>,
}

/// A slot of the book.
enum Slot<H, const CAP: usize> {
    Free,
    Frame(Record<CAP>, H),
}

/// The book of `CAP` frames, their buffers' handles `H`.
pub struct Book<H, const CAP: usize> {
    slots: [Slot<H, CAP>; CAP],
    /// The slot the next frame takes.
    next: Index<CAP>,
}

/// What a fill did.
#[derive(Debug, Eq, PartialEq)]
pub enum Filled<H, const CAP: usize> {
    /// The frame waits in this slot.
    Waits(Index<CAP>),
    /// The next slot holds a waiting frame: the frame back.
    Full(H),
    /// The next slot is the own slot of the oldest frame on the air, which
    /// keeps its place in the order until its chain settles: the frame
    /// back.
    OnAir(H),
}

/// Whether a frame joins a publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Joins {
    /// It goes with the frames before it.
    Yes,
    /// It and every younger frame wait.
    No,
}

/// What a publication did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Published {
    /// One frame went as a single.
    Single,
    /// These frames went as one aggregate.
    Aggregate(usize),
    /// No frame joined: nothing went.
    Nothing,
    /// A chain is on the air or ended: nothing went.
    Busy,
}

/// How a frame's life ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The peer acknowledged it.
    Delivered,
    /// It was kept for another send, and its own slot holds a younger
    /// frame: it is not sent again. The fill's rule excludes it (the
    /// oldest frame on the air keeps its slot); handled, not reached.
    NoRoom,
    /// The engine withdrew it before it was sent.
    Withdrawn,
}

/// What a turn of the end found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Settled {
    /// No chain on the air.
    Idle,
    /// The chain is on the air.
    OnAir,
    /// The chain ended and every frame came back.
    Ended,
    /// The hardware held the chain: nothing came back.
    Held,
}

impl<H, const CAP: usize> Book<H, CAP> {
    /// No frame.
    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| Slot::Free),
            next: Index::constant::<0>(),
        }
    }

    /// The slots oldest first.
    fn ages(&self) -> impl Iterator<Item = Index<CAP>> + use<H, CAP> {
        let next = self.next;
        Index::<CAP>::every()
            .into_iter()
            .map(move |step| next.advance(step.get()))
    }

    /// `frame` waits, the youngest, its record made here, unless the next
    /// slot is taken: by a waiting frame, or as the own slot of the oldest
    /// frame on `port`'s air, which the air names.
    pub fn fill<P>(&mut self, port: &mut P, msdu: u16, sequence: u16, frame: H) -> Filled<H, CAP>
    where
        P: OneQueuePort<Record<CAP>, Frame = H>,
    {
        let at = self.next;
        let (_access, air) = port.queue();
        let oldest = match air {
            AirNow::Free(_) => None,
            AirNow::OnAir(chain) => Some(chain.first()),
            AirNow::Ended(chain) => Some(chain.first()),
        };
        if oldest.is_some_and(|oldest| oldest.slot == at) {
            return Filled::OnAir(frame);
        }
        let slot = at.slot(&mut self.slots);
        match slot {
            Slot::Free => {
                *slot = Slot::Frame(
                    Record {
                        msdu,
                        sequence,
                        slot: at,
                    },
                    frame,
                );
                self.next = at.advance(1);
                Filled::Waits(at)
            }
            Slot::Frame(..) => Filled::Full(frame),
        }
    }

    /// The records of the frames waiting, oldest first.
    pub fn waiting(&self) -> impl Iterator<Item = Record<CAP>> + '_ {
        self.ages().filter_map(|at| match at.entry(&self.slots) {
            Slot::Frame(record, _) => Some(*record),
            Slot::Free => None,
        })
    }

    /// How many of the oldest waiting frames join a publication: those
    /// before the first `decide` refuses. A look: nothing changes.
    pub fn joining(&self, mut decide: impl FnMut(&Record<CAP>) -> Joins) -> usize {
        let mut joining = 0_usize;
        for at in self.ages() {
            match at.entry(&self.slots) {
                Slot::Free => {}
                Slot::Frame(record, _) => match decide(record) {
                    Joins::Yes => joining = joining.saturating_add(1),
                    Joins::No => break,
                },
            }
        }
        joining
    }

    /// The `count` oldest waiting frames, taken as the iterator is walked,
    /// oldest first; fewer when fewer wait. A take leaves its slot `Free`,
    /// its true state after a take whatever it held.
    pub fn take_oldest(&mut self, count: usize) -> TakeOldest<'_, H, CAP> {
        let ages = Index::<CAP>::every().into_iter();
        TakeOldest {
            next: self.next,
            slots: &mut self.slots,
            ages,
            left: count,
        }
    }

    /// Put a frame the chain returned back into its own slot, before every
    /// waiting frame.
    ///
    /// # Errors
    ///
    /// The frame back when its slot holds a younger frame, taken while it
    /// was on the air.
    pub fn put_back(&mut self, record: Record<CAP>, frame: H) -> Result<(), (Record<CAP>, H)> {
        let slot = record.slot.slot(&mut self.slots);
        match slot {
            Slot::Free => {
                *slot = Slot::Frame(record, frame);
                Ok(())
            }
            Slot::Frame(..) => Err((record, frame)),
        }
    }

    /// Withdraw the frame waiting in `at`, if one waits there.
    pub fn withdraw(&mut self, at: Index<CAP>) -> Option<(Record<CAP>, H)> {
        match core::mem::replace(at.slot(&mut self.slots), Slot::Free) {
            Slot::Free => None,
            Slot::Frame(record, frame) => Some((record, frame)),
        }
    }

    /// Withdraw every waiting frame, oldest first, to `each`.
    pub fn withdraw_all(&mut self, mut each: impl FnMut(Record<CAP>, H)) {
        for at in self.ages() {
            if let Some((record, frame)) = self.withdraw(at) {
                each(record, frame);
            }
        }
    }
}

impl<H, const CAP: usize> Default for Book<H, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// The oldest waiting frames, taken one a step ([`Book::take_oldest`]).
pub struct TakeOldest<'b, H, const CAP: usize> {
    next: Index<CAP>,
    slots: &'b mut [Slot<H, CAP>; CAP],
    ages: <[Index<CAP>; CAP] as IntoIterator>::IntoIter,
    left: usize,
}

impl<H, const CAP: usize> Iterator for TakeOldest<'_, H, CAP> {
    type Item = (H, Record<CAP>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        for step in self.ages.by_ref() {
            let at = self.next.advance(step.get());
            match core::mem::replace(at.slot(self.slots), Slot::Free) {
                Slot::Free => {}
                Slot::Frame(record, frame) => {
                    self.left = self.left.saturating_sub(1);
                    return Some((frame, record));
                }
            }
        }
        None
    }
}

/// Send the oldest waiting frame as a single on the free air.
pub fn publish_single<P, const CAP: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP>,
) -> Published
where
    P: OneQueuePort<Record<CAP>>,
{
    let (_access, air) = port.queue();
    let AirNow::Free(free) = air else {
        return Published::Busy;
    };
    match book.take_oldest(1).next() {
        Some(first) => {
            free.send_single(first);
            Published::Single
        }
        None => Published::Nothing,
    }
}

/// Send the oldest waiting frames `decide` lets join, in their order, as
/// one aggregate on the free air.
pub fn publish_aggregate<P, const CAP: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP>,
    decide: impl FnMut(&Record<CAP>) -> Joins,
) -> Published
where
    P: OneQueuePort<Record<CAP>>,
{
    let (_access, air) = port.queue();
    let AirNow::Free(free) = air else {
        return Published::Busy;
    };
    let joining = book.joining(decide);
    let mut frames = book.take_oldest(joining);
    match frames.next() {
        Some(first) => {
            free.send_aggregate(first, frames);
            Published::Aggregate(joining)
        }
        None => Published::Nothing,
    }
}

/// A turn of the end: when the chain ended, every frame back; each
/// `delivered` says the peer acknowledged ends with `done` and its handle
/// goes `home`; each other is readied for another send and put back into
/// its own slot, before every waiting frame, or, its slot taken, ends as
/// [`Outcome::NoRoom`].
pub fn settle<P, const CAP: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP>,
    mut delivered: impl FnMut(&Record<CAP>) -> bool,
    mut done: impl FnMut(Record<CAP>, Outcome),
    mut home: impl FnMut(P::Frame),
) -> Settled
where
    P: OneQueuePort<Record<CAP>>,
{
    let (access, air) = port.queue();
    let ended = match air {
        AirNow::Free(_) => return Settled::Idle,
        AirNow::OnAir(on_air) => match on_air.ended() {
            Ok(ended) => ended,
            Err(_) => return Settled::OnAir,
        },
        AirNow::Ended(ended) => ended,
    };
    let each = |mut frame: P::Frame, record: Record<CAP>| {
        if delivered(&record) {
            done(record, Outcome::Delivered);
            home(frame);
            return;
        }
        access.mark_retry(&mut frame);
        if let Err((record, frame)) = book.put_back(record, frame) {
            done(record, Outcome::NoRoom);
            home(frame);
        }
    };
    match ended.settle(each) {
        Ok(_) => Settled::Ended,
        Err(_) => Settled::Held,
    }
}
