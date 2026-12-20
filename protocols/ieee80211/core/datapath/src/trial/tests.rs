//! The book over a model of one transmit queue's port, which gives a
//! chain's frames back in their buffers' order, as the device does.

use super::*;
use std::collections::VecDeque;
use std::vec::Vec;

const CAP: usize = 6;
const Q: usize = 2;
type R = Record<Q>;

const A: Index<Q> = Index::constant::<0>();
const B: Index<Q> = Index::constant::<1>();

/// A frame's buffer in the model: its place, which MSDU, and whether its
/// Retry bit was set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Body<const N: usize> {
    place: Index<N>,
    msdu: u16,
    retry: bool,
}

impl<const N: usize> Placed<N> for Body<N> {
    fn place(&self) -> Index<N> {
        self.place
    }
}

/// What a send gave the port: the MSDUs and whether each was a retry.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Sent {
    Single((u16, bool)),
    Aggregate(Vec<(u16, bool)>),
}

enum ModelAir<const N: usize> {
    Free,
    OnAir(Vec<(Body<N>, R)>),
    Ended(Vec<(Body<N>, R)>),
}

/// Whether the hardware ends the chain on the next look.
#[derive(Clone, Copy)]
enum Ending {
    Now,
    Later,
}

/// Whether the hardware lets the ended chain go at a settlement.
#[derive(Clone, Copy)]
enum Detach {
    Lets,
    Holds,
}

/// The port's model.
struct Model<const N: usize> {
    air: ModelAir<N>,
    sent: Vec<Sent>,
    ending: Ending,
    detach: Detach,
}

impl<const N: usize> Model<N> {
    const fn new() -> Self {
        Self {
            air: ModelAir::Free,
            sent: Vec::new(),
            ending: Ending::Now,
            detach: Detach::Lets,
        }
    }
}

struct Access;
struct Free<'p, const N: usize>(&'p mut Model<N>);
struct OnAir<'p, const N: usize>(&'p mut Model<N>);
struct Ended<'p, const N: usize>(&'p mut Model<N>);

impl<const N: usize> OneQueuePort<R> for Model<N> {
    type Frame = Body<N>;
    type Access<'p> = Access;
    type Free<'p> = Free<'p, N>;
    type OnAir<'p> = OnAir<'p, N>;
    type Ended<'p> = Ended<'p, N>;

    fn queue(&mut self) -> (Access, AirNow<Free<'_, N>, OnAir<'_, N>, Ended<'_, N>>) {
        let air = match self.air {
            ModelAir::Free => AirNow::Free(Free(self)),
            ModelAir::OnAir(_) => AirNow::OnAir(OnAir(self)),
            ModelAir::Ended(_) => AirNow::Ended(Ended(self)),
        };
        (Access, air)
    }
}

impl<const N: usize> FrameAccess<Body<N>> for Access {
    fn mark_retry(&self, frame: &mut Body<N>) {
        frame.retry = true;
    }
}

impl<'p, const N: usize> FreeAir<R> for Free<'p, N> {
    type Frame = Body<N>;
    type OnAir = OnAir<'p, N>;

    fn send_single(self, first: (Body<N>, R)) -> OnAir<'p, N> {
        self.0
            .sent
            .push(Sent::Single((first.0.msdu, first.0.retry)));
        self.0.air = ModelAir::OnAir(std::vec![first]);
        OnAir(self.0)
    }

    fn send_aggregate(
        self,
        first: (Body<N>, R),
        rest: impl Iterator<Item = (Body<N>, R)>,
    ) -> OnAir<'p, N> {
        let mut chain = std::vec![first];
        chain.extend(rest);
        self.0.sent.push(Sent::Aggregate(
            chain.iter().map(|(b, _)| (b.msdu, b.retry)).collect(),
        ));
        self.0.air = ModelAir::OnAir(chain);
        OnAir(self.0)
    }
}

impl<'p, const N: usize> OnAirChain for OnAir<'p, N> {
    type Ended = Ended<'p, N>;

