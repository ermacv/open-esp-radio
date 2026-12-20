//! TRIAL (tasks/701, the form of a133f75f with the lists of 41dca665; not
//! for merge): the engine's book of transmit frames, the frame staying in
//! its slot.
//!
//! A slot is its buffer's: `Free`, or the frame that lies in it from its
//! fill to its delivery or withdrawal, its record and its lending's
//! receipt. A logical queue is a list over the slots: its head, its tail
//! and its length, and a link a slot, read only within the list's length.
//! A queue costs its list and no slot.
//!
//! A publication of one queue lends the port its frames by reference from
//! the head, as many as join; they stay where they lie. The device answers
//! at the settlement how many went and from which queue: the book goes over
//! that many frames from that queue's head, a delivered frame leaving its
//! slot through the free queue's release, a kept one marked Retry where it
//! lies. Nothing of the chain is recorded here: the device's answer is its
//! one record.

use oer_portable_bounded::Index;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, EndedChain, FreeQueue, OnAirChain, Placed, QueuePort, Settled,
};

#[cfg(test)]
mod tests;

/// What the engine keeps of a frame while it lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    /// The MSDU the frame carries.
    pub msdu: u16,
    /// The sequence number it goes with.
    pub sequence: u16,
}

/// A slot of the book.
enum Slot<R> {
    Free,
    Frame(Record, R),
}

/// A logical queue's list: its first and last slots and its length. The
/// two slots are read only while the length is not zero.
#[derive(Clone, Copy)]
struct List<const CAP: usize> {
    head: Index<CAP>,
    tail: Index<CAP>,
    length: usize,
}

/// The book of `CAP` slots, a buffer's each, for `Q` logical queues, the
/// lendings' receipts `R`.
pub struct Book<R, const CAP: usize, const Q: usize> {
    slots: [Slot<R>; CAP],
    /// Each slot's next in its list: read only within the list's length.
    links: [Index<CAP>; CAP],
    queues: [List<CAP>; Q],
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
    /// A chain went.
    Sent,
    /// No frame of the queue joined: nothing went.
    Nothing,
    /// A chain is on the air or ended: nothing went; the settlement comes
    /// first.
    Busy,
}

/// Why a settlement did nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotSettled {
    /// No chain was out.
    Free,
    /// The chain is still on the air: its end comes.
    OnAir,
    /// The hardware held the ended chain: the port's indication is raised
    /// and its stop comes.
    Held,
}

/// What a withdrawal answered.
#[derive(Debug, Eq, PartialEq)]
pub enum Withdrawn<H> {
    /// The frame left its slot, its buffer released.
    Taken(Record, H),
    /// No frame of the queue was chosen.
    None,
    /// A chain is on the air or ended: the acceptance point is the next
    /// free queue, after the settlement.
    Busy,
}

impl<R, const CAP: usize, const Q: usize> Default for Book<R, CAP, Q> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R, const CAP: usize, const Q: usize> Book<R, CAP, Q> {
    /// No frame; every queue empty.
    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| Slot::Free),
            links: Index::every(),
            queues: [List {
                head: Index::FIRST,
                tail: Index::FIRST,
                length: 0,
            }; Q],
        }
    }

    /// The frame of `record` whose buffer `receipt` lent waits at the tail
    /// of `queue`, in its buffer's slot. A receipt in hand has its slot
    /// free: a buffer is lent once.
    pub fn fill(&mut self, queue: Index<Q>, record: Record, receipt: R)
    where
        R: Placed<CAP>,
    {
        let at = receipt.place();
        *at.slot(&mut self.slots) = Slot::Frame(record, receipt);
        let list = queue.slot(&mut self.queues);
        if list.length == 0 {
            list.head = at;
        } else {
            *list.tail.slot(&mut self.links) = at;
        }
        list.tail = at;
        list.length = list.length.saturating_add(1);
    }

    /// The frames of `queue`, oldest first: a step a slot of its list.
    fn frames(&self, queue: Index<Q>) -> impl Iterator<Item = (&Record, &R)> + '_ {
        let list = queue.read(&self.queues);
        let mut at = list.head;
        (0..list.length).filter_map(move |_| {
            let here = at;
            at = here.read(&self.links);
            match here.entry(&self.slots) {
                Slot::Frame(record, receipt) => Some((record, receipt)),
                // EXCLUDED: a slot of a list holds a frame (`fill` links
                // only the slot it filled; `settle` and `withdraw` unlink
                // a slot before they free it).
                Slot::Free => None,
            }
        })
    }

    /// The records of `queue`'s frames, oldest first.
    pub fn records(&self, queue: Index<Q>) -> impl Iterator<Item = Record> + '_ {
        self.frames(queue).map(|(record, _)| *record)
    }

    /// Unlink the slot `at` of `queue`, whose list slot before is `before`
    /// and after is `next`.
    fn unlink(
        &mut self,
        queue: Index<Q>,
        before: Option<Index<CAP>>,
        at: Index<CAP>,
        next: Index<CAP>,
    ) {
        let list = queue.slot(&mut self.queues);
        match before {
            None => list.head = next,
            Some(before) => {
                *before.slot(&mut self.links) = next;
                if list.tail == at {
                    list.tail = before;
                }
            }
        }
        list.length = list.length.saturating_sub(1);
    }
}

