//! The book over a model of the device: the engine's side reaches it only
//! through `TxPort`.

use super::*;
use std::collections::VecDeque;
use std::vec::Vec;

const BYTES: usize = 8;
const Q: usize = 2;
const A: Index<Q> = Index::constant::<0>();
const B: Index<Q> = Index::constant::<1>();
/// The byte of the model's Retry bit.
const RETRY: usize = 2;

/// The engine's record: its MSDU.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Rec {
    msdu: u16,
}

/// What the device keeps of a buffer in the model: the bytes and how many
/// times the frame went since it was laid. The model's Retry bit is the
/// low bit of byte [`RETRY`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Buffer {
    bytes: [u8; BYTES],
    length: usize,
    sends: u8,
}

/// What went on the air: each frame's MSDU (its first two bytes) and
/// Retry bit.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Sent {
    Single((u16, bool)),
    Aggregate(Vec<(u16, bool)>),
}

/// A chain out: the value the device carries for its owner, which it
/// cannot make or read, and its buffers as they were sent.
struct Out<const N: usize, C> {
    carried: C,
    frames: Vec<(Index<N>, Buffer)>,
}

enum ModelAir<const N: usize, C> {
    Free,
    OnAir(Out<N, C>),
    Ended(Out<N, C>),
}

/// The hardware's observation of an end in the model: which frames, by
/// their position in the chain, the peer acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Acked(u32);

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

struct Model<const N: usize, const H: usize, C> {
    buffers: [Buffer; N],
    airs: [ModelAir<N, C>; H],
    sent: Vec<(Index<H>, Sent)>,
    ending: Ending,
    detach: Detach,
    /// What the peer acknowledges of the next chain that ends.
    acked: Acked,
}

impl<const N: usize, const H: usize, C> Model<N, H, C> {
    fn new() -> Self {
        Self {
            buffers: [Buffer::default(); N],
            airs: core::array::from_fn(|_| ModelAir::Free),
            sent: Vec::new(),
            ending: Ending::Now,
            detach: Detach::Lets,
            acked: Acked(u32::MAX),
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
        assert_eq!(
            Model::<N, H, C>::retry(it),
            it.sends > 0,
            "Retry only on a frame sent again"
        );
        it.sends = it.sends.saturating_add(1);
        (buffer, *it)
    }

    fn retry(buffer: &Buffer) -> bool {
        buffer.bytes[RETRY] & 1 == 1
    }

    fn msdu(buffer: &Buffer) -> u16 {
        u16::from_le_bytes([buffer.bytes[0], buffer.bytes[1]])
    }

    /// The chain's buffers unchanged since the send.
    fn unchanged(&self, chain: &Out<N, C>) {
        for (at, sent) in &chain.frames {
            assert_eq!(at.read(&self.buffers), *sent, "no byte changes on the air");
        }
    }
}

struct Free<'d, const N: usize, const H: usize, C>(&'d mut Model<N, H, C>, Index<H>);
struct OnAirView<'d, const N: usize, const H: usize, C>(&'d mut Model<N, H, C>, Index<H>);
struct EndedView<'d, const N: usize, const H: usize, C>(&'d mut Model<N, H, C>, Index<H>);

impl<const N: usize, const H: usize, C: Copy> Device<N, BYTES, H, C> for Model<N, H, C> {
    type Observation = Acked;
    type Free<'d>
        = Free<'d, N, H, C>
    where
        C: 'd;
    type OnAir<'d>
        = OnAirView<'d, N, H, C>
    where
        C: 'd;
    type Ended<'d>
        = EndedView<'d, N, H, C>
    where
        C: 'd;