    fn ended(self) -> Result<Ended<'p, N>, Self> {
        if let Ending::Later = self.0.ending {
            return Err(self);
        }
        let ModelAir::OnAir(chain) = &mut self.0.air else {
            return Err(self);
        };
        let chain = core::mem::take(chain);
        self.0.air = ModelAir::Ended(chain);
        Ok(Ended(self.0))
    }
}

impl<'p, const N: usize> EndedChain<R> for Ended<'p, N> {
    type Frame = Body<N>;
    type Free = Free<'p, N>;

    fn settle(self, mut each: impl FnMut(Body<N>, R)) -> Result<Free<'p, N>, Self> {
        if let Detach::Holds = self.0.detach {
            return Err(self);
        }
        let ModelAir::Ended(chain) = &mut self.0.air else {
            return Err(self);
        };
        let mut chain = core::mem::take(chain);
        self.0.air = ModelAir::Free;
        // The device's order: the buffers'.
        chain.sort_by_key(|(body, _)| body.place.get());
        for (frame, record) in chain {
            each(frame, record);
        }
        Ok(Free(self.0))
    }
}

/// The buffers and the MSDUs a test fills from.
struct Feed<const N: usize> {
    free: Vec<Index<N>>,
    next: [u16; Q],
}

impl<const N: usize> Feed<N> {
    /// Every buffer free, in the order given.
    fn new(order: impl IntoIterator<Item = usize>) -> Self {
        let mut free: Vec<Index<N>> = order
            .into_iter()
            .map(|at| Index::new(at).expect("a buffer of the arena"))
            .collect();
        free.reverse();
        Self { free, next: [0; Q] }
    }

    /// The next MSDU of `queue` filled into its next free buffer, if one is
    /// free: its number.
    fn fill(&mut self, book: &mut Book<Body<N>, N, Q>, queue: Index<Q>) -> Option<u16> {
        let place = self.free.pop()?;
        let msdu = queue.read(&self.next);
        *queue.slot(&mut self.next) = msdu + 1;
        book.fill(
            queue,
            msdu,
            msdu,
            Body {
                place,
                msdu,
                retry: false,
            },
        );
        Some(msdu)
    }
}

fn waiting<const N: usize>(book: &Book<Body<N>, N, Q>, queue: Index<Q>) -> Vec<u16> {
    book.waiting(queue).map(|r| r.msdu).collect()
}

/// A settlement where `delivered` names the delivered MSDUs: the MSDUs
/// done, the buffers home.
fn settle_with<const N: usize>(
    model: &mut Model<N>,
    book: &mut Book<Body<N>, N, Q>,
    feed: &mut Feed<N>,
    out: Out<Q>,
    delivered: impl Fn(u16) -> bool,
) -> Result<Vec<u16>, NotSettled<Q>> {
    let mut done = Vec::new();
    settle(
        model,
        book,
        out,
        |r| delivered(r.msdu),
        // A settlement ends a frame only as delivered: the others count
        // as missing from `done`.
        |r, outcome| {
            if outcome == Outcome::Delivered {
                done.push(r.msdu);
            }
        },
        |frame| feed.free.push(frame.place),
    )?;
    Ok(done)
}

fn sent<const Q2: usize>(published: Published<Q2>) -> Out<Q2> {
    match published {
        Published::Sent(out) => out,
        other => panic!("nothing went: {other:?}"),
    }
}

#[test]
fn a_fill_answers_nothing_and_each_queue_keeps_its_own_order() {
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    let mut feed = Feed::new([5, 0, 3, 1, 4, 2]);
    for queue in [A, B, A, A, B, A] {
        assert!(feed.fill(&mut book, queue).is_some());
    }
    assert_eq!(waiting(&book, A), [0, 1, 2, 3]);
    assert_eq!(waiting(&book, B), [0, 1]);
    let out = sent(publish_aggregate(&mut model, &mut book, A, |_| Joins::Yes));
    assert_eq!(out.count(), 4);
    assert_eq!(waiting(&book, A), Vec::<u16>::new());
    assert_eq!(waiting(&book, B), [0, 1]);
}

