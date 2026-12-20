//! The book over a model of one transmit queue's port: the frames stay in
//! their slots and the device keeps only the chain's count and logical
//! queue.

use super::*;
use oer_protocols_ieee80211_contracts_port::trial::AirOf;
use std::collections::VecDeque;
use std::vec::Vec;

const Q: usize = 2;
const A: Index<Q> = Index::constant::<0>();
const B: Index<Q> = Index::constant::<1>();

/// A lending's receipt in the model: not copyable, its buffer's place.
#[derive(Debug, Eq, PartialEq)]
struct Lent<const N: usize>(Index<N>);

impl<const N: usize> Placed<N> for Lent<N> {
    fn place(&self) -> Index<N> {
        self.0
    }
}

/// A buffer the CPU holds in the model.
#[derive(Debug, Eq, PartialEq)]
struct Held<const N: usize>(Index<N>);

/// What a buffer holds in the model: its MSDU, its Retry bit and how many
/// times it went since it was lent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Bytes {
    msdu: u16,
    retry: bool,
    sends: u8,
}

/// What a send gave the device: each frame's MSDU and Retry bit.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Sent {
    Single((u16, bool)),
    Aggregate(Vec<(u16, bool)>),
}

/// The device's air: the chain's count and logical queue, and what the
/// model keeps to check that nothing changes on the air.
enum ModelAir<const N: usize> {
    Free,
    OnAir(usize, Index<Q>, Vec<(Index<N>, Bytes)>),
    Ended(usize, Index<Q>, Vec<(Index<N>, Bytes)>),
}

#[derive(Clone, Copy, PartialEq)]
enum Ending {
    Now,
    Later,
}

#[derive(Clone, Copy, PartialEq)]
enum Detach {
    Lets,
    Holds,
}

struct Model<const N: usize> {
    buffers: [Bytes; N],
    /// Which buffers are lent: the model's check of the receipts.
    lent: [bool; N],
    air: ModelAir<N>,
    sent: Vec<Sent>,
    ending: Ending,
    detach: Detach,
}

impl<const N: usize> Model<N> {
    fn new() -> Self {
        Self {
            buffers: [Bytes::default(); N],
            lent: [false; N],
            air: ModelAir::Free,
            sent: Vec::new(),
            ending: Ending::Now,
            detach: Detach::Lets,
        }
    }

    /// A held buffer laid out with `msdu` and lent: its receipt.
    fn lend(&mut self, held: Held<N>, msdu: u16) -> Lent<N> {
        let at = held.0;
        assert!(!at.read(&self.lent), "a held buffer is not lent");
        *at.slot(&mut self.buffers) = Bytes {
            msdu,
            retry: false,
            sends: 0,
        };
        *at.slot(&mut self.lent) = true;
        Lent(at)
    }

    /// A frame of the chain going on the air: it was sent before exactly
    /// when its Retry bit is set.
    fn going(&mut self, frame: &Lent<N>) -> (Index<N>, Bytes) {
        let at = frame.0;
        assert!(at.read(&self.lent), "a sent frame's buffer is lent");
        let bytes = at.slot(&mut self.buffers);
        assert_eq!(
            bytes.retry,
            bytes.sends > 0,
            "Retry only on a frame sent again"
        );
        bytes.sends = bytes.sends.saturating_add(1);
        (at, *bytes)
    }

    /// The chain's buffers unchanged since the send.
    fn unchanged(&self, chain: &[(Index<N>, Bytes)]) {
        for (at, bytes) in chain {
            assert_eq!(at.read(&self.buffers), *bytes, "no byte changes on the air");
        }
    }
}

struct Free<'p, const N: usize>(&'p mut Model<N>);
struct OnAir<'p, const N: usize>(&'p mut Model<N>);
struct Ended<'p, const N: usize>(&'p mut Model<N>);

impl<const N: usize> QueuePort<Index<Q>> for Model<N> {
    type Free<'p> = Free<'p, N>;
    type OnAir<'p> = OnAir<'p, N>;
    type Ended<'p> = Ended<'p, N>;

    fn queue(&mut self) -> AirOf<'_, Self, Index<Q>> {
        match self.air {
            ModelAir::Free => AirNow::Free(Free(self)),
            ModelAir::OnAir(..) => AirNow::OnAir(OnAir(self)),
            ModelAir::Ended(..) => AirNow::Ended(Ended(self)),
        }
    }
}

