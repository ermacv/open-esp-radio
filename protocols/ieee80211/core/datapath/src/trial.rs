//! TRIAL (tasks/701, the forms of 41dca665 and 13585425; not for merge):
//! the engine's book of transmit frames, a list a logical queue over one
//! set of places.
//!
//! A place is a buffer's ([`Placed`]): `Free`, or the frame that waits in
//! it with its record and its buffer's handle. A frame in hand has its
//! place, so a fill, a return and a put-back answer nothing but done. A
//! logical queue is a list over the places: its head, its tail and its
//! length, and a link a place, read only within the list's length. A queue
//! costs its list and no place.
//!
//! A publication is of one queue: its frames from the head, as many as
//! join; their places become free and keep their links, and the queue
//! keeps them at its front while they are on the air. The publication
//! gives an [`Out`] that names the queue and the count; its settlement
//! takes it. A settlement puts each kept frame back in its own place;
//! then a walk of the count from the head drops the places that stayed
//! free (the frames that ended) and keeps the others in the order they
//! went, before every waiting frame. No sort and no table is made.

use oer_portable_bounded::Index;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, EndedChain, FrameAccess, FreeAir, OnAirChain, OneQueuePort, Placed,
};

#[cfg(test)]
mod tests;

/// What the engine keeps of a frame while it lives, and what goes down
/// with its buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<const Q: usize> {
    /// The logical queue the frame is in.
    pub queue: Index<Q>,
    /// The MSDU the frame carries.
    pub msdu: u16,
    /// The sequence number it goes with.
    pub sequence: u16,
}

impl<const Q: usize> Default for Record<Q> {
    /// The record of the first queue's MSDU zero: the value a device's
    /// table holds before its first send.
    fn default() -> Self {
        Self {
            queue: Index::FIRST,
            msdu: 0,
            sequence: 0,
        }
    }
}

/// A place of the book.
enum Slot<H, const Q: usize> {
    Free,
    Frame(Record<Q>, H),
}

/// A logical queue's list: its first and last places and its length. The
/// two places are read only while the length is not zero.
#[derive(Clone, Copy)]
struct List<const CAP: usize> {
    head: Index<CAP>,
    tail: Index<CAP>,
    length: usize,
}

/// The book of `CAP` places, a buffer's each, for `Q` logical queues, the
/// buffers' handles `H`.
pub struct Book<H, const CAP: usize, const Q: usize> {
    slots: [Slot<H, Q>; CAP],
    /// Each place's next in its list: read only within the list's length.
    links: [Index<CAP>; CAP],
    queues: [List<CAP>; Q],
}

/// A publication's frames on the air: their queue and their count, which
/// keep their places at the queue's front until the settlement takes this.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct Out<const Q: usize> {
    queue: Index<Q>,
    count: usize,
}

impl<const Q: usize> Out<Q> {
    /// The queue the frames are of.
    pub fn queue(&self) -> Index<Q> {
        self.queue
    }

    /// How many frames went.
    pub fn count(&self) -> usize {
        self.count
    }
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
#[derive(Debug, Eq, PartialEq)]
pub enum Published<const Q: usize> {
    /// These frames went: one as a single, or more as one aggregate.
    Sent(Out<Q>),
    /// No frame of the queue joined: nothing went.
    Nothing,
    /// A chain is on the air or ended: nothing went.
    Busy,
}

/// How a frame's life ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The peer acknowledged it.
    Delivered,
    /// The engine withdrew it before it was sent.
    Withdrawn,
}

/// Why a settlement took nothing back: the publication's [`Out`] returned.
#[derive(Debug, Eq, PartialEq)]
pub enum NotSettled<const Q: usize> {
    /// The chain is still on the air.
    OnAir(Out<Q>),
    /// The hardware held the ended chain: nothing came back.
    Held(Out<Q>),
    /// The air is free: the chain came back another way (an abort), whose
    /// frames go back through [`Book::settlement`].
    Free(Out<Q>),
}

impl<H, const CAP: usize, const Q: usize> Default for Book<H, CAP, Q> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H, const CAP: usize, const Q: usize> Book<H, CAP, Q> {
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

    /// `frame` waits at the tail of `queue`, in its own place, its record
    /// made here.
    pub fn fill(&mut self, queue: Index<Q>, msdu: u16, sequence: u16, frame: H)
    where
        H: Placed<CAP>,
    {
        let at = frame.place();
        // A frame in hand has its place free: a buffer has one handle.
        *at.slot(&mut self.slots) = Slot::Frame(
            Record {
                queue,
                msdu,
                sequence,
            },
            frame,
        );
        let list = queue.slot(&mut self.queues);
        if list.length == 0 {
            list.head = at;
        } else {
            *list.tail.slot(&mut self.links) = at;
        }
        list.tail = at;
        list.length = list.length.saturating_add(1);
    }

