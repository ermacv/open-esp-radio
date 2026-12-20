//! The book over a model of the device: the engine's side reaches it only
//! through `TxPort`.

use super::*;
use std::collections::VecDeque;
use std::vec::Vec;

const BYTES: usize = 8;
const Q: usize = 2;
const A: Index<Q> = Index::constant::<0>();
const B: Index<Q> = Index::constant::<1>();

/// The engine's record: its MSDU.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Rec {
    msdu: u16,
}

/// What the device keeps of a buffer in the model: the bytes, the Retry
/// bit and how many times the frame went since it was laid.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Buffer {
    bytes: [u8; BYTES],
    length: usize,
    retry: bool,
    sends: u8,
}

/// What went on the air: each frame's MSDU (its first two bytes) and
/// Retry bit.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Sent {
    Single((u16, bool)),
    Aggregate(Vec<(u16, bool)>),
}

/// A chain out: its count, its logical queue and its buffers as they were
/// sent.
struct Chain<const N: usize> {
    count: usize,
    queue: Index<Q>,
    frames: Vec<(Index<N>, Buffer)>,
}

enum ModelAir<const N: usize> {
    Free,
    OnAir(Chain<N>),
    Ended(Chain<N>),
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

struct Model<const N: usize, const H: usize> {
    buffers: [Buffer; N],
    airs: [ModelAir<N>; H],
    sent: Vec<(Index<H>, Sent)>,
    ending: Ending,
    detach: Detach,
}

impl<const N: usize, const H: usize> Model<N, H> {
    fn new() -> Self {
        Self {
            buffers: [Buffer::default(); N],
            airs: core::array::from_fn(|_| ModelAir::Free),
            sent: Vec::new(),
            ending: Ending::Now,
            detach: Detach::Lets,
        }
    }

    /// Whether any hardware queue's chain holds `buffer`.
    fn out(&self, buffer: Index<N>) -> bool {
        self.airs.iter().any(|air| match air {
            ModelAir::Free => false,
            ModelAir::OnAir(chain) | ModelAir::Ended(chain) => {
                chain.frames.iter().any(|(at, _)| *at == buffer)
            }
        })
    }

    /// A frame going on the air: Retry set exactly when it went before.
    fn going(&mut self, buffer: Index<N>) -> (Index<N>, Buffer) {
        assert!(!self.out(buffer), "a frame is in one chain at a time");
        let it = buffer.slot(&mut self.buffers);
        assert_eq!(it.retry, it.sends > 0, "Retry only on a frame sent again");
        it.sends = it.sends.saturating_add(1);
        (buffer, *it)
    }

    fn msdu(buffer: &Buffer) -> u16 {
        u16::from_le_bytes([buffer.bytes[0], buffer.bytes[1]])
    }

    /// The chain's buffers unchanged since the send.
    fn unchanged(&self, chain: &Chain<N>) {
        for (at, sent) in &chain.frames {
            assert_eq!(at.read(&self.buffers), *sent, "no byte changes on the air");
        }
    }
}

struct Free<'d, const N: usize, const H: usize>(&'d mut Model<N, H>, Index<H>);
struct OnAirView<'d, const N: usize, const H: usize>(&'d mut Model<N, H>, Index<H>);
struct EndedView<'d, const N: usize, const H: usize>(&'d mut Model<N, H>, Index<H>);

impl<const N: usize, const H: usize> Device<N, BYTES, H, Q> for Model<N, H> {
    type Free<'d> = Free<'d, N, H>;
    type OnAir<'d> = OnAirView<'d, N, H>;
    type Ended<'d> = EndedView<'d, N, H>;

    fn air(
        &mut self,
        hardware: Index<H>,
    ) -> AirNow<Free<'_, N, H>, OnAirView<'_, N, H>, EndedView<'_, N, H>> {
        match hardware.entry(&self.airs) {
            ModelAir::Free => AirNow::Free(Free(self, hardware)),
            ModelAir::OnAir(_) => AirNow::OnAir(OnAirView(self, hardware)),
            ModelAir::Ended(_) => AirNow::Ended(EndedView(self, hardware)),
        }
    }

    fn lay(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8]) -> Length<BYTES>) {
        assert!(!self.out(buffer), "a laid buffer is in no chain");
        let it = buffer.slot(&mut self.buffers);
        *it = Buffer::default();
        it.length = write(&mut it.bytes).get();
    }
}

impl<'d, const N: usize, const H: usize> super::Free<N, Q> for Free<'d, N, H> {
    type OnAir = OnAirView<'d, N, H>;