impl<'p, const N: usize> FreeQueue<Index<Q>> for Free<'p, N> {
    type Receipt = Lent<N>;
    type Handle = Held<N>;
    type OnAir = OnAir<'p, N>;

    fn mark_retry(&mut self, frame: &Lent<N>) {
        assert!(frame.0.read(&self.0.lent));
        frame.0.slot(&mut self.0.buffers).retry = true;
    }

    fn release(&mut self, frame: Lent<N>) -> Held<N> {
        let lent = frame.0.slot(&mut self.0.lent);
        assert!(*lent, "a released buffer was lent");
        *lent = false;
        Held(frame.0)
    }

    fn send_single(self, queue: Index<Q>, first: &Lent<N>) -> OnAir<'p, N> {
        let going = self.0.going(first);
        self.0
            .sent
            .push(Sent::Single((going.1.msdu, going.1.retry)));
        self.0.air = ModelAir::OnAir(1, queue, std::vec![going]);
        OnAir(self.0)
    }

    fn send_aggregate<'f>(
        self,
        queue: Index<Q>,
        first: &'f Lent<N>,
        rest: impl Iterator<Item = &'f Lent<N>>,
    ) -> OnAir<'p, N> {
        let mut chain = std::vec![self.0.going(first)];
        for frame in rest {
            chain.push(self.0.going(frame));
        }
        self.0.sent.push(Sent::Aggregate(
            chain.iter().map(|(_, b)| (b.msdu, b.retry)).collect(),
        ));
        self.0.air = ModelAir::OnAir(chain.len(), queue, chain);
        OnAir(self.0)
    }
}

impl<'p, const N: usize> OnAirChain for OnAir<'p, N> {
    type Ended = Ended<'p, N>;

    fn ended(self) -> Result<Ended<'p, N>, Self> {
        if self.0.ending == Ending::Later {
            return Err(self);
        }
        match core::mem::replace(&mut self.0.air, ModelAir::Free) {
            ModelAir::OnAir(count, queue, chain) => {
                self.0.unchanged(&chain);
                self.0.air = ModelAir::Ended(count, queue, chain);
                Ok(Ended(self.0))
            }
            other => {
                self.0.air = other;
                Err(self)
            }
        }
    }
}

impl<'p, const N: usize> EndedChain<Index<Q>> for Ended<'p, N> {
    type Free = Free<'p, N>;

    fn settle(self) -> Result<Settled<Free<'p, N>, Index<Q>>, Self> {
        if self.0.detach == Detach::Holds {
            return Err(self);
        }
        match core::mem::replace(&mut self.0.air, ModelAir::Free) {
            ModelAir::Ended(count, queue, chain) => {
                self.0.unchanged(&chain);
                Ok(Settled {
                    free: Free(self.0),
                    count,
                    queue,
                })
            }
            other => {
                self.0.air = other;
                Err(self)
            }
        }
    }
}

/// The CPU's buffers and the next MSDU of each queue.
struct Feed<const N: usize> {
    held: Vec<Held<N>>,
    next: [u16; Q],
}

impl<const N: usize> Feed<N> {
    /// Every buffer held, taken in the order given.
    fn new(order: impl IntoIterator<Item = usize>) -> Self {
        let mut held: Vec<Held<N>> = order
            .into_iter()
            .map(|at| Held(Index::new(at).expect("a buffer of the arena")))
            .collect();
        held.reverse();
        Self { held, next: [0; Q] }
    }

    /// The next MSDU of `queue` laid out in the next held buffer, lent and
    /// filled, if a buffer is held: its number.
    fn fill(
        &mut self,
        model: &mut Model<N>,
        book: &mut Book<Lent<N>, N, Q>,
        queue: Index<Q>,
    ) -> Option<u16> {
        let held = self.held.pop()?;
        let msdu = queue.read(&self.next);
        *queue.slot(&mut self.next) = msdu + 1;
        let receipt = model.lend(held, msdu);
        book.fill(
            queue,
            Record {
                msdu,
                sequence: msdu,
            },
            receipt,
        );
        Some(msdu)
    }
}

fn records<const N: usize>(book: &Book<Lent<N>, N, Q>, queue: Index<Q>) -> Vec<u16> {
    book.records(queue).map(|r| r.msdu).collect()
}

