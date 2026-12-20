//! TRIAL (tasks/701, the form of 2026-12-20, "a frame is a thing in one
//! place"; not for merge): the engine's book of one transmit queue.
//!
//! A frame lies in one place at a time: the book (waiting), the port's
//! chain (on the air), and back. The book's slot is `Free` or a frame with
//! its record and its body, `Here` or `OnAir`. A slot's index is its
//! frame's age modulo the book's capacity: from `next`, the slot the next
//! frame takes, the walk over the capacity meets the frames oldest first.
//! The port keeps nothing of the engine's with a frame.

use oer_portable_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, BodyAccess, EndedChain, FrameAt, FreeAir, OnAirChain, OneQueuePort,
};

/// What the engine keeps of a frame while it lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    /// The MSDU the frame carries.
    pub msdu: u16,
    /// The sequence number it goes with.
    pub sequence: u16,
    /// Where it lies in its body.
    pub at: FrameAt,
}

/// A frame's body: here, or on the air.
enum Body<M> {
    Here(M),
    OnAir,
}

/// A slot of the book.
enum Slot<M> {
    Free,
    Frame(Record, Body<M>),
}

/// The book of `CAP` frames.
pub struct Book<M, const CAP: usize> {
    slots: [Slot<M>; CAP],
    /// The slot the next frame takes: the oldest frame's slot follows it.
    next: Index<CAP>,
}

/// What a fill did.
#[derive(Debug, Eq, PartialEq)]
pub enum Filled<M> {
    /// The frame waits in the book.
    Waits,
    /// The book holds `CAP` frames not yet settled: the body back.
    Full(M),
}

/// What a publication did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Published {
    /// These frames went as one PPDU.
    Sent(usize),
    /// No frame waited: nothing went.
    Nothing,
    /// A chain is on the air or ended: nothing went.
    Busy,
}

/// What a turn of the end found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Settled {
    /// No chain on the air.
    Idle,
    /// The chain is on the air.
    OnAir,
    /// The chain ended and every body came back.
    Ended,
    /// The hardware held the chain: nothing came back.
    Held,
}

impl<M, const CAP: usize> Book<M, CAP> {
    /// No frame.
    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| Slot::Free),
            next: Index::constant::<0>(),
        }
    }

    /// The slots oldest first.
    fn ages(&self) -> impl Iterator<Item = Index<CAP>> + use<M, CAP> {
        let next = self.next;
        Index::<CAP>::every()
            .into_iter()
            .map(move |step| next.advance(step.get()))
    }

    /// `body` waits with `record`, the youngest.
    pub fn fill(&mut self, record: Record, body: M) -> Filled<M> {
        let slot = self.next.slot(&mut self.slots);
        match slot {
            Slot::Free => {
                *slot = Slot::Frame(record, Body::Here(body));
                self.next = self.next.advance(1);
                Filled::Waits
            }
            Slot::Frame(..) => Filled::Full(body),
        }
    }

    /// The records of the frames waiting, oldest first.
    pub fn waiting(&self) -> impl Iterator<Item = Record> + '_ {
        self.ages().filter_map(|at| match at.entry(&self.slots) {
            Slot::Frame(record, Body::Here(_)) => Some(*record),
            Slot::Frame(_, Body::OnAir) | Slot::Free => None,
        })
    }

    /// The records of the frames on the air, oldest first.
    pub fn on_air(&self) -> impl Iterator<Item = Record> + '_ {
        self.ages().filter_map(|at| match at.entry(&self.slots) {
            Slot::Frame(record, Body::OnAir) => Some(*record),
            Slot::Frame(_, Body::Here(_)) | Slot::Free => None,
        })
    }

    /// The next waiting frame from `ages`, its body taken: the body's
    /// successor is `OnAir` whatever it was.
    fn take(&mut self, ages: &mut impl Iterator<Item = Index<CAP>>) -> Option<(FrameAt, M)> {
        for at in ages {
            if let Slot::Frame(record, body) = at.slot(&mut self.slots)
                && let Body::Here(body) = core::mem::replace(body, Body::OnAir)
            {
                return Some((record.at, body));
            }
        }
        None
    }
}

impl<M, const CAP: usize> Default for Book<M, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// Publish the oldest waiting frames, at most `more` after the first, as
/// one PPDU on the free air.
pub fn publish<P, const CAP: usize>(
    port: &mut P,
    book: &mut Book<P::Body, CAP>,
    more: Length<CAP>,
) -> Published
where
    P: OneQueuePort,
{
    let (_access, air) = port.queue();
    let AirNow::Free(free) = air else {
        return Published::Busy;
    };
    let mut ages = book.ages();
    let Some(first) = book.take(&mut ages) else {
        return Published::Nothing;
    };
    let mut sent = 1_usize;
    let rest = core::iter::from_fn(|| {
        let frame = book.take(&mut ages)?;
        sent = sent.saturating_add(1);
        Some(frame)
    })
    .take(more.get());
    let _on_air = free.send(first, rest);
    Published::Sent(sent)
}