    fn air(
        &mut self,
        hardware: Index<H>,
    ) -> AirNow<Free<'_, N, H, C>, OnAirView<'_, N, H, C>, EndedView<'_, N, H, C>> {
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

impl<'d, const N: usize, const H: usize, C> super::Free<N, C> for Free<'d, N, H, C> {
    type Linked = LinkedView<'d, N, H, C>;
    type OnAir = OnAirView<'d, N, H, C>;

    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8])) {
        assert!(
            !self.0.out(buffer),
            "a waiting frame is written in no chain"
        );
        let it = buffer.slot(&mut self.0.buffers);
        let length = it.length;
        write(it.bytes.get_mut(..length).unwrap_or_default());
    }

    fn link_single(self, first: Index<N>) -> LinkedView<'d, N, H, C> {
        let going = self.0.going(first);
        LinkedView(self.0, self.1, Ppdu::Single, std::vec![going])
    }

    fn link_aggregate(
        self,
        first: Index<N>,
        rest: impl Iterator<Item = Index<N>>,
    ) -> LinkedView<'d, N, H, C> {
        let mut frames = std::vec![self.0.going(first)];
        for at in rest {
            let going = self.0.going(at);
            frames.push(going);
        }
        LinkedView(self.0, self.1, Ppdu::Aggregate, frames)
    }
}

/// A linked chain in the model: its frames as they were linked.
struct LinkedView<'d, const N: usize, const H: usize, C>(
    &'d mut Model<N, H, C>,
    Index<H>,
    Ppdu,
    Vec<(Index<N>, Buffer)>,
);

impl<'d, const N: usize, const H: usize, C> Linked<C> for LinkedView<'d, N, H, C> {
    type OnAir = OnAirView<'d, N, H, C>;

    fn start(self, chain: C) -> OnAirView<'d, N, H, C> {
        let Self(model, hardware, ppdu, frames) = self;
        let went: Vec<(u16, bool)> = frames
            .iter()
            .map(|(_, b)| (Model::<N, H, C>::msdu(b), Model::<N, H, C>::retry(b)))
            .collect();
        let sent = match (ppdu, went.as_slice()) {
            (Ppdu::Single, [one]) => Sent::Single(*one),
            (Ppdu::Single, _) => panic!("a single is one frame"),
            (Ppdu::Aggregate, _) => Sent::Aggregate(went),
        };
        model.sent.push((hardware, sent));
        *hardware.slot(&mut model.airs) = ModelAir::OnAir(Out {
            carried: chain,
            frames,
        });
        OnAirView(model, hardware)
    }
}

impl<'d, const N: usize, const H: usize, C> OnAir for OnAirView<'d, N, H, C> {
    type Ended = EndedView<'d, N, H, C>;

    fn ended(self) -> Result<EndedView<'d, N, H, C>, Self> {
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

impl<'d, const N: usize, const H: usize, C> Ended<C> for EndedView<'d, N, H, C> {
    type Free = Free<'d, N, H, C>;
    type Observation = Acked;

    fn settle(self) -> Result<Settled<Free<'d, N, H, C>, C, Acked>, Self> {
        if self.0.detach == Detach::Holds {
            return Err(self);
        }
        match core::mem::replace(self.1.slot(&mut self.0.airs), ModelAir::Free) {
            ModelAir::Ended(chain) => {
                self.0.unchanged(&chain);
                let observation = self.0.acked;
                Ok(Settled {
                    free: Free(self.0, self.1),
                    chain: chain.carried,
                    observation,
                })
            }
            other => {
                *self.1.slot(&mut self.0.airs) = other;
                Err(self)
            }
        }
    }
}

/// The device of the tests: it carries the book's chain value.
type M<const N: usize, const H: usize> = Model<N, H, Chain<Q>>;

/// The engine's producer: the MSDU in the first two bytes, then the byte
/// of the model's Retry bit, clear.
fn frame(msdu: u16) -> impl FnOnce(&mut [u8]) -> Length<BYTES> {
    move |bytes: &mut [u8]| {
        let [low, high] = msdu.to_le_bytes();
        for (to, from) in bytes.iter_mut().zip([low, high, 0]) {
            *to = from;
        }
        Length::constant::<3>()
    }
}