/// A settlement where `delivered` names the delivered MSDUs: the MSDUs
/// done, their buffers back to `feed`.
fn settle_with<const N: usize>(
    model: &mut Model<N>,
    book: &mut Book<Lent<N>, N, Q>,
    feed: &mut Feed<N>,
    delivered: impl Fn(u16) -> bool,
) -> Result<Vec<u16>, NotSettled> {
    let mut done = Vec::new();
    settle(
        model,
        book,
        |r| delivered(r.msdu),
        |r, held| {
            done.push(r.msdu);
            feed.held.push(held);
        },
    )?;
    Ok(done)
}

#[test]
fn a_fill_answers_nothing_and_each_queue_keeps_its_own_order() {
    let mut model = Model::<6>::new();
    let mut book = Book::new();
    let mut feed = Feed::new([5, 0, 3, 1, 4, 2]);
    for queue in [A, B, A, A, B, A] {
        assert!(feed.fill(&mut model, &mut book, queue).is_some());
    }
    assert_eq!(records(&book, A), [0, 1, 2, 3]);
    assert_eq!(records(&book, B), [0, 1]);
}

#[test]
fn kept_frames_stay_in_front_in_the_order_they_went_with_their_retry_set() {
    let mut model = Model::<6>::new();
    let mut book = Book::new();
    // MSDU 0 in buffer 4, 1 in 2, 2 in 0, 3 in 5, 4 in 1.
    let mut feed = Feed::new([4, 2, 0, 5, 1, 3]);
    for _ in 0..5 {
        assert!(feed.fill(&mut model, &mut book, A).is_some());
    }
    let published = publish_aggregate(&mut model, &book, A, |r| {
        if r.msdu < 4 { Joins::Yes } else { Joins::No }
    });
    assert_eq!(published, Published::Sent);
    // A younger frame comes while the chain is on the air.
    assert_eq!(feed.fill(&mut model, &mut book, A), Some(5));
    let done = settle_with(&mut model, &mut book, &mut feed, |m| m == 1).unwrap();
    assert_eq!(done, [1]);
    assert_eq!(records(&book, A), [0, 2, 3, 4, 5]);
    assert_eq!(
        publish_aggregate(&mut model, &book, A, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(
        model.sent.last(),
        Some(&Sent::Aggregate(std::vec![
            (0, true),
            (2, true),
            (3, true),
            (4, false),
            (5, false)
        ]))
    );
}

#[test]
fn a_queue_that_cannot_go_holds_no_other() {
    const CAP: usize = 6;
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..CAP);
    // Queue A: two frames, the first sent and kept; A is never sent again.
    assert_eq!(feed.fill(&mut model, &mut book, A), Some(0));
    assert_eq!(feed.fill(&mut model, &mut book, A), Some(1));
    assert_eq!(publish_single(&mut model, &book, A), Published::Sent);
    assert!(
        settle_with(&mut model, &mut book, &mut feed, |_| false)
            .unwrap()
            .is_empty()
    );
    // Queue B: every other buffer, filled, published and settled, more
    // rounds than there are slots.
    let mut delivered = Vec::new();
    for _ in 0..3 * CAP {
        while feed.fill(&mut model, &mut book, B).is_some() {}
        assert_eq!(
            publish_aggregate(&mut model, &book, B, |_| Joins::Yes),
            Published::Sent
        );
        let Some(Sent::Aggregate(chain)) = model.sent.last() else {
            panic!("an aggregate went")
        };
        assert_eq!(chain.len(), CAP - 2);
        delivered.extend(settle_with(&mut model, &mut book, &mut feed, |_| true).unwrap());
    }
    assert_eq!(
        delivered,
        (0..(3 * CAP * (CAP - 2)) as u16).collect::<Vec<_>>()
    );
    assert_eq!(records(&book, A), [0, 1]);
    assert!(records(&book, B).is_empty());
    assert_eq!(
        publish_aggregate(&mut model, &book, A, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(
        model.sent.last(),
        Some(&Sent::Aggregate(std::vec![(0, true), (1, false)]))
    );
}

#[test]
fn a_chain_out_refuses_a_send_a_withdrawal_and_its_settlement_until_it_is_free() {
    let mut model = Model::<6>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..6);
    for _ in 0..3 {
        assert!(feed.fill(&mut model, &mut book, A).is_some());
    }
    assert_eq!(
        settle_with(&mut model, &mut book, &mut feed, |_| true),
        Err(NotSettled::Free)
    );
    assert_eq!(
        publish_aggregate(&mut model, &book, A, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(publish_single(&mut model, &book, B), Published::Busy);
    assert_eq!(
        withdraw(&mut model, &mut book, A, |r| r.msdu == 2),
        Withdrawn::Busy
    );
    model.ending = Ending::Later;
    assert_eq!(
        settle_with(&mut model, &mut book, &mut feed, |_| true),
        Err(NotSettled::OnAir)
    );
    model.ending = Ending::Now;
    model.detach = Detach::Holds;
    assert_eq!(
        settle_with(&mut model, &mut book, &mut feed, |_| true),
        Err(NotSettled::Held)
    );
    model.detach = Detach::Lets;
    assert_eq!(
        settle_with(&mut model, &mut book, &mut feed, |_| true),
        Ok(std::vec![0, 1, 2])
    );
    assert!(records(&book, A).is_empty());
}

#[test]
fn a_withdrawal_takes_a_waiting_frame_through_the_free_queue_and_keeps_the_tail() {
    let mut model = Model::<6>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..6);
    for _ in 0..5 {
        assert!(feed.fill(&mut model, &mut book, A).is_some());
    }
    let Withdrawn::Taken(record, held) = withdraw(&mut model, &mut book, A, |r| r.msdu == 4) else {
        panic!("taken")
    };
    assert_eq!((record.msdu, &held), (4, &Held(Index::constant::<4>())));
    assert_eq!(
        withdraw(&mut model, &mut book, A, |r| r.msdu == 9),
        Withdrawn::None
    );
    assert_eq!(records(&book, A), [0, 1, 2, 3]);
    // The tail is right after a withdrawal of the last: a fill goes after
    // the rest.
    feed.held.push(held);
    assert_eq!(feed.fill(&mut model, &mut book, A), Some(5));
    assert_eq!(records(&book, A), [0, 1, 2, 3, 5]);
}

/// One operation of the enumeration.
#[derive(Clone, Copy, Debug)]
enum Step {
    Fill(Index<Q>),
    Single(Index<Q>),
    Aggregate(Index<Q>),
    SettleDelivered,
    SettleKept,
    SettleFirstKept,
    Withdraw(Index<Q>),
    HoldDetach,
}

const STEPS: [Step; 12] = [
    Step::Fill(A),
    Step::Fill(B),
    Step::Single(A),
    Step::Single(B),
    Step::Aggregate(A),
    Step::Aggregate(B),
    Step::SettleDelivered,
    Step::SettleKept,
    Step::SettleFirstKept,
    Step::Withdraw(A),
    Step::Withdraw(B),
    Step::HoldDetach,
];

/// Four buffers in the enumeration.
const E: usize = 4;

/// The enumeration's world: the book and its port, and what the frames
/// should be, kept apart from the book.
struct World {
    model: Model<E>,
    book: Book<Lent<E>, E, Q>,
    feed: Feed<E>,
    /// Each queue's frames in the book, oldest first.
    expected: [VecDeque<u16>; Q],
    /// The queue and count of the chain out.
    out: Option<(Index<Q>, usize)>,
    /// Every MSDU that left the book, by queue.
    left: [Vec<u16>; Q],
}

impl World {
    fn new() -> Self {
        Self {
            model: Model::new(),
            book: Book::new(),
            feed: Feed::new(0..E),
            expected: [VecDeque::new(), VecDeque::new()],
            out: None,
            left: [Vec::new(), Vec::new()],
        }
    }

    fn publish(&mut self, queue: Index<Q>, most: usize) {
        let published = if most == 1 {
            publish_single(&mut self.model, &self.book, queue)
        } else {
            let mut joined = 0;
            publish_aggregate(&mut self.model, &self.book, queue, |_| {
                joined += 1;
                if joined <= most {
                    Joins::Yes
                } else {
                    Joins::No
                }
            })
        };
        let frames = queue.entry(&self.expected);
        match (published, self.out) {
            (Published::Busy, Some(_)) => {}
            (Published::Nothing, None) => assert!(frames.is_empty()),
            (Published::Sent, None) => {
                let count = frames.len().min(most);
                let went: Vec<(u16, bool)> = match self.model.sent.last() {
                    Some(Sent::Single(one)) => std::vec![*one],
                    Some(Sent::Aggregate(chain)) => chain.clone(),
                    None => panic!("a send went"),
                };
                let msdus: Vec<u16> = went.iter().map(|(m, _)| *m).collect();
                assert_eq!(
                    msdus,
                    frames.iter().take(count).copied().collect::<Vec<_>>()
                );
                self.out = Some((queue, count));
            }
            (published, out) => panic!("{published:?} with {out:?}"),
        }
    }

    fn settle(&mut self, kept: impl Fn(usize) -> bool) {
        let Some((queue, count)) = self.out else {
            assert_eq!(
                settle_with(&mut self.model, &mut self.book, &mut self.feed, |_| true),
                Err(NotSettled::Free)
            );
            return;
        };
        let chain: Vec<u16> = queue
            .entry(&self.expected)
            .iter()
            .take(count)
            .copied()
            .collect();
        let held = self.model.detach == Detach::Holds;
        let settled = settle_with(&mut self.model, &mut self.book, &mut self.feed, |msdu| {
            let position = chain.iter().position(|m| *m == msdu).expect("of the chain");
            !kept(position)
        });
        if held {
            assert_eq!(settled, Err(NotSettled::Held));
            self.model.detach = Detach::Lets;
            return;
        }
        let done = settled.expect("the chain ended");
        let frames = queue.slot(&mut self.expected);
        let mut position = 0;
        frames.retain(|_| {
            let keep = position >= count || kept(position);
            position += 1;
            keep
        });
        let expected_done: Vec<u16> = chain
            .iter()
            .enumerate()
            .filter(|(p, _)| !kept(*p))
            .map(|(_, m)| *m)
            .collect();
        assert_eq!(done, expected_done);
        queue.slot(&mut self.left).extend(done);
        self.out = None;
    }

    fn step(&mut self, step: Step) {
        match step {
            Step::Fill(queue) => {
                if let Some(msdu) = self.feed.fill(&mut self.model, &mut self.book, queue) {
                    queue.slot(&mut self.expected).push_back(msdu);
                }
            }
            Step::Single(queue) => self.publish(queue, 1),
            Step::Aggregate(queue) => self.publish(queue, 3),
            Step::SettleDelivered => self.settle(|_| false),
            Step::SettleKept => self.settle(|_| true),
            Step::SettleFirstKept => self.settle(|position| position == 0),
            Step::Withdraw(queue) => {
                let taken = withdraw(&mut self.model, &mut self.book, queue, |r| r.msdu % 2 == 1);
                let frames = queue.slot(&mut self.expected);
                match (taken, self.out) {
                    (Withdrawn::Busy, Some(_)) => {}
                    (Withdrawn::Taken(record, held), None) => {
                        let at = frames
                            .iter()
                            .position(|m| m % 2 == 1)
                            .expect("an odd frame");
                        assert_eq!(frames.remove(at), Some(record.msdu));
                        self.feed.held.push(held);
                        queue.slot(&mut self.left).push(record.msdu);
                    }
                    (Withdrawn::None, None) => assert!(frames.iter().all(|m| m % 2 == 0)),
                    (taken, out) => panic!("{taken:?} with {out:?}"),
                }
            }
            Step::HoldDetach => self.model.detach = Detach::Holds,
        }
    }

    /// No frame lost or doubled, each queue's order kept.
    fn check(&self) {
        let mut in_book = 0;
        for queue in [A, B] {
            let frames: Vec<u16> = queue.entry(&self.expected).iter().copied().collect();
            assert_eq!(records(&self.book, queue), frames);
            in_book += frames.len();
            let mut all = frames.clone();
            all.extend(queue.entry(&self.left));
            all.sort_unstable();
            assert_eq!(all, (0..queue.read(&self.feed.next)).collect::<Vec<_>>());
        }
        assert_eq!(in_book + self.feed.held.len(), E);
        let lent = self.model.lent.iter().filter(|l| **l).count();
        assert_eq!(
            lent, in_book,
            "a frame's buffer is lent from its fill to its end"
        );
    }
}

/// Every order of the steps over two queues to `DEPTH`.
#[test]
fn every_order_of_operations_over_two_queues_keeps_every_frame_and_each_order() {
    const DEPTH: u32 = 6;
    let mut orders = 0_u64;
    for number in 0..STEPS.len().pow(DEPTH) {
        let mut world = World::new();
        let mut rest = number;
        for _ in 0..DEPTH {
            world.step(STEPS[rest % STEPS.len()]);
            rest /= STEPS.len();
            world.check();
        }
        orders += 1;
    }
    std::println!("orders: {orders}");
    assert_eq!(orders, 2_985_984);
}

/// Four hardware queues over one arena, one slot a buffer: the slot holds
/// the receipt of the queue its buffer is lent to, a variant a queue.
mod four {
    use super::*;
    use core::marker::PhantomData;
    use core::mem::size_of;

    /// The hardware queues, as the HAL's markers.
    enum Hw0 {}
    enum Hw1 {}
    enum Hw2 {}
    enum Hw3 {}

    /// A receipt as `Arena::lend` would give it: the buffer's number and
    /// the queue it is lent to, by type; not copyable.
    struct Receipt<K> {
        buffer: u16,
        queue: PhantomData<fn() -> K>,
    }

    /// One slot a buffer of the arena, whichever queue the buffer is lent
    /// to.
    enum Slot4 {
        Free,
        Q0(Record, Receipt<Hw0>),
        Q1(Record, Receipt<Hw1>),
        Q2(Record, Receipt<Hw2>),
        Q3(Record, Receipt<Hw3>),
    }

    /// The receipt a hardware queue's free view takes, read from a slot of
    /// a list that queue sends from.
    trait Of<K> {
        fn of(&self) -> Option<(&Record, &Receipt<K>)>;
    }

    /// Each queue's reading: its own variant, the three others and `Free`
    /// excluded.
    macro_rules! of {
        ($($hw:ident => $variant:ident),+) => {$(
            impl Of<$hw> for Slot4 {
                fn of(&self) -> Option<(&Record, &Receipt<$hw>)> {
                    match self {
                        Self::$variant(record, receipt) => Some((record, receipt)),
                        // EXCLUDED: a list a hardware queue sends from holds
                        // frames lent to that queue, and a slot of a list is
                        // not free.
                        _ => None,
                    }
                }
            }
        )+};
    }
    of!(Hw0 => Q0, Hw1 => Q1, Hw2 => Q2, Hw3 => Q3);

    #[test]
    fn a_slot_holds_any_of_four_queues_receipts_in_eight_bytes() {
        let slot = Slot4::Q2(
            Record {
                msdu: 7,
                sequence: 7,
            },
            Receipt {
                buffer: 3,
                queue: PhantomData,
            },
        );
        assert_eq!(
            Of::<Hw2>::of(&slot).map(|(r, l)| (r.msdu, l.buffer)),
            Some((7, 3))
        );
        assert!(Of::<Hw0>::of(&slot).is_none());
        let others = [
            Slot4::Free,
            Slot4::Q0(
                Record {
                    msdu: 0,
                    sequence: 0,
                },
                Receipt {
                    buffer: 0,
                    queue: PhantomData,
                },
            ),
            Slot4::Q1(
                Record {
                    msdu: 1,
                    sequence: 1,
                },
                Receipt {
                    buffer: 1,
                    queue: PhantomData,
                },
            ),
            Slot4::Q3(
                Record {
                    msdu: 3,
                    sequence: 3,
                },
                Receipt {
                    buffer: 2,
                    queue: PhantomData,
                },
            ),
        ];
        let read: Vec<Option<u16>> = others
            .iter()
            .map(|slot| {
                Of::<Hw0>::of(slot)
                    .map(|(r, _)| r.msdu)
                    .or(Of::<Hw1>::of(slot).map(|(r, _)| r.msdu))
                    .or(Of::<Hw3>::of(slot).map(|(r, _)| r.msdu))
            })
            .collect();
        assert_eq!(read, [None, Some(0), Some(1), Some(3)]);
        // A slot: record 4, receipt 2, the variant's tag 2 (alignment 2).
        assert_eq!(size_of::<Slot4>(), 8);
        assert_eq!(size_of::<Slot<Receipt<Hw0>>>(), 8);
        // A buffer: its slot and its link (an index: the target's word).
        assert_eq!(
            size_of::<Slot4>() + size_of::<Index<32>>(),
            8 + size_of::<usize>()
        );
        // A logical queue: head, tail and length, three words.
        assert_eq!(size_of::<List<32>>(), 3 * size_of::<usize>());
    }
}