    fn mark_retry(&mut self, buffer: Index<N>) {
        assert!(
            !self.0.out(buffer),
            "a waiting frame is written in no chain"
        );
        buffer.slot(&mut self.0.buffers).retry = true;
    }

    fn send_single(self, queue: Index<Q>, first: Index<N>) -> OnAirView<'d, N, H> {
        let going = self.0.going(first);
        let msdu = Model::<N, H>::msdu(&going.1);
        self.0
            .sent
            .push((self.1, Sent::Single((msdu, going.1.retry))));
        *self.1.slot(&mut self.0.airs) = ModelAir::OnAir(Chain {
            count: 1,
            queue,
            frames: std::vec![going],
        });
        OnAirView(self.0, self.1)
    }

    fn send_aggregate(
        self,
        queue: Index<Q>,
        first: Index<N>,
        rest: impl Iterator<Item = Index<N>>,
    ) -> OnAirView<'d, N, H> {
        let mut frames = std::vec![self.0.going(first)];
        for at in rest {
            let going = self.0.going(at);
            frames.push(going);
        }
        self.0.sent.push((
            self.1,
            Sent::Aggregate(
                frames
                    .iter()
                    .map(|(_, b)| (Model::<N, H>::msdu(b), b.retry))
                    .collect(),
            ),
        ));
        *self.1.slot(&mut self.0.airs) = ModelAir::OnAir(Chain {
            count: frames.len(),
            queue,
            frames,
        });
        OnAirView(self.0, self.1)
    }
}

impl<'d, const N: usize, const H: usize> OnAir for OnAirView<'d, N, H> {
    type Ended = EndedView<'d, N, H>;

    fn ended(self) -> Result<EndedView<'d, N, H>, Self> {
        if self.0.ending == Ending::Later {
            return Err(self);
        }
        match core::mem::replace(self.1.slot(&mut self.0.airs), ModelAir::Free) {
            ModelAir::OnAir(chain) => {
                self.0.unchanged(&chain);
                *self.1.slot(&mut self.0.airs) = ModelAir::Ended(chain);
                Ok(EndedView(self.0, self.1))
            }
            other => {
                *self.1.slot(&mut self.0.airs) = other;
                Err(self)
            }
        }
    }
}

impl<'d, const N: usize, const H: usize> Ended<Q> for EndedView<'d, N, H> {
    type Free = Free<'d, N, H>;

    fn settle(self) -> Result<Settled<Free<'d, N, H>, Q>, Self> {
        if self.0.detach == Detach::Holds {
            return Err(self);
        }
        match core::mem::replace(self.1.slot(&mut self.0.airs), ModelAir::Free) {
            ModelAir::Ended(chain) => {
                self.0.unchanged(&chain);
                Ok(Settled {
                    free: Free(self.0, self.1),
                    count: chain.count,
                    queue: chain.queue,
                })
            }
            other => {
                *self.1.slot(&mut self.0.airs) = other;
                Err(self)
            }
        }
    }
}

/// The engine's producer: the MSDU in the first two bytes.
fn frame(msdu: u16) -> impl FnOnce(&mut [u8]) -> Length<BYTES> {
    move |bytes: &mut [u8]| {
        for (to, from) in bytes.iter_mut().zip(msdu.to_le_bytes()) {
            *to = from;
        }
        Length::constant::<2>()
    }
}

/// The engine's next MSDU a queue, and its lays.
struct Engine {
    next: [u16; Q],
}

impl Engine {
    fn lay<P: TxPort<Index<Q>, Rec, BYTES>>(
        &mut self,
        port: &mut P,
        queue: Index<Q>,
    ) -> Option<u16> {
        let msdu = queue.read(&self.next);
        port.lay(queue, Rec { msdu }, frame(msdu)).ok()?;
        *queue.slot(&mut self.next) = msdu + 1;
        Some(msdu)
    }
}

fn records<const N: usize, const H: usize>(book: &Book<Rec, N, Q, H>, queue: Index<Q>) -> Vec<u16> {
    book.records(queue).map(|r| r.msdu).collect()
}

fn settle_with<P: TxPort<Index<Q>, Rec, BYTES>>(
    port: &mut P,
    queue: Index<Q>,
    delivered: impl Fn(u16) -> bool,
) -> Result<Vec<u16>, NotSettled> {
    let mut done = Vec::new();
    port.settle(queue, |r| delivered(r.msdu), |r| done.push(r.msdu))?;
    Ok(done)
}