/// The engine's next MSDU a queue, and its lays.
struct Engine {
    next: [u16; Q],
}

impl Engine {
    fn lay<const H: usize, P: TxPort<Index<Q>, Index<H>, Rec, Acked, BYTES>>(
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

/// The engine's settlement: it decides each frame from the hardware's
/// observation, by the frame's position in the chain.
struct ByPosition {
    queue: Index<Q>,
    acked: Acked,
    position: u32,
    done: Vec<u16>,
}

impl Settlement<Rec> for ByPosition {
    fn frame(&mut self, _: &Rec) -> Delivery {
        let bit = self.acked.0.checked_shr(self.position).unwrap_or(0) & 1;
        self.position += 1;
        if bit == 1 {
            Delivery::Acknowledged
        } else {
            Delivery::Kept
        }
    }

    fn retry(&mut self, _: &Rec, mpdu: &mut [u8]) {
        if let Some(byte) = mpdu.get_mut(RETRY) {
            *byte |= 1;
        }
    }

    fn done(&mut self, record: Rec) {
        self.done.push(record.msdu);
    }
}

/// The peer acknowledges the positions of `acked`; the settlement of
/// `category` answers its chain's logical queue and the delivered MSDUs.
fn settle_with<const N: usize, const H: usize>(
    port: &mut Port<'_, Rec, M<N, H>, N, Q, H>,
    category: Index<H>,
    acked: u32,
) -> Result<(Index<Q>, Vec<u16>), NotSettled> {
    port.device.acked = Acked(acked);
    let settled = port.settle(category, |queue, acked| ByPosition {
        queue,
        acked,
        position: 0,
        done: Vec::new(),
    })?;
    Ok((settled.queue, settled.done))
}

fn records<const N: usize, const H: usize>(book: &Book<Rec, N, Q, H>, queue: Index<Q>) -> Vec<u16> {
    book.records(queue).map(|r| r.msdu).collect()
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

const ONE: Index<1> = Index::FIRST;
const ALL: u32 = u32::MAX;

#[test]
fn a_lay_takes_a_free_buffer_and_answers_no_buffer_when_none_is_free() {
    let mut book = Book::<Rec, 3, Q, 1>::new([ONE; Q]);
    let mut model = M::<3, 1>::new();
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
    let mut book = Book::<Rec, 6, Q, 1>::new([ONE; Q]);
    let mut model = M::<6, 1>::new();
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
    assert_eq!(settle_with(&mut port, ONE, 0b10), Ok((A, std::vec![1])));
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
    let mut book = Book::<Rec, N, Q, 1>::new([ONE; Q]);
    let mut model = M::<N, 1>::new();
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
    assert_eq!(settle_with(&mut port, ONE, 0), Ok((A, Vec::new())));
    // Queue B: every other buffer, laid, published and settled, more rounds
    // than there are buffers.
    let mut delivered = Vec::new();
    for _ in 0..3 * N {
        while engine.lay(&mut port, B).is_some() {}
        assert_eq!(
            port.publish(B, Ppdu::Aggregate, |_| Joins::Yes),
            Published::Sent
        );
        let (queue, done) = settle_with(&mut port, ONE, ALL).unwrap();
        assert_eq!(queue, B);
        delivered.extend(done);
    }
    assert_eq!(delivered, (0..(3 * N * (N - 2)) as u16).collect::<Vec<_>>());
    assert_eq!(records(&book, A), [0, 1]);
    assert!(records(&book, B).is_empty());
    each_in_one_list(&book);
}

#[test]
fn a_chain_out_refuses_a_send_a_withdrawal_and_its_settlement_until_it_is_free() {
    let mut book = Book::<Rec, 6, Q, 1>::new([ONE; Q]);
    let mut model = M::<6, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for _ in 0..3 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(settle_with(&mut port, ONE, ALL), Err(NotSettled::Free));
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
    assert_eq!(settle_with(&mut port, ONE, ALL), Err(NotSettled::OnAir));
    port.device.ending = Ending::Now;
    port.device.detach = Detach::Holds;
    assert_eq!(settle_with(&mut port, ONE, ALL), Err(NotSettled::Held));
    port.device.detach = Detach::Lets;
    assert_eq!(
        settle_with(&mut port, ONE, ALL),
        Ok((A, std::vec![0, 1, 2]))
    );
    assert!(records(&book, A).is_empty());
}

#[test]
fn a_settlement_of_a_shared_category_answers_the_chains_own_queue() {
    let mut book = Book::<Rec, 6, Q, 1>::new([ONE; Q]);
    let mut model = M::<6, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for queue in [A, B, B] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        port.publish(B, Ppdu::Aggregate, |_| Joins::Yes),
        Published::Sent
    );
    // A and B share the category: its settlement names B, and the engine's
    // settlement is asked of B's frames only.
    assert_eq!(settle_with(&mut port, ONE, 0b01), Ok((B, std::vec![0])));
    assert_eq!(records(&book, A), [0]);
    assert_eq!(records(&book, B), [1]);
    each_in_one_list(&book);
}

#[test]
fn a_withdrawal_takes_a_waiting_frame_and_keeps_the_tail() {
    let mut book = Book::<Rec, 6, Q, 1>::new([ONE; Q]);
    let mut model = M::<6, 1>::new();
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
    let mut model = M::<8, H>::new();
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
    assert_eq!(
        settle_with(&mut port, Index::FIRST, ALL),
        Err(NotSettled::Free)
    );
    // A's chain kept whole: its Retry is written while B's chain is still
    // out, through A's hardware queue's free view.
    assert_eq!(settle_with(&mut port, one, 0), Ok((A, Vec::new())));
    assert!(matches!(port.device.airs[3], ModelAir::OnAir(_)));
    assert_eq!(settle_with(&mut port, three, 0b01), Ok((B, std::vec![0])));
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

/// What the peer acknowledged of a chain, in the enumeration.
#[derive(Clone, Copy, Debug)]
enum Peer {
    /// Every frame.
    All,
    /// None.
    None,
    /// Every frame but the first.
    AllButFirst,
}

impl Peer {
    fn acked(self) -> u32 {
        match self {
            Peer::All => ALL,
            Peer::None => 0,
            Peer::AllButFirst => !1,
        }
    }

    fn kept(self, position: usize) -> bool {
        match self {
            Peer::All => false,
            Peer::None => true,
            Peer::AllButFirst => position == 0,
        }
    }
}

/// One operation of the enumeration; a settlement names its hardware queue.
#[derive(Clone, Copy, Debug)]
enum Step {
    Lay(Index<Q>),
    Single(Index<Q>),
    Aggregate(Index<Q>),
    Settle(usize, Peer),
    Withdraw(Index<Q>),
    HoldDetach,
}

/// The steps over one hardware queue that both logical queues share.
const STEPS_ONE: [Step; 12] = [
    Step::Lay(A),
    Step::Lay(B),
    Step::Single(A),
    Step::Single(B),
    Step::Aggregate(A),
    Step::Aggregate(B),
    Step::Settle(0, Peer::All),
    Step::Settle(0, Peer::None),
    Step::Settle(0, Peer::AllButFirst),
    Step::Withdraw(A),
    Step::Withdraw(B),
    Step::HoldDetach,
];

/// The steps over two hardware queues, a logical queue on each.
const STEPS_TWO: [Step; 15] = [
    Step::Lay(A),
    Step::Lay(B),
    Step::Single(A),
    Step::Single(B),
    Step::Aggregate(A),
    Step::Aggregate(B),
    Step::Settle(0, Peer::All),
    Step::Settle(0, Peer::None),
    Step::Settle(0, Peer::AllButFirst),
    Step::Settle(1, Peer::All),
    Step::Settle(1, Peer::None),
    Step::Settle(1, Peer::AllButFirst),
    Step::Withdraw(A),
    Step::Withdraw(B),
    Step::HoldDetach,
];

const E: usize = 4;

/// The enumeration's world: the book and its device, and what the frames
/// should be, kept apart from the book.
struct World<const H: usize> {
    book: Book<Rec, E, Q, H>,
    model: M<E, H>,
    engine: Engine,
    hardware: [Index<H>; Q],
    expected: [VecDeque<u16>; Q],
    out: [Option<(Index<Q>, usize)>; H],
    left: [Vec<u16>; Q],
}

impl<const H: usize> World<H> {
    fn new(hardware: [Index<H>; Q]) -> Self {
        Self {
            book: Book::new(hardware),
            model: Model::new(),
            engine: Engine { next: [0; Q] },
            hardware,
            expected: [VecDeque::new(), VecDeque::new()],
            out: [None; H],
            left: [Vec::new(), Vec::new()],
        }
    }

    fn port(&mut self) -> Port<'_, Rec, M<E, H>, E, Q, H> {
        Port {
            book: &mut self.book,
            device: &mut self.model,
        }
    }

    fn publish(&mut self, queue: Index<Q>, ppdu: Ppdu) {
        // The engine lets three frames join an aggregate and every frame a
        // single: a single is one frame by the book's own limit.
        let (most, lets) = match ppdu {
            Ppdu::Single => (1, usize::MAX),
            Ppdu::Aggregate => (3, 3),
        };
        let mut joined = 0;
        let published = self.port().publish(queue, ppdu, |_| {
            joined += 1;
            if joined <= lets {
                Joins::Yes
            } else {
                Joins::No
            }
        });
        let hardware = queue.read(&self.hardware);
        let frames = queue.entry(&self.expected);
        match (published, hardware.read(&self.out)) {
            (Published::Busy, Some(_)) => {}
            (Published::Nothing, None) => assert!(frames.is_empty()),
            (Published::Sent, None) => {
                let count = frames.len().min(most);
                let went: Vec<u16> = match self.model.sent.last() {
                    Some((on, Sent::Single((m, _)))) if *on == hardware => std::vec![*m],
                    Some((on, Sent::Aggregate(chain))) if *on == hardware => {
                        chain.iter().map(|(m, _)| *m).collect()
                    }
                    other => panic!("a send went on its hardware queue: {other:?}"),
                };
                assert_eq!(went, frames.iter().take(count).copied().collect::<Vec<_>>());
                *hardware.slot(&mut self.out) = Some((queue, count));
            }
            (published, out) => panic!("{published:?} with {out:?}"),
        }
    }

    fn settle(&mut self, category: Index<H>, peer: Peer) {
        let held = self.model.detach == Detach::Holds;
        let Some((queue, count)) = category.read(&self.out) else {
            assert_eq!(
                settle_with(&mut self.port(), category, peer.acked()),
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
        let settled = settle_with(&mut self.port(), category, peer.acked());
        if held {
            assert_eq!(settled, Err(NotSettled::Held));
            self.model.detach = Detach::Lets;
            return;
        }
        let (answered, done) = settled.expect("the chain ended");
        assert_eq!(answered, queue, "the settlement names the chain's queue");
        let mut position = 0;
        queue.slot(&mut self.expected).retain(|_| {
            let stays = position >= count || peer.kept(position);
            position += 1;
            stays
        });
        let expected: Vec<u16> = chain
            .iter()
            .enumerate()
            .filter(|(p, _)| !peer.kept(*p))
            .map(|(_, m)| *m)
            .collect();
        assert_eq!(done, expected);
        queue.slot(&mut self.left).extend(done);
        *category.slot(&mut self.out) = None;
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
            Step::Settle(category, peer) => self.settle(Index::residue(category), peer),
            Step::Withdraw(queue) => {
                let taken = self.port().withdraw(queue, |r| r.msdu % 2 == 1);
                let out = queue.read(&self.hardware).read(&self.out);
                let frames = queue.slot(&mut self.expected);
                match (taken, out) {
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

/// Every order of `steps` to `depth`, each from a new world.
fn every_order<const H: usize>(hardware: [Index<H>; Q], steps: &[Step], depth: u32) -> u64 {
    let mut orders = 0_u64;
    for number in 0..steps.len().pow(depth) {
        let mut world = World::new(hardware);
        let mut rest = number;
        for _ in 0..depth {
            world.step(steps[rest % steps.len()]);
            rest /= steps.len();
            world.check();
        }
        orders += 1;
    }
    orders
}

/// Every order of the steps over two logical queues on one hardware queue.
#[test]
fn every_order_of_operations_over_two_queues_keeps_every_frame_and_each_order() {
    let orders = every_order::<1>([ONE; Q], &STEPS_ONE, 6);
    std::println!("orders: {orders}");
    assert_eq!(orders, 2_985_984);
}

/// Every order of the steps over two logical queues, each on a hardware
/// queue of its own.
#[test]
fn every_order_over_two_hardware_queues_keeps_every_frame_and_each_order() {
    let orders = every_order::<2>(
        [Index::constant::<0>(), Index::constant::<1>()],
        &STEPS_TWO,
        6,
    );
    std::println!("orders: {orders}");
    assert_eq!(orders, 11_390_625);
}

#[test]
fn a_buffer_and_a_logical_queue_cost_three_words_and_a_record() {
    use core::mem::size_of;
    // A buffer: its record and its link (one word).
    assert_eq!(size_of::<Index<32>>(), size_of::<usize>());
    // A logical queue: its list (three words) and its hardware queue (one).
    assert_eq!(size_of::<List<32>>(), 3 * size_of::<usize>());
    assert_eq!(size_of::<Index<4>>(), size_of::<usize>());
    // A chain out, as the device carries it: two words.
    assert_eq!(size_of::<Chain<8>>(), 2 * size_of::<usize>());
}

/// The model's proof of a stop: every hardware queue taken down.
struct ModelStopped;

impl Stopped for ModelStopped {}

#[test]
fn the_stop_gives_every_frame_as_not_sent_in_its_queues_order_and_frees_every_buffer() {
    const N: usize = 5;
    let mut book = Book::<Rec, N, Q, 1>::new([ONE; Q]);
    let mut model = M::<N, 1>::new();
    let mut engine = Engine { next: [0; Q] };
    {
        let mut port = Port {
            book: &mut book,
            device: &mut model,
        };
        for queue in [A, B, A, A, B] {
            assert!(engine.lay(&mut port, queue).is_some());
        }
        // A chain out when the stop comes: its frames are not sent either.
        assert_eq!(
            port.publish(A, Ppdu::Aggregate, |_| Joins::Yes),
            Published::Sent
        );
    }
    model.airs = core::array::from_fn(|_| ModelAir::Free);
    let mut not_sent = Vec::new();
    book.empty(&ModelStopped, |queue, record| {
        not_sent.push((queue, record.msdu));
    });
    assert_eq!(
        not_sent,
        [(A, 0), (A, 1), (A, 2), (B, 0), (B, 1)],
        "every frame once, oldest first a queue"
    );
    assert_eq!(records(&book, A), [] as [u16; 0]);
    assert_eq!(records(&book, B), [] as [u16; 0]);
    each_in_one_list(&book);
    let mut port = Port {
        book: &mut book,
        device: &mut model,
    };
    for _ in 0..N {
        assert!(
            engine.lay(&mut port, B).is_some(),
            "every buffer free again"
        );
    }
}