    /// The waiting frames of `queue`, oldest first: a step a place of its
    /// list, the places of its frames on the air passed over.
    pub fn waiting(&self, queue: Index<Q>) -> impl Iterator<Item = Record<Q>> + '_ {
        let list = queue.read(&self.queues);
        let mut at = list.head;
        (0..list.length).filter_map(move |_| {
            let here = at;
            at = here.read(&self.links);
            match here.entry(&self.slots) {
                Slot::Frame(record, _) => Some(*record),
                Slot::Free => None,
            }
        })
    }

    /// How many of the oldest waiting frames of `queue` `decide` lets
    /// join, in order, up to the first that does not.
    pub fn joining(&self, queue: Index<Q>, mut decide: impl FnMut(&Record<Q>) -> Joins) -> usize {
        self.waiting(queue)
            .take_while(|record| decide(record) == Joins::Yes)
            .count()
    }

    /// Take the `count` oldest waiting frames of `queue` from its head, in
    /// order: each place freed, its link kept, the frames staying at the
    /// queue's front while they are on the air. The walk stops at the
    /// first place that holds no frame.
    fn take_front(&mut self, queue: Index<Q>, count: usize) -> TakeFront<'_, H, CAP, Q> {
        let list = queue.read(&self.queues);
        TakeFront {
            book: self,
            at: list.head,
            left: count.min(list.length),
            taken: 0,
        }
    }

    /// A settlement of `out`'s frames: each kept frame given back in its
    /// own place by [`Settlement::keep`], then [`Settlement::finish`].
    pub fn settlement(&mut self, out: Out<Q>) -> Settlement<'_, H, CAP, Q> {
        Settlement { book: self, out }
    }

    /// Withdraw the oldest waiting frame of `queue` that `chosen` names:
    /// the walk from the head, a step a place, up to it.
    pub fn withdraw(
        &mut self,
        queue: Index<Q>,
        mut chosen: impl FnMut(&Record<Q>) -> bool,
    ) -> Option<(Record<Q>, H)> {
        let list = queue.read(&self.queues);
        let mut before: Option<Index<CAP>> = None;
        let mut at = list.head;
        for _ in 0..list.length {
            let next = at.read(&self.links);
            match core::mem::replace(at.slot(&mut self.slots), Slot::Free) {
                Slot::Frame(record, frame) if chosen(&record) => {
                    self.unlink(queue, before, at, next);
                    return Some((record, frame));
                }
                other => *at.slot(&mut self.slots) = other,
            }
            before = Some(at);
            at = next;
        }
        None
    }

    /// Withdraw every waiting frame of `queue` to `each`, oldest first; its
    /// frames on the air keep their places at its front.
    pub fn withdraw_all(&mut self, queue: Index<Q>, mut each: impl FnMut(Record<Q>, H)) {
        let list = queue.read(&self.queues);
        let mut kept = None;
        let mut at = list.head;
        for _ in 0..list.length {
            let next = at.read(&self.links);
            match core::mem::replace(at.slot(&mut self.slots), Slot::Free) {
                Slot::Frame(record, frame) => each(record, frame),
                Slot::Free => kept = Some(Run::after(kept, &mut self.links, at)),
            }
            at = next;
        }
        *queue.slot(&mut self.queues) = match kept {
            Some(run) => List {
                head: run.first,
                tail: run.last,
                length: run.length,
            },
            None => List { length: 0, ..list },
        };
    }

    /// Unlink `at`, whose list place before is `before` and after is
    /// `next`, from `queue`.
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

/// The places a walk keeps, in order: the list they make.
#[derive(Clone, Copy)]
struct Run<const CAP: usize> {
    first: Index<CAP>,
    last: Index<CAP>,
    length: usize,
}

impl<const CAP: usize> Run<CAP> {
    /// `at` kept after the places of `run`, if any.
    fn after(run: Option<Self>, links: &mut [Index<CAP>; CAP], at: Index<CAP>) -> Self {
        match run {
            None => Self {
                first: at,
                last: at,
                length: 1,
            },
            Some(run) => {
                *run.last.slot(links) = at;
                Self {
                    first: run.first,
                    last: at,
                    length: run.length.saturating_add(1),
                }
            }
        }
    }
}

/// The oldest waiting frames of a queue, taken in order.
struct TakeFront<'b, H, const CAP: usize, const Q: usize> {
    book: &'b mut Book<H, CAP, Q>,
    at: Index<CAP>,
    left: usize,
    taken: usize,
}

impl<H, const CAP: usize, const Q: usize> Iterator for TakeFront<'_, H, CAP, Q> {
    type Item = (H, Record<Q>);

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        let here = self.at;
        match core::mem::replace(here.slot(&mut self.book.slots), Slot::Free) {
            Slot::Frame(record, frame) => {
                self.at = here.read(&self.book.links);
                self.taken = self.taken.saturating_add(1);
                Some((frame, record))
            }
            Slot::Free => {
                self.left = 0;
                None
            }
        }
    }
}