/// Every buffer in exactly one list.
fn each_in_one_list<const N: usize, const H: usize>(book: &Book<Rec, N, Q, H>) -> [usize; Q] {
    let (queues, free) = book.lists();
    let mut seen = [0_u8; N];
    let mut lengths = [0; Q];
    for (q, list) in queues.into_iter().enumerate() {
        for at in list {
            *at.slot(&mut seen) += 1;
            lengths[q] += 1;
        }
    }
    for at in free {
        *at.slot(&mut seen) += 1;
    }
    assert_eq!(seen, [1; N], "every buffer is in exactly one list");
    lengths
}

#[test]
fn a_lay_takes_a_free_buffer_and_answers_no_buffer_when_none_is_free() {
    let mut book = Book::<Rec, 3, Q, 1>::new([Index::FIRST; Q]);
    let mut model = Model::<3, 1>::new();
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    let mut engine = Engine { next: [0; Q] };
    for queue in [A, B, A] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        port.lay(B, Rec { msdu: 9 }, |_| panic!("not called")),
        Err(NoBuffer)
    );
    assert_eq!(records(&book, A), [0, 1]);
    assert_eq!(records(&book, B), [0]);
    each_in_one_list(&book);
}

#[test]
fn kept_frames_stay_in_front_in_the_order_they_went_with_their_retry_set() {
    let mut book = Book::<Rec, 6, Q, 1>::new([Index::FIRST; Q]);
    let mut model = Model::<6, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for _ in 0..5 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    let published = port.publish(A, Ppdu::Aggregate, |r| {
        if r.msdu < 4 { Joins::Yes } else { Joins::No }
    });
    assert_eq!(published, Published::Sent);
    assert_eq!(engine.lay(&mut port, A), Some(5));
    assert_eq!(settle_with(&mut port, A, |m| m == 1), Ok(std::vec![1]));
    assert_eq!(
        port.publish(A, Ppdu::Aggregate, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(
        model.sent.last().map(|(_, s)| s.clone()),
        Some(Sent::Aggregate(std::vec![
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
    const N: usize = 6;
    let mut book = Book::<Rec, N, Q, 1>::new([Index::FIRST; Q]);
    let mut model = Model::<N, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    // Queue A: two frames, the first sent and kept; A is never sent again.
    assert_eq!(engine.lay(&mut port, A), Some(0));
    assert_eq!(engine.lay(&mut port, A), Some(1));
    assert_eq!(
        port.publish(A, Ppdu::Single, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(settle_with(&mut port, A, |_| false), Ok(Vec::new()));
    // Queue B: every other buffer, laid, published and settled, more rounds
    // than there are buffers.
    let mut delivered = Vec::new();
    for _ in 0..3 * N {
        while engine.lay(&mut port, B).is_some() {}
        assert_eq!(
            port.publish(B, Ppdu::Aggregate, |_| Joins::Yes),
            Published::Sent
        );
        delivered.extend(settle_with(&mut port, B, |_| true).unwrap());
    }
    assert_eq!(delivered, (0..(3 * N * (N - 2)) as u16).collect::<Vec<_>>());
    assert_eq!(records(&book, A), [0, 1]);
    assert!(records(&book, B).is_empty());
    each_in_one_list(&book);
}

#[test]
fn a_chain_out_refuses_a_send_a_withdrawal_and_its_settlement_until_it_is_free() {
    let mut book = Book::<Rec, 6, Q, 1>::new([Index::FIRST; Q]);
    let mut model = Model::<6, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for _ in 0..3 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(settle_with(&mut port, A, |_| true), Err(NotSettled::Free));
    assert_eq!(
        port.publish(A, Ppdu::Aggregate, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(
        port.publish(B, Ppdu::Single, |_| Joins::Yes),
        Published::Busy
    );
    assert_eq!(port.withdraw(A, |r| r.msdu == 2), Withdrawn::Busy);
    port.device.ending = Ending::Later;
    assert_eq!(settle_with(&mut port, A, |_| true), Err(NotSettled::OnAir));
    port.device.ending = Ending::Now;
    port.device.detach = Detach::Holds;
    assert_eq!(settle_with(&mut port, A, |_| true), Err(NotSettled::Held));
    port.device.detach = Detach::Lets;
    // The settlement of A's hardware queue, asked through B, which shares
    // it: the chain's own queue answers.
    assert_eq!(settle_with(&mut port, B, |_| true), Ok(std::vec![0, 1, 2]));
    assert!(records(&book, A).is_empty());
}

#[test]
fn a_withdrawal_takes_a_waiting_frame_and_keeps_the_tail() {
    let mut book = Book::<Rec, 6, Q, 1>::new([Index::FIRST; Q]);
    let mut model = Model::<6, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for _ in 0..5 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(
        port.withdraw(A, |r| r.msdu == 4),
        Withdrawn::Taken(Rec { msdu: 4 })
    );
    assert_eq!(port.withdraw(A, |r| r.msdu == 9), Withdrawn::None);
    assert_eq!(engine.lay(&mut port, A), Some(5));
    assert_eq!(records(&book, A), [0, 1, 2, 3, 5]);
    each_in_one_list(&book);
}

#[test]
fn two_logical_queues_of_two_hardware_queues_have_chains_out_at_once() {
    const H: usize = 4;
    let one: Index<H> = Index::constant::<1>();
    let three: Index<H> = Index::constant::<3>();
    let mut book = Book::<Rec, 8, Q, H>::new([one, three]);
    let mut model = Model::<8, H>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for queue in [A, B, A, B, A, B] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        port.publish(A, Ppdu::Aggregate, |_| Joins::Yes),
        Published::Sent
    );
    assert_eq!(
        port.publish(B, Ppdu::Aggregate, |r| {
            if r.msdu < 2 { Joins::Yes } else { Joins::No }
        }),
        Published::Sent
    );
    // Both chains are out; a lay goes on while they are, a publication and
    // a withdrawal of either queue wait.
    assert!(matches!(port.device.airs[1], ModelAir::OnAir(_)));
    assert!(matches!(port.device.airs[3], ModelAir::OnAir(_)));
    assert_eq!(engine.lay(&mut port, B), Some(3));
    assert_eq!(port.withdraw(B, |r| r.msdu == 3), Withdrawn::Busy);
    // A's chain kept whole: its Retry is written while B's chain is still
    // out, through A's hardware queue's free view.
    assert_eq!(settle_with(&mut port, A, |_| false), Ok(Vec::new()));
    assert!(matches!(port.device.airs[3], ModelAir::OnAir(_)));
    assert_eq!(settle_with(&mut port, B, |m| m == 0), Ok(std::vec![0]));
    assert_eq!(
        port.withdraw(B, |r| r.msdu == 3),
        Withdrawn::Taken(Rec { msdu: 3 })
    );
    assert_eq!(records(&book, A), [0, 1, 2]);
    assert_eq!(records(&book, B), [1, 2]);
    assert_eq!(
        model.sent,
        [
            (
                one,
                Sent::Aggregate(std::vec![(0, false), (1, false), (2, false)])
            ),
            (three, Sent::Aggregate(std::vec![(0, false), (1, false)])),
        ]
    );
    each_in_one_list(&book);
}

/// One operation of the enumeration.
#[derive(Clone, Copy, Debug)]
enum Step {
    Lay(Index<Q>),
    Single(Index<Q>),
    Aggregate(Index<Q>),
    SettleDelivered,
    SettleKept,
    SettleFirstKept,
    Withdraw(Index<Q>),
    HoldDetach,
}

const STEPS: [Step; 12] = [
    Step::Lay(A),
    Step::Lay(B),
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

const E: usize = 4;

/// The enumeration's world: the book and its device, and what the frames
/// should be, kept apart from the book.
struct World {
    book: Book<Rec, E, Q, 1>,
    model: Model<E, 1>,
    engine: Engine,
    expected: [VecDeque<u16>; Q],
    out: Option<(Index<Q>, usize)>,
    left: [Vec<u16>; Q],
}

impl World {
    fn new() -> Self {
        Self {
            book: Book::new([Index::FIRST; Q]),
            model: Model::new(),
            engine: Engine { next: [0; Q] },
            expected: [VecDeque::new(), VecDeque::new()],
            out: None,
            left: [Vec::new(), Vec::new()],
        }
    }

    fn port(&mut self) -> Port<'_, Rec, Model<E, 1>, E, Q, 1> {
        Port {
            book: &mut self.book,
            device: &mut self.model,
        }
    }

    fn publish(&mut self, queue: Index<Q>, ppdu: Ppdu) {
        let most = match ppdu {
            Ppdu::Single => 1,
            Ppdu::Aggregate => 3,
        };
        let mut joined = 0;
        let published = self.port().publish(queue, ppdu, |_| {
            joined += 1;
            if joined <= most {
                Joins::Yes
            } else {
                Joins::No
            }
        });
        let frames = queue.entry(&self.expected);
        match (published, self.out) {
            (Published::Busy, Some(_)) => {}
            (Published::Nothing, None) => assert!(frames.is_empty()),
            (Published::Sent, None) => {
                let count = frames.len().min(most);
                let went: Vec<u16> = match self.model.sent.last() {
                    Some((_, Sent::Single((m, _)))) => std::vec![*m],
                    Some((_, Sent::Aggregate(chain))) => chain.iter().map(|(m, _)| *m).collect(),
                    None => panic!("a send went"),
                };
                assert_eq!(went, frames.iter().take(count).copied().collect::<Vec<_>>());
                self.out = Some((queue, count));
            }
            (published, out) => panic!("{published:?} with {out:?}"),
        }
    }

    fn settle(&mut self, kept: impl Fn(usize) -> bool) {
        let held = self.model.detach == Detach::Holds;
        let Some((queue, count)) = self.out else {
            assert_eq!(
                settle_with(&mut self.port(), A, |_| true),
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
        let settled = settle_with(&mut self.port(), queue, |msdu| {
            !kept(chain.iter().position(|m| *m == msdu).expect("of the chain"))
        });
        if held {
            assert_eq!(settled, Err(NotSettled::Held));
            self.model.detach = Detach::Lets;
            return;
        }
        let done = settled.expect("the chain ended");
        let mut position = 0;
        queue.slot(&mut self.expected).retain(|_| {
            let stays = position >= count || kept(position);
            position += 1;
            stays
        });
        let expected: Vec<u16> = chain
            .iter()
            .enumerate()
            .filter(|(p, _)| !kept(*p))
            .map(|(_, m)| *m)
            .collect();
        assert_eq!(done, expected);
        queue.slot(&mut self.left).extend(done);
        self.out = None;
    }

    fn step(&mut self, step: Step) {
        match step {
            Step::Lay(queue) => {
                let mut port = Port {
                    book: &mut self.book,
                    device: &mut self.model,
                };
                if let Some(msdu) = self.engine.lay(&mut port, queue) {
                    queue.slot(&mut self.expected).push_back(msdu);
                }
            }
            Step::Single(queue) => self.publish(queue, Ppdu::Single),
            Step::Aggregate(queue) => self.publish(queue, Ppdu::Aggregate),
            Step::SettleDelivered => self.settle(|_| false),
            Step::SettleKept => self.settle(|_| true),
            Step::SettleFirstKept => self.settle(|position| position == 0),
            Step::Withdraw(queue) => {
                let taken = self.port().withdraw(queue, |r| r.msdu % 2 == 1);
                let frames = queue.slot(&mut self.expected);
                match (taken, self.out) {
                    (Withdrawn::Busy, Some(_)) => {}
                    (Withdrawn::Taken(record), None) => {
                        let at = frames
                            .iter()
                            .position(|m| m % 2 == 1)
                            .expect("an odd frame");
                        assert_eq!(frames.remove(at), Some(record.msdu));
                        queue.slot(&mut self.left).push(record.msdu);
                    }
                    (Withdrawn::None, None) => assert!(frames.iter().all(|m| m % 2 == 0)),
                    (taken, out) => panic!("{taken:?} with {out:?}"),
                }
            }
            Step::HoldDetach => self.model.detach = Detach::Holds,
        }
    }

    /// No frame lost or doubled, each queue's order kept, every buffer in
    /// exactly one list.
    fn check(&self) {
        let lengths = each_in_one_list(&self.book);
        for queue in [A, B] {
            let frames: Vec<u16> = queue.entry(&self.expected).iter().copied().collect();
            assert_eq!(records(&self.book, queue), frames);
            assert_eq!(queue.read(&lengths), frames.len());
            let mut all = frames.clone();
            all.extend(queue.entry(&self.left));
            all.sort_unstable();
            assert_eq!(all, (0..queue.read(&self.engine.next)).collect::<Vec<_>>());
        }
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

#[test]
fn a_buffer_and_a_logical_queue_cost_three_words_and_a_record() {
    use core::mem::size_of;
    // A buffer: its record and its link (one word).
    assert_eq!(size_of::<Index<32>>(), size_of::<usize>());
    // A logical queue: its list (three words) and its hardware queue (one).
    assert_eq!(size_of::<List<32>>(), 3 * size_of::<usize>());
    assert_eq!(size_of::<Index<4>>(), size_of::<usize>());
}