/// A turn of the end: the end asked for, and an ended chain settled. Each
/// body comes back, in the chain's order, to the oldest frame on the air:
/// one `delivered` names leaves the book, its record to `done` and its
/// body to `home`; one kept is marked Retry and waits again in its slot. A
/// body for which no frame is on the air goes `home`.
pub fn settle<P, const CAP: usize>(
    port: &mut P,
    book: &mut Book<P::Body, CAP>,
    delivered: impl Fn(&Record) -> bool,
    mut done: impl FnMut(Record),
    mut home: impl FnMut(P::Body),
) -> Settled
where
    P: OneQueuePort,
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
    let mut ages = book.ages();
    let slots = &mut book.slots;
    let settled = ended.settle(|mut body| {
        for at in ages.by_ref() {
            let slot = at.slot(slots);
            match slot {
                Slot::Frame(record, frame @ Body::OnAir) => {
                    let record = *record;
                    if delivered(&record) {
                        done(record);
                        home(body);
                        *slot = Slot::Free;
                    } else {
                        access.mark_retry(&mut body);
                        *frame = Body::Here(body);
                    }
                    return;
                }
                Slot::Frame(_, Body::Here(_)) | Slot::Free => {}
            }
        }
        home(body);
    });
    match settled {
        Ok(_) => Settled::Ended,
        Err(_) => Settled::Held,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use super::{Book, Filled, Published, Record, Settled, publish, settle};
    use oer_portable_bounded::Length;
    use oer_protocols_ieee80211_contracts_port::trial::{
        AirNow, AirOf, BodyAccess, EndedChain, FrameAt, FreeAir, OnAirChain, OneQueuePort,
    };

    /// A body: the frame's bytes; byte 1 is Frame Control's flags.
    type Bytes = [u8; 4];

    /// What the model's hardware does with the chain on the air.
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Hardware {
        Sends,
        Ends,
        Sticks,
    }

    /// The model's air.
    enum Air {
        Free,
        Sending(Vec<Bytes>),
        Ended(Vec<Bytes>),
    }

    /// The device's model: the chain on the air and nothing else.
    struct Model {
        air: Air,
        hardware: Hardware,
        /// Each publication's bodies, as the hardware read them.
        ppdus: Vec<Vec<Bytes>>,
        indications: usize,
    }

    struct Access;
    struct Free<'p>(&'p mut Model);
    struct OnAir<'p>(&'p mut Model);
    struct Ended<'p>(&'p mut Model);

    impl BodyAccess<Bytes> for Access {
        fn mark_retry(&self, body: &mut Bytes) {
            body[1] |= 0x08;
        }
    }

    impl OneQueuePort for Model {
        type Body = Bytes;
        type Access<'p> = Access;
        type Free<'p> = Free<'p>;
        type OnAir<'p> = OnAir<'p>;
        type Ended<'p> = Ended<'p>;
        fn queue(&mut self) -> (Access, AirOf<'_, Self>) {
            let air = match self.air {
                Air::Free => AirNow::Free(Free(self)),
                Air::Sending(_) => AirNow::OnAir(OnAir(self)),
                Air::Ended(_) => AirNow::Ended(Ended(self)),
            };
            (Access, air)
        }
    }

    impl<'p> FreeAir for Free<'p> {
        type Body = Bytes;
        type OnAir = OnAir<'p>;
        fn send(
            self,
            first: (FrameAt, Bytes),
            rest: impl Iterator<Item = (FrameAt, Bytes)>,
        ) -> OnAir<'p> {
            let chain: Vec<Bytes> = core::iter::once(first).chain(rest).map(|f| f.1).collect();
            self.0.ppdus.push(chain.clone());
            self.0.air = Air::Sending(chain);
            OnAir(self.0)
        }
    }

    impl<'p> OnAirChain for OnAir<'p> {
        type Ended = Ended<'p>;
        fn ended(self) -> Result<Ended<'p>, Self> {
            if self.0.hardware == Hardware::Sends {
                return Err(self);
            }
            let Air::Sending(chain) = core::mem::replace(&mut self.0.air, Air::Free) else {
                return Err(self);
            };
            self.0.air = Air::Ended(chain);
            Ok(Ended(self.0))
        }
    }

    impl<'p> EndedChain for Ended<'p> {
        type Body = Bytes;
        type Free = Free<'p>;
        fn settle(self, each: impl FnMut(Bytes)) -> Result<Free<'p>, Self> {
            if self.0.hardware == Hardware::Sticks {
                self.0.indications += 1;
                return Err(self);
            }
            let Air::Ended(chain) = core::mem::replace(&mut self.0.air, Air::Free) else {
                return Err(self);
            };
            chain.into_iter().for_each(each);
            Ok(Free(self.0))
        }
    }

    fn model() -> Model {
        Model {
            air: Air::Free,
            hardware: Hardware::Sends,
            ppdus: Vec::new(),
            indications: 0,
        }
    }

    fn record(msdu: u16) -> Record {
        Record {
            msdu,
            sequence: msdu + 40,
            at: FrameAt { at: 8, length: 4 },
        }
    }

    fn body(msdu: u16) -> Bytes {
        [0x08, 0, msdu as u8, 0]
    }

    fn fill(book: &mut Book<Bytes, 4>, msdus: &[u16]) {
        for &msdu in msdus {
            assert_eq!(book.fill(record(msdu), body(msdu)), Filled::Waits);
        }
    }

    const ONE: Length<4> = Length::constant::<0>();
    const THREE: Length<4> = Length::constant::<2>();

    #[test]
    fn a_prefix_goes_and_the_rest_waits_in_its_order() {
        let mut port = model();
        let mut book = Book::<Bytes, 4>::new();
        assert_eq!(publish(&mut port, &mut book, ONE), Published::Nothing);
        fill(&mut book, &[1, 2, 3]);
        assert_eq!(publish(&mut port, &mut book, ONE), Published::Sent(1));
        assert_eq!(port.ppdus, [[body(1)].to_vec()]);
        let waiting: Vec<u16> = book.waiting().map(|r| r.msdu).collect();
        assert_eq!(waiting, [2, 3]);
        assert_eq!(publish(&mut port, &mut book, ONE), Published::Busy);
        let mut home = Vec::new();
        let mut done = Vec::new();
        port.hardware = Hardware::Ends;
        assert_eq!(
            settle(
                &mut port,
                &mut book,
                |_| true,
                |r| done.push(r),
                |b| home.push(b)
            ),
            Settled::Ended
        );
        assert_eq!(done, [record(1)]);
        assert_eq!(home, [body(1)]);
        assert_eq!(publish(&mut port, &mut book, THREE), Published::Sent(2));
        assert_eq!(port.ppdus[1], [body(2), body(3)]);
    }

    #[test]
    fn a_kept_frame_waits_again_marked_retry_before_the_younger() {
        let mut port = model();
        let mut book = Book::<Bytes, 4>::new();
        fill(&mut book, &[1, 2, 3]);
        assert_eq!(publish(&mut port, &mut book, THREE), Published::Sent(3));
        fill(&mut book, &[4]);
        port.hardware = Hardware::Ends;
        let mut home = Vec::new();
        let mut done = Vec::new();
        assert_eq!(
            settle(
                &mut port,
                &mut book,
                |r| r.msdu != 2,
                |r| done.push(r.msdu),
                |b| home.push(b)
            ),
            Settled::Ended
        );
        assert_eq!(done, [1, 3]);
        assert_eq!(home, [body(1), body(3)]);
        let waiting: Vec<u16> = book.waiting().map(|r| r.msdu).collect();
        assert_eq!(waiting, [2, 4], "the kept frame before the younger");
        assert_eq!(publish(&mut port, &mut book, THREE), Published::Sent(2));
        let mut retried = body(2);
        retried[1] |= 0x08;
        assert_eq!(
            port.ppdus[1],
            [retried, body(4)],
            "Retry on the kept one alone"
        );
    }

    #[test]
    fn a_held_chain_gives_nothing_and_its_frames_stay_on_the_air() {
        let mut port = model();
        let mut book = Book::<Bytes, 4>::new();
        fill(&mut book, &[1, 2]);
        assert_eq!(publish(&mut port, &mut book, THREE), Published::Sent(2));
        port.hardware = Hardware::Sticks;
        let mut home = Vec::new();
        assert_eq!(
            settle(&mut port, &mut book, |_| true, |_| {}, |b| home.push(b)),
            Settled::Held
        );
        assert!(home.is_empty());
        assert_eq!(port.indications, 1);
        assert_eq!(book.on_air().count(), 2);
    }

    #[test]
    fn a_full_book_gives_the_body_back() {
        let mut book = Book::<Bytes, 4>::new();
        fill(&mut book, &[1, 2, 3, 4]);
        assert_eq!(book.fill(record(5), body(5)), Filled::Full(body(5)));
    }
}