/// A settlement of a publication's frames: the kept ones back in their own
/// places, then the walk that relinks the queue's front.
#[must_use]
pub struct Settlement<'b, H, const CAP: usize, const Q: usize> {
    book: &'b mut Book<H, CAP, Q>,
    out: Out<Q>,
}

impl<H: Placed<CAP>, const CAP: usize, const Q: usize> Settlement<'_, H, CAP, Q> {
    /// A frame of the chain kept for another send: back in its own place,
    /// which its link still holds at the queue's front.
    pub fn keep(&mut self, frame: H, record: Record<Q>) {
        let at = frame.place();
        *at.slot(&mut self.book.slots) = Slot::Frame(record, frame);
    }

    /// The queue's front relinked: of the `count` places from its head,
    /// those that stayed free (their frames ended) leave the list, the
    /// others stay in the order they went, before every waiting frame. A
    /// step a frame of the chain.
    pub fn finish(self) {
        let Self { book, out } = self;
        let list = out.queue.read(&book.queues);
        let mut kept = None;
        let mut at = list.head;
        for _ in 0..out.count {
            let next = at.read(&book.links);
            if let Slot::Frame(..) = at.entry(&book.slots) {
                kept = Some(Run::after(kept, &mut book.links, at));
            }
            at = next;
        }
        // `at` is the first place after the chain, read only if the list
        // goes on past it.
        let rest = list.length.saturating_sub(out.count);
        let relinked = match kept {
            Some(run) => {
                *run.last.slot(&mut book.links) = at;
                List {
                    head: run.first,
                    tail: if rest == 0 { run.last } else { list.tail },
                    length: run.length.saturating_add(rest),
                }
            }
            None => List {
                head: at,
                tail: list.tail,
                length: rest,
            },
        };
        *out.queue.slot(&mut book.queues) = relinked;
    }
}

/// Send the oldest waiting frame of `queue` as a single on the free air.
pub fn publish_single<P, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP, Q>,
    queue: Index<Q>,
) -> Published<Q>
where
    P: OneQueuePort<Record<Q>>,
{
    let (_access, air) = port.queue();
    let AirNow::Free(free) = air else {
        return Published::Busy;
    };
    let mut frames = book.take_front(queue, 1);
    match frames.next() {
        Some(first) => {
            free.send_single(first);
            Published::Sent(Out { queue, count: 1 })
        }
        None => Published::Nothing,
    }
}

/// Send the oldest waiting frames of `queue` that `decide` lets join, in
/// their order, as one aggregate on the free air.
pub fn publish_aggregate<P, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP, Q>,
    queue: Index<Q>,
    decide: impl FnMut(&Record<Q>) -> Joins,
) -> Published<Q>
where
    P: OneQueuePort<Record<Q>>,
{
    let (_access, air) = port.queue();
    let AirNow::Free(free) = air else {
        return Published::Busy;
    };
    let joining = book.joining(queue, decide);
    let mut frames = book.take_front(queue, joining);
    match frames.next() {
        Some(first) => {
            free.send_aggregate(first, &mut frames);
            let count = frames.taken;
            Published::Sent(Out { queue, count })
        }
        None => Published::Nothing,
    }
}

/// A turn of the end of `out`'s chain: when it ended, every frame back;
/// each `delivered` says the peer acknowledged ends with `done` and its
/// handle goes `home`; each other is readied for another send and put back
/// in its own place, at its queue's front in the order it went.
///
/// # Errors
///
/// [`NotSettled`] with `out`: the chain still on the air, held by the
/// hardware, or gone another way.
pub fn settle<P, const CAP: usize, const Q: usize>(
    port: &mut P,
    book: &mut Book<P::Frame, CAP, Q>,
    out: Out<Q>,
    mut delivered: impl FnMut(&Record<Q>) -> bool,
    mut done: impl FnMut(Record<Q>, Outcome),
    mut home: impl FnMut(P::Frame),
) -> Result<(), NotSettled<Q>>
where
    P: OneQueuePort<Record<Q>>,
    P::Frame: Placed<CAP>,
{
    let (access, air) = port.queue();
    let ended = match air {
        AirNow::Free(_) => return Err(NotSettled::Free(out)),
        AirNow::OnAir(on_air) => match on_air.ended() {
            Ok(ended) => ended,
            Err(_) => return Err(NotSettled::OnAir(out)),
        },
        AirNow::Ended(ended) => ended,
    };
    let mut settlement = book.settlement(out);
    let each = |mut frame: P::Frame, record: Record<Q>| {
        if delivered(&record) {
            done(record, Outcome::Delivered);
            home(frame);
            return;
        }
        access.mark_retry(&mut frame);
        settlement.keep(frame, record);
    };
    match ended.settle(each) {
        Ok(_) => {
            settlement.finish();
            Ok(())
        }
        Err(_) => Err(NotSettled::Held(settlement.out)),
    }
}