/// Send the oldest frame of `queue` as a single on the free queue.
pub fn publish_single<P, R, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &Book<R, CAP, Q>,
    queue: Index<Q>,
) -> Published
where
    P: QueuePort<Index<Q>>,
    for<'p> P::Free<'p>: FreeQueue<Index<Q>, Receipt = R>,
{
    let AirNow::Free(free) = port.queue() else {
        return Published::Busy;
    };
    match book.frames(queue).next() {
        Some((_, first)) => {
            free.send_single(queue, first);
            Published::Sent
        }
        None => Published::Nothing,
    }
}

/// Send the oldest frames of `queue` that `decide` lets join, in their
/// order, as one aggregate on the free queue.
pub fn publish_aggregate<P, R, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &Book<R, CAP, Q>,
    queue: Index<Q>,
    mut decide: impl FnMut(&Record) -> Joins,
) -> Published
where
    P: QueuePort<Index<Q>>,
    for<'p> P::Free<'p>: FreeQueue<Index<Q>, Receipt = R>,
{
    let AirNow::Free(free) = port.queue() else {
        return Published::Busy;
    };
    let mut joining = book
        .frames(queue)
        .take_while(|(record, _)| decide(record) == Joins::Yes)
        .map(|(_, receipt)| receipt);
    match joining.next() {
        Some(first) => {
            free.send_aggregate(queue, first, joining);
            Published::Sent
        }
        None => Published::Nothing,
    }
}

/// A turn of the end of the chain out: when it ended, the device's count of
/// frames from the head of its logical queue are gone over in order; each
/// `delivered` says the peer acknowledged leaves its slot, its buffer
/// released `home`; each other is marked Retry where it lies, at its
/// queue's front.
///
/// # Errors
///
/// [`NotSettled`]: no chain was out, or it is not free yet.
pub fn settle<P, R, H, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &mut Book<R, CAP, Q>,
    mut delivered: impl FnMut(&Record) -> bool,
    mut home: impl FnMut(Record, H),
) -> Result<(), NotSettled>
where
    P: QueuePort<Index<Q>>,
    for<'p> P::Free<'p>: FreeQueue<Index<Q>, Receipt = R, Handle = H>,
{
    let ended = match port.queue() {
        AirNow::Free(_) => return Err(NotSettled::Free),
        AirNow::OnAir(on_air) => match on_air.ended() {
            Ok(ended) => ended,
            Err(_) => return Err(NotSettled::OnAir),
        },
        AirNow::Ended(ended) => ended,
    };
    let Ok(Settled {
        mut free,
        count,
        queue,
    }) = ended.settle()
    else {
        return Err(NotSettled::Held);
    };
    let list = queue.read(&book.queues);
    let mut before = None;
    let mut at = list.head;
    for _ in 0..count.min(list.length) {
        let next = at.read(&book.links);
        match core::mem::replace(at.slot(&mut book.slots), Slot::Free) {
            Slot::Frame(record, receipt) if delivered(&record) => {
                book.unlink(queue, before, at, next);
                home(record, free.release(receipt));
            }
            Slot::Frame(record, receipt) => {
                free.mark_retry(&receipt);
                *at.slot(&mut book.slots) = Slot::Frame(record, receipt);
                before = Some(at);
            }
            // EXCLUDED: a slot of a list holds a frame, as in `frames`.
            Slot::Free => before = Some(at),
        }
        at = next;
    }
    Ok(())
}

/// Withdraw the oldest frame of `queue` that `chosen` names, through the
/// free queue.
pub fn withdraw<P, R, H, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &mut Book<R, CAP, Q>,
    queue: Index<Q>,
    mut chosen: impl FnMut(&Record) -> bool,
) -> Withdrawn<H>
where
    P: QueuePort<Index<Q>>,
    for<'p> P::Free<'p>: FreeQueue<Index<Q>, Receipt = R, Handle = H>,
{
    let AirNow::Free(mut free) = port.queue() else {
        return Withdrawn::Busy;
    };
    let list = queue.read(&book.queues);
    let mut before = None;
    let mut at = list.head;
    for _ in 0..list.length {
        let next = at.read(&book.links);
        match core::mem::replace(at.slot(&mut book.slots), Slot::Free) {
            Slot::Frame(record, receipt) if chosen(&record) => {
                book.unlink(queue, before, at, next);
                return Withdrawn::Taken(record, free.release(receipt));
            }
            other => *at.slot(&mut book.slots) = other,
        }
        before = Some(at);
        at = next;
    }
    Withdrawn::None
}