#[test]
fn kept_frames_go_back_in_front_in_the_order_they_went_not_the_buffers() {
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    // MSDU 0 in buffer 4, 1 in 2, 2 in 0, 3 in 5, 4 in 1.
    let mut feed = Feed::new([4, 2, 0, 5, 1, 3]);
    for _ in 0..5 {
        assert!(feed.fill(&mut book, A).is_some());
    }
    let out = sent(publish_aggregate(&mut model, &mut book, A, |r| {
        if r.msdu < 4 { Joins::Yes } else { Joins::No }
    }));
    // A younger frame comes while the chain is on the air.
    assert_eq!(feed.fill(&mut book, A), Some(5));
    // The device gives back 2 (buffer 0), 1 (buffer 2), 0 (buffer 4), 3
    // (buffer 5); 1 is delivered.
    let done = settle_with(&mut model, &mut book, &mut feed, out, |m| m == 1).unwrap();
    assert_eq!(done, [1]);
    assert_eq!(waiting(&book, A), [0, 2, 3, 4, 5]);
    let _out = sent(publish_aggregate(&mut model, &mut book, A, |_| Joins::Yes));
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
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..CAP);
    // Queue A: two frames, the first sent and kept; A is never sent again.
    assert_eq!(feed.fill(&mut book, A), Some(0));
    assert_eq!(feed.fill(&mut book, A), Some(1));
    let out = sent(publish_single(&mut model, &mut book, A));
    let done = settle_with(&mut model, &mut book, &mut feed, out, |_| false).unwrap();
    assert!(done.is_empty());
    // Queue B: every other buffer, filled, published and settled, more
    // rounds than there are places.
    let mut delivered = Vec::new();
    for _ in 0..3 * CAP {
        while feed.fill(&mut book, B).is_some() {}
        let out = sent(publish_aggregate(&mut model, &mut book, B, |_| Joins::Yes));
        assert_eq!(out.count(), CAP - 2);
        delivered.extend(settle_with(&mut model, &mut book, &mut feed, out, |_| true).unwrap());
    }
    // Delivered in the buffers' order a round, every MSDU of B once.
    delivered.sort_unstable();
    assert_eq!(
        delivered,
        (0..(3 * CAP * (CAP - 2)) as u16).collect::<Vec<_>>()
    );
    assert_eq!(waiting(&book, A), [0, 1]);
    assert!(waiting(&book, B).is_empty());
    let out = sent(publish_aggregate(&mut model, &mut book, A, |_| Joins::Yes));
    assert_eq!(out.count(), 2);
    assert_eq!(
        model.sent.last(),
        Some(&Sent::Aggregate(std::vec![(0, true), (1, false)]))
    );
}

#[test]
fn a_chain_still_on_the_air_or_held_returns_its_out_and_takes_nothing() {
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..CAP);
    for _ in 0..3 {
        assert!(feed.fill(&mut book, A).is_some());
    }
    let out = sent(publish_aggregate(&mut model, &mut book, A, |_| Joins::Yes));
    assert_eq!(publish_single(&mut model, &mut book, B), Published::Busy);
    model.ending = Ending::Later;
    let Err(NotSettled::OnAir(out)) = settle_with(&mut model, &mut book, &mut feed, out, |_| true)
    else {
        panic!("on the air")
    };
    model.ending = Ending::Now;
    model.detach = Detach::Holds;
    let Err(NotSettled::Held(out)) = settle_with(&mut model, &mut book, &mut feed, out, |_| true)
    else {
        panic!("held")
    };
    model.detach = Detach::Lets;
    let done = settle_with(&mut model, &mut book, &mut feed, out, |_| true).unwrap();
    assert_eq!(done, [0, 1, 2]);
}

#[test]
fn an_abort_gives_its_frames_back_through_a_settlement() {
    let mut book = Book::<Body<CAP>, CAP, Q>::new();
    let mut feed = Feed::new(0..CAP);
    let mut model = Model::<CAP>::new();
    for _ in 0..3 {
        assert!(feed.fill(&mut book, A).is_some());
    }
    let out = sent(publish_aggregate(&mut model, &mut book, A, |_| Joins::Yes));
    let ModelAir::OnAir(chain) = core::mem::replace(&mut model.air, ModelAir::Free) else {
        panic!("on the air")
    };
    let mut settlement = book.settlement(out);
    for (frame, record) in chain {
        settlement.keep(frame, record);
    }
    settlement.finish();
    assert_eq!(waiting(&book, A), [0, 1, 2]);
}

#[test]
fn a_withdrawal_takes_a_waiting_frame_and_leaves_the_chain_on_the_air_in_front() {
    let mut model = Model::<CAP>::new();
    let mut book = Book::new();
    let mut feed = Feed::new(0..CAP);
    for _ in 0..5 {
        assert!(feed.fill(&mut book, A).is_some());
    }
    let out = sent(publish_aggregate(&mut model, &mut book, A, |r| {
        if r.msdu < 2 { Joins::Yes } else { Joins::No }
    }));
    let (record, frame) = book.withdraw(A, |r| r.msdu == 3).unwrap();
    assert_eq!((record.msdu, frame.msdu), (3, 3));
    assert!(book.withdraw(A, |r| r.msdu == 0).is_none());
    assert_eq!(waiting(&book, A), [2, 4]);
    let done = settle_with(&mut model, &mut book, &mut feed, out, |m| m == 1).unwrap();
    assert_eq!(done, [1]);
    assert_eq!(waiting(&book, A), [0, 2, 4]);
    let mut all = Vec::new();
    book.withdraw_all(A, |r, _| all.push(r.msdu));
    assert_eq!(all, [0, 2, 4]);
    assert!(waiting(&book, A).is_empty());
    // The tail is right after a withdrawal: a fill goes after the rest.
    assert_eq!(feed.fill(&mut book, A), Some(5));
    assert_eq!(waiting(&book, A), [5]);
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

/// The enumeration's world: the book and its port, and what the frames
/// should be, kept apart from the book.
struct World {
    model: Model<4>,
    book: Book<Body<4>, 4, Q>,
    feed: Feed<4>,
    out: Option<Out<Q>>,
    /// Each queue's waiting MSDUs, oldest first.
    expected: [VecDeque<u16>; Q],
    /// The queue and MSDUs on the air, in the order they went.
    on_air: Option<(Index<Q>, Vec<u16>)>,
    /// Every MSDU that ended, by queue.
    ended: [Vec<u16>; Q],
}

impl World {
    fn new() -> Self {
        Self {
            model: Model::new(),
            book: Book::new(),
            feed: Feed::new(0..4),
            out: None,
            expected: [VecDeque::new(), VecDeque::new()],
            on_air: None,
            ended: [Vec::new(), Vec::new()],
        }
    }

    fn publish(&mut self, queue: Index<Q>, most: usize) {
        let published = match most {
            1 => publish_single(&mut self.model, &mut self.book, queue),
            _ => {
                let mut joined = 0;
                publish_aggregate(&mut self.model, &mut self.book, queue, |_| {
                    joined += 1;
                    if joined <= most {
                        Joins::Yes
                    } else {
                        Joins::No
                    }
                })
            }
        };
        let waiting = queue.slot(&mut self.expected);
        match (published, &self.on_air) {
            (Published::Busy, Some(_)) => {}
            (Published::Nothing, None) => assert!(waiting.is_empty()),
            (Published::Sent(out), None) => {
                assert_eq!(out.queue(), queue);
                let went: Vec<u16> = waiting.drain(..out.count()).collect();
                assert_eq!(went.len(), out.count().min(most));
                self.on_air = Some((queue, went));
                self.out = Some(out);
            }
            (published, on_air) => panic!("{published:?} with {on_air:?}"),
        }
    }

    fn settle(&mut self, kept: impl Fn(usize) -> bool) {
        let Some(out) = self.out.take() else {
            return;
        };
        let Some((queue, went)) = self.on_air.take() else {
            panic!("an out without a chain")
        };
        let order: Vec<u16> = went.clone();
        let feed = &mut self.feed;
        let mut done = Vec::new();
        let settled = settle(
            &mut self.model,
            &mut self.book,
            out,
            |r| {
                let position = order.iter().position(|m| *m == r.msdu).unwrap();
                !kept(position)
            },
            |r, _| done.push(r.msdu),
            |frame| feed.free.push(frame.place),
        );
        match settled {
            Ok(()) => {
                let waiting = queue.slot(&mut self.expected);
                for (position, msdu) in went.iter().enumerate().rev() {
                    if kept(position) {
                        waiting.push_front(*msdu);
                    }
                }
                done.sort_unstable();
                queue.slot(&mut self.ended).extend(done);
            }
            Err(NotSettled::Held(out)) => {
                self.model.detach = Detach::Lets;
                self.out = Some(out);
                self.on_air = Some((queue, went));
            }
            Err(other) => panic!("{other:?}"),
        }
    }

    fn step(&mut self, step: Step) {
        match step {
            Step::Fill(queue) => {
                if let Some(msdu) = self.feed.fill(&mut self.book, queue) {
                    queue.slot(&mut self.expected).push_back(msdu);
                }
            }
            Step::Single(queue) => self.publish(queue, 1),
            Step::Aggregate(queue) => self.publish(queue, 3),
            Step::SettleDelivered => self.settle(|_| false),
            Step::SettleKept => self.settle(|_| true),
            Step::SettleFirstKept => self.settle(|position| position == 0),
            Step::Withdraw(queue) => {
                let odd = |r: &R| r.msdu % 2 == 1;
                let taken = self.book.withdraw(queue, odd);
                let waiting = queue.slot(&mut self.expected);
                let expected = waiting.iter().position(|m| m % 2 == 1);
                match (taken, expected) {
                    (Some((record, frame)), Some(at)) => {
                        assert_eq!(waiting.remove(at), Some(record.msdu));
                        assert_eq!(frame.msdu, record.msdu);
                        self.feed.free.push(frame.place);
                        queue.slot(&mut self.ended).push(record.msdu);
                    }
                    (None, None) => {}
                    (taken, expected) => panic!("{:?} against {expected:?}", taken.map(|t| t.0)),
                }
            }
            Step::HoldDetach => self.model.detach = Detach::Holds,
        }
    }

    /// No frame lost or doubled, each queue's order kept.
    fn check(&self) {
        let mut held = 0;
        for queue in [A, B] {
            let expected: Vec<u16> = queue.read_ref(&self.expected).iter().copied().collect();
            assert_eq!(waiting(&self.book, queue), expected);
            held += expected.len();
            let mut all: Vec<u16> = expected.clone();
            all.extend(queue.read_ref(&self.ended));
            if let Some((on, went)) = &self.on_air
                && *on == queue
            {
                all.extend(went);
            }
            all.sort_unstable();
            let filled = queue.read(&self.feed.next);
            assert_eq!(all, (0..filled).collect::<Vec<_>>());
        }
        let on_air = self.on_air.as_ref().map_or(0, |(_, went)| went.len());
        assert_eq!(held + on_air + self.feed.free.len(), 4);
    }
}

trait ReadRef<T> {
    fn read_ref(self, table: &[T; Q]) -> &T;
}

impl<T> ReadRef<T> for Index<Q> {
    fn read_ref(self, table: &[T; Q]) -> &T {
        self.entry(table)
    }
}

/// Every order of the steps over two queues to `DEPTH`.
#[test]
fn every_order_of_operations_over_two_queues_keeps_every_frame_and_each_order() {
    const DEPTH: u32 = 6;
    let mut orders = 0_u64;
    let total = STEPS.len().pow(DEPTH);
    for number in 0..total {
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
