//! The book over a model of the device: the engine's side reaches it only
//! through `TxPort`.

use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AggregateOutcome, BlockAckReport, ByCategory, GroupAt, PhyRate, SingleEnd,
    SingleResponse, Station, TxOutcome, TxQueue,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateWent, Channel, ChannelWidth, OnChannel, Protection, Single, SingleAt, SingleWent,
};
use oer_protocols_ieee80211_testing_conformance::transmit::{
    Contended, SuiteCaps as Caps, a_contention, a_lifetime,
};
use oer_protocols_ieee80211_wire::ampdu::SubframeDistance;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use std::collections::VecDeque;
use std::vec::Vec;

const BYTES: usize = 48;
/// The memory of a buffer in the model.
type Memory<const B: usize = BYTES> = [u8; B];
/// The engine's queues in the tests: two of each access category.
const QUEUES: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Queue {
    category: WmmAccessCategory,
    of: Of,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Of {
    One,
    Another,
}

impl Queue {
    fn all() -> impl Iterator<Item = Self> {
        WmmAccessCategory::ALL.into_iter().flat_map(|category| {
            [Of::One, Of::Another]
                .into_iter()
                .map(move |of| Self { category, of })
        })
    }
}

/// The queues of a set, by their places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Held([bool; QUEUES]);

impl TxQueueSet<Queue> for Held {
    const EMPTY: Self = Self([false; QUEUES]);

    fn insert(&mut self, queue: Queue) {
        *queue.place().slot(&mut self.0) = true;
    }

    fn remove(&mut self, queue: Queue) {
        *queue.place().slot(&mut self.0) = false;
    }
}

impl TxQueue for Queue {
    type Set = Held;

    fn contender(self) -> TxContender {
        TxContender::Category(self.category)
    }
}

impl TxQueuePlace<QUEUES> for Queue {
    fn place(self) -> Index<QUEUES> {
        Index::residue(self.category.place().get() * 2 + self.of as usize)
    }
}

/// A queue, one of another category, and another of the first's.
const A: Queue = Queue {
    category: WmmAccessCategory::BestEffort,
    of: Of::One,
};
const B: Queue = Queue {
    category: WmmAccessCategory::Voice,
    of: Of::One,
};
const C: Queue = Queue {
    category: WmmAccessCategory::BestEffort,
    of: Of::Another,
};

/// A value a queue.
#[derive(Default)]
struct ByQueue<T>([T; QUEUES]);

impl<T> ByQueue<T> {
    fn at(&self, queue: Queue) -> &T {
        queue.place().entry(&self.0)
    }

    fn at_mut(&mut self, queue: Queue) -> &mut T {
        queue.place().slot(&mut self.0)
    }
}

/// `book` with the device's memory: buffers of `B` octets, none of them a frame's.
fn with_memory<Q: TxQueue, R, const N: usize, const H: usize, const QUEUES: usize, const B: usize>(
    book: &mut Book<Q, R, Memory<B>, Stamp, N, H, QUEUES>,
) -> &mut Book<Q, R, Memory<B>, Stamp, N, H, QUEUES>
where
    R: Copy,
{
    for at in Index::<N>::every() {
        book.give(at, [0xee; B]);
    }
    book
}

/// The byte of the model's Retry bit.
const RETRY: usize = 2;

/// The engine's record: its MSDU and the attempts the settlements wrote.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Rec {
    msdu: u16,
    attempts: u8,
}

impl Rec {
    const fn laid(msdu: u16) -> Self {
        Self { msdu, attempts: 0 }
    }
}

/// What the device keeps of a buffer of `B` bytes in the model: the bytes, as the lay
/// and each rewrite left them in the buffer's memory, and how many times the frame went since it was laid. The model's Retry
/// bit is the low bit of byte [`RETRY`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Seen<const B: usize = BYTES> {
    bytes: [u8; B],
    length: usize,
    sends: u8,
    /// What it was laid with.
    seal: Seal,
    /// What its last lay answered.
    laid: Stamp,
}

/// The model's answer to a lay: how many it answered before and itself, so
/// that each is its own; zero for a buffer no lay wrote.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Stamp(u32);

impl<const B: usize> Default for Seen<B> {
    fn default() -> Self {
        Self {
            bytes: [0; B],
            length: 0,
            sends: 0,
            seal: Seal::Open,
            laid: Stamp::default(),
        }
    }
}

/// Whether the model checks the Retry bit of each frame it sends: the
/// tests' engine sets it on a frame that goes again; the suite's engine
/// writes its own bytes.
#[derive(Clone, Copy, PartialEq)]
enum RetryRule {
    Checked,
    Unchecked,
}

/// What went on the air: the plan and each frame's MSDU (its first two
/// bytes) and Retry bit.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Went {
    Single(SingleWent, (u16, bool)),
    Aggregate(AggregateWent, Vec<(u16, bool)>),
}

/// A chain out: the value the device carries for its owner, which it
/// cannot make or read, and its buffers as they were sent.
struct Out<const N: usize, C, const B: usize> {
    carried: C,
    /// The publication it was linked with.
    ppdu: WentAs,
    frames: Vec<(Index<N>, Seen<B>)>,
    /// The chain that is ready behind it.
    next: Option<Resting<N, C, B>>,
}

/// A chain that is ready: it was linked and has not gone.
struct Resting<const N: usize, C, const B: usize> {
    carried: C,
    ppdu: WentAs,
    key: Option<ChainKey>,
    /// Its frames as they were linked.
    frames: Vec<(Index<N>, Seen<B>)>,
}

enum ModelAir<const N: usize, C, const B: usize> {
    Free,
    OnAir(Out<N, C, B>),
    Ended(Out<N, C, B>),
    /// The hardware held the chain at its settlement: the queue gives
    /// nothing until the stop.
    Held(Out<N, C, B>),
    /// The stop ended the chain on the air.
    Aborted(Out<N, C, B>),
}

/// What the peer acknowledges in the model: its BlockAck, whose window
/// begins at the chain's first frame; a single's acknowledgement is its
/// first bit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Acked(BlockAckReport);

impl Acked {
    /// The frames of `bits`, by their position in the chain: the tests
    /// number a chain's frames from zero.
    const fn positions(bits: u64) -> Self {
        Self(BlockAckReport::new(SequenceNumber::ZERO, bits))
    }
}

/// The end of a chain the stop aborted.
const fn aborted<E>() -> TxOutcome<E> {
    TxOutcome::Indeterminate(
        oer_protocols_ieee80211_contracts_lower_mac::IndeterminateCause::Aborted,
    )
}

/// What of a publication a chain keeps.
type WentAs = Ppdu<SingleWent, AggregateWent>;

/// `ppdu`, linked, as it goes behind `protection`.
fn behind(ppdu: WentAs, protection: Protection) -> WentAs {
    match ppdu {
        Ppdu::Single(went) => Ppdu::Single(SingleWent { protection, ..went }),
        Ppdu::Aggregate(went) => Ppdu::Aggregate(AggregateWent { protection, ..went }),
    }
}

/// The tests' single as it goes: at 6 Mb/s, for an ACK.
const SINGLE: SingleWent = SingleWent {
    single: Single::Acked(PhyRate::Legacy(LegacyRate::Ofdm6M)),
    protection: Protection::None,
};

/// The rate of the tests' aggregates.
fn burst() -> PhyRate {
    let rate = HtRate::new(
        HtMcs::new(7).unwrap(),
        PpduBandwidth::Mhz20,
        HtGuardInterval::Normal,
    );
    PhyRate::Ht(rate.unwrap())
}

/// The tests' aggregate as it goes.
fn aggregate() -> AggregateWent {
    AggregateWent {
        rate: burst(),
        minimum: SubframeDistance::ZERO,
        protection: Protection::None,
    }
}

/// Run `act` with the mint of the model's channel.
fn on_channel<T>(act: impl for<'c> FnOnce(&OnChannel<'c, Caps>) -> T) -> T {
    OnChannel::model(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(), act)
}

/// How a chain of `ppdu` ended, the peer answering it as `acked` says.
fn answered(ppdu: WentAs, Acked(report): Acked) -> Sent<(), (), ()> {
    match ppdu {
        Ppdu::Single(went) if matches!(went.single, Single::Unanswered(_)) => Sent::Single {
            went,
            outcome: TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Unsolicited)),
        },
        Ppdu::Single(went)
            if matches!(went.single, Single::BlockAckReq(_)) && report.bitmap != 0 =>
        {
            Sent::Single {
                went,
                outcome: TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::BlockAck {
                    report,
                    ack: (),
                })),
            }
        }
        Ppdu::Single(went) => Sent::Single {
            went,
            outcome: TxOutcome::Ended(if report.bitmap & 1 == 1 {
                SingleEnd::Delivered(SingleResponse::Ack(()))
            } else {
                SingleEnd::AckTimeout
            }),
        },
        Ppdu::Aggregate(went) => Sent::Aggregate {
            went,
            outcome: TxOutcome::Ended(if report.bitmap == 0 {
                AggregateEnd::AckTimeout
            } else {
                AggregateEnd::Delivered { report, ack: () }
            }),
        },
    }
}

/// How a chain of `ppdu` the stop aborted ended.
const fn cut(ppdu: WentAs) -> Sent<(), (), ()> {
    match ppdu {
        Ppdu::Single(went) => Sent::Single {
            went,
            outcome: aborted(),
        },
        Ppdu::Aggregate(went) => Sent::Aggregate {
            went,
            outcome: aborted(),
        },
    }
}

/// Whether a hardware queue lets its ended chain go.
#[derive(Clone, Copy, PartialEq)]
enum Detach {
    Lets,
    Holds,
}

struct Model<const N: usize, const H: usize, C, const B: usize = BYTES> {
    buffers: [Seen<B>; N],
    /// The last answer to a lay.
    stamp: Stamp,
    airs: [ModelAir<N, C, B>; H],
    detach: [Detach; H],
    went: Vec<(Index<H>, Went)>,
    /// What the peer acknowledges of the next chain that settles on each
    /// hardware queue.
    acked: [Acked; H],
    retry: RetryRule,
    /// Each chain's frames as they went, their bytes.
    sent: Vec<Vec<Vec<u8>>>,
    /// The contention each chain started with, as it is read.
    contended: Vec<Contended>,
    /// The key each chain started with.
    keys: Vec<Option<ChainKey>>,
}

impl<const N: usize, const H: usize, C, const B: usize> Model<N, H, C, B> {
    fn new() -> Self {
        Self {
            buffers: [Seen::default(); N],
            stamp: Stamp::default(),
            airs: core::array::from_fn(|_| ModelAir::Free),
            detach: [Detach::Lets; H],
            went: Vec::new(),
            acked: [Acked::positions(u64::MAX); H],
            retry: RetryRule::Checked,
            sent: Vec::new(),
            contended: Vec::new(),
            keys: Vec::new(),
        }
    }

    /// The chain on `hardware` ends, if one is on the air.
    fn finish(&mut self, hardware: Index<H>) {
        let air = hardware.slot(&mut self.airs);
        if let ModelAir::OnAir(_) = air
            && let ModelAir::OnAir(chain) = core::mem::replace(air, ModelAir::Free)
        {
            *air = ModelAir::Ended(chain);
        }
    }

    /// The stop: each chain on the air or held ends, aborted, and every
    /// queue lets go; the buffers stay as they were.
    fn stop(&mut self) {
        for air in &mut self.airs {
            *air = match core::mem::replace(air, ModelAir::Free) {
                ModelAir::OnAir(chain) | ModelAir::Held(chain) => ModelAir::Aborted(chain),
                other => other,
            };
        }
        self.detach = [Detach::Lets; H];
    }

    /// Whether any hardware queue's chain holds `buffer`.
    fn out(&self, buffer: Index<N>) -> bool {
        self.airs.iter().any(|air| match air {
            ModelAir::Free => false,
            ModelAir::OnAir(chain)
            | ModelAir::Ended(chain)
            | ModelAir::Held(chain)
            | ModelAir::Aborted(chain) => chain.frames.iter().any(|(at, _)| *at == buffer),
        })
    }

    /// The frame that the book gives, as it lies: with its own lay's
    /// answer, and its own buffer's memory.
    fn given(&mut self, frame: &Given<'_, N, B>) -> (Index<N>, Seen<B>) {
        assert!(!self.out(frame.at), "a frame is in one chain at a time");
        let going = (frame.at, frame.at.read(&self.buffers));
        assert_eq!(
            frame.laid, going.1.laid,
            "a frame goes with its own lay's answer"
        );
        assert_eq!(*frame.memory, going.1.bytes, "and in its own buffer");
        going
    }

    /// A frame going on the air: Retry set exactly when it went before.
    fn going(&mut self, buffer: Index<N>) -> (Index<N>, Seen<B>) {
        assert!(!self.out(buffer), "a frame is in one chain at a time");
        let rule = self.retry;
        let it = buffer.slot(&mut self.buffers);
        if rule == RetryRule::Checked {
            assert_eq!(retry(it), it.sends > 0, "Retry only on a frame sent again");
        }
        it.sends = it.sends.saturating_add(1);
        (buffer, *it)
    }

    /// The chain's buffers unchanged since the send.
    fn unchanged(&self, chain: &Out<N, C, B>) {
        for (at, sent) in &chain.frames {
            assert_eq!(at.read(&self.buffers), *sent, "no byte changes on the air");
        }
    }
}

fn retry<const B: usize>(buffer: &Seen<B>) -> bool {
    buffer.bytes[RETRY] & 1 == 1
}

fn msdu<const B: usize>(buffer: &Seen<B>) -> u16 {
    u16::from_le_bytes([buffer.bytes[0], buffer.bytes[1]])
}

/// What a chain linked in the model does.
struct Starts;
struct Waits;

struct FreeView<'d, const N: usize, const H: usize, C, const B: usize, W>(
    &'d mut Model<N, H, C, B>,
    Index<H>,
    W,
);
struct EndedView<'d, const N: usize, const H: usize, C, const B: usize>(
    &'d mut Model<N, H, C, B>,
    Index<H>,
);

impl<const N: usize, const H: usize, C, const B: usize> DeviceTypes for Model<N, H, C, B> {
    type Ack = ();
    type BlockAck = ();
    type Denial = ();
    type Memory = Memory<B>;
    type Laid = Stamp;
}

impl<const N: usize, const H: usize, C: Copy, const B: usize> Device<N, B, H, C, Caps>
    for Model<N, H, C, B>
{
    type Free<'d>
        = FreeView<'d, N, H, C, B, Starts>
    where
        C: 'd;
    type Behind<'d>
        = FreeView<'d, N, H, C, B, Waits>
    where
        C: 'd;
    type Ended<'d>
        = EndedView<'d, N, H, C, B>
    where
        C: 'd;

    fn air_is(&self, hardware: Index<H>) -> AirIs<C> {
        match hardware.entry(&self.airs) {
            ModelAir::Free => AirIs::Free,
            ModelAir::OnAir(out) | ModelAir::Held(out) => AirIs::Sending(out.carried),
            ModelAir::Ended(out) | ModelAir::Aborted(out) => AirIs::Ended(out.carried),
        }
    }

    fn free(&mut self, hardware: Index<H>) -> Option<FreeView<'_, N, H, C, B, Starts>> {
        matches!(hardware.entry(&self.airs), ModelAir::Free)
            .then(|| FreeView(self, hardware, Starts))
    }

    fn ready_is(&self, hardware: Index<H>) -> Option<C> {
        match hardware.entry(&self.airs) {
            ModelAir::OnAir(out) | ModelAir::Ended(out) => {
                out.next.as_ref().map(|next| next.carried)
            }
            ModelAir::Free | ModelAir::Held(_) | ModelAir::Aborted(_) => None,
        }
    }

    fn behind(&mut self, hardware: Index<H>) -> Option<FreeView<'_, N, H, C, B, Waits>> {
        self.unready(hardware);
        matches!(
            hardware.entry(&self.airs),
            ModelAir::OnAir(_) | ModelAir::Ended(_)
        )
        .then(|| FreeView(self, hardware, Waits))
    }

    fn unready(&mut self, hardware: Index<H>) {
        if let ModelAir::OnAir(out) | ModelAir::Ended(out) = hardware.slot(&mut self.airs) {
            out.next = None;
        }
    }

    /// The model's hardware reports an end only after [`Model::finish`].
    fn ended(&mut self) -> Option<EndedView<'_, N, H, C, B>> {
        let hardware = Index::every().find(|at: &Index<H>| {
            matches!(
                at.entry(&self.airs),
                ModelAir::Ended(_) | ModelAir::Aborted(_)
            )
        })?;
        Some(EndedView(self, hardware))
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<N>,
        memory: &mut Memory<B>,
        seal: Seal,
        length: Length<B>,
    ) -> Stamp {
        assert!(!self.out(buffer), "a laid buffer is in no chain");
        let it = buffer.slot(&mut self.buffers);
        *it = Seen::default();
        it.bytes = *memory;
        it.length = length.get();
        it.seal = seal;
        self.stamp.0 += 1;
        it.laid = self.stamp;
        it.laid
    }

    fn rewrite(
        &mut self,
        (buffer, laid): (Index<N>, Stamp),
        memory: &mut Memory<B>,
        write: impl FnOnce(&mut [u8]),
    ) {
        assert!(!self.out(buffer), "a waiting frame is written in no chain");
        let it = buffer.slot(&mut self.buffers);
        assert_eq!(it.laid, laid, "a frame goes with its own lay's answer");
        assert_eq!(it.bytes, *memory, "its own memory, as it was laid");
        write(&mut memory[..it.length]);
        it.bytes = *memory;
    }
}

impl<'d, const N: usize, const H: usize, C, const B: usize, W> Links<N, Caps>
    for FreeView<'d, N, H, C, B, W>
{
    type Linked = LinkedView<'d, N, H, C, B, W>;
    type Linking = LinkingView<'d, N, H, C, B, W>;
    type Laid = Stamp;
    type Memory = Memory<B>;

    fn link_single<'c>(
        self,
        frame: Given<'_, N, B>,
        plan: &SinglePpdu<'c, Caps>,
    ) -> LinkedView<'d, N, H, C, B, W> {
        let going = self.0.given(&frame);
        LinkedView(
            self.0,
            self.1,
            Ppdu::Single(plan.went(Protection::None)),
            std::vec![going],
            self.2,
        )
    }

    fn link_aggregate<'c>(
        self,
        first: Given<'_, N, B>,
        next: Option<Index<N>>,
        plan: &AggregatePpdu<'c, Caps>,
    ) -> LinkingView<'d, N, H, C, B, W> {
        let going = self.0.given(&first);
        LinkingView {
            chain: LinkedView(
                self.0,
                self.1,
                Ppdu::Aggregate(plan.went(Protection::None)),
                std::vec![going],
                self.2,
            ),
            next,
        }
    }
}

/// A frame as the book gives it to the model.
type Given<'m, const N: usize, const B: usize> = Laid<'m, Memory<B>, Stamp, N>;

/// An aggregate being linked in the model, and which frame comes next.
struct LinkingView<'d, const N: usize, const H: usize, C, const B: usize, W> {
    chain: LinkedView<'d, N, H, C, B, W>,
    next: Option<Index<N>>,
}

impl<'d, const N: usize, const H: usize, C, const B: usize, W> Linking<N>
    for LinkingView<'d, N, H, C, B, W>
{
    type Linked = LinkedView<'d, N, H, C, B, W>;
    type Laid = Stamp;
    type Memory = Memory<B>;

    fn frame(&mut self, frame: Given<'_, N, B>, next: Option<Index<N>>) {
        assert_eq!(Some(frame.at), self.next, "the one that was named");
        let LinkedView(model, _, _, frames, _) = &mut self.chain;
        frames.push(model.given(&frame));
        self.next = next;
    }

    fn linked(self) -> LinkedView<'d, N, H, C, B, W> {
        assert_eq!(self.next, None, "none was named that did not come");
        self.chain
    }
}

/// A linked chain in the model: its plan and its frames as they were
/// linked.
struct LinkedView<'d, const N: usize, const H: usize, C, const B: usize, W>(
    &'d mut Model<N, H, C, B>,
    Index<H>,
    WentAs,
    Vec<(Index<N>, Seen<B>)>,
    W,
);

impl<const N: usize, const H: usize, C, const B: usize> Rests<C>
    for LinkedView<'_, N, H, C, B, Waits>
{
    fn rest(self, chain: C, protection: Protection, key: Option<ChainKey>) {
        let Self(model, hardware, ppdu, frames, Waits) = self;
        let (ModelAir::OnAir(out) | ModelAir::Ended(out)) = hardware.slot(&mut model.airs) else {
            panic!("the view is of a chain out");
        };
        out.next = Some(Resting {
            carried: chain,
            ppdu: behind(ppdu, protection),
            key,
            frames,
        });
    }
}

/// A chain that was ready in the model, its queue free.
struct NextView<'d, const N: usize, const H: usize, C, const B: usize>(
    &'d mut Model<N, H, C, B>,
    Index<H>,
    Resting<N, C, B>,
);

impl<const N: usize, const H: usize, C: Copy, const B: usize> Next<C> for NextView<'_, N, H, C, B> {
    fn chain(&self) -> C {
        self.2.carried
    }

    fn start<K: Ieee80211Capabilities>(
        self,
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) {
        let Self(model, hardware, resting) = self;
        for (at, linked) in &resting.frames {
            assert_eq!(at.read(&model.buffers), *linked, "it goes as it was linked");
        }
        let protection = match resting.ppdu {
            Ppdu::Single(went) => went.protection,
            Ppdu::Aggregate(went) => went.protection,
        };
        LinkedView(model, hardware, resting.ppdu, resting.frames, Starts).start(
            resting.carried,
            protection,
            resting.key,
            contention,
            lifetime,
        );
    }
}

impl<'d, const N: usize, const H: usize, C, const B: usize> Linked<C>
    for LinkedView<'d, N, H, C, B, Starts>
{
    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        protection: Protection,
        key: Option<ChainKey>,
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) {
        let Self(model, hardware, ppdu, frames, Starts) = self;
        // A frame goes on the air as its chain starts, and not as it is linked.
        let frames: Vec<_> = frames.iter().map(|(at, _)| model.going(*at)).collect();
        let ppdu = behind(ppdu, protection);
        let seal = key.map_or(Seal::Open, |_| Seal::Ccmp128);
        assert!(
            frames.iter().all(|(_, frame)| frame.seal == seal),
            "every frame of a chain goes as its key says"
        );
        model.keys.push(key);
        model.contended.push(Contended::of(contention, lifetime));
        let went: Vec<(u16, bool)> = frames.iter().map(|(_, b)| (msdu(b), retry(b))).collect();
        let went = match (ppdu, went.as_slice()) {
            (Ppdu::Single(as_it), [one]) => Went::Single(as_it, *one),
            (Ppdu::Single(_), _) => panic!("a single is one frame"),
            (Ppdu::Aggregate(as_it), _) => Went::Aggregate(as_it, went),
        };
        model.went.push((hardware, went));
        model.sent.push(
            frames
                .iter()
                .map(|(_, b)| b.bytes.get(..b.length).unwrap_or_default().to_vec())
                .collect(),
        );
        *hardware.slot(&mut model.airs) = ModelAir::OnAir(Out {
            carried: chain,
            ppdu,
            frames,
            next: None,
        });
    }
}

impl<'d, const N: usize, const H: usize, C: Copy, const B: usize> Ended<C>
    for EndedView<'d, N, H, C, B>
{
    type Sent = Sent<(), (), ()>;
    type Next = NextView<'d, N, H, C, B>;

    fn settle(self) -> Option<Settled<C, Self::Sent, Self::Next>> {
        let (mut chain, sent) =
            match core::mem::replace(self.1.slot(&mut self.0.airs), ModelAir::Free) {
                ModelAir::Ended(chain) if self.1.read(&self.0.detach) == Detach::Holds => {
                    *self.1.slot(&mut self.0.airs) = ModelAir::Held(chain);
                    return None;
                }
                ModelAir::Ended(chain) => {
                    let sent = answered(chain.ppdu, self.1.read(&self.0.acked));
                    (chain, sent)
                }
                ModelAir::Aborted(chain) => {
                    let sent = cut(chain.ppdu);
                    (chain, sent)
                }
                ModelAir::Free | ModelAir::OnAir(_) | ModelAir::Held(_) => {
                    panic!("the view is of an ended chain")
                }
            };
        self.0.unchanged(&chain);
        let next = chain.next.take();
        Some(Settled {
            chain: chain.carried,
            next: next.map(|resting| NextView(self.0, self.1, resting)),
            sent,
        })
    }
}

/// The device of the tests: it carries the book's chain value.
type M<const N: usize, const H: usize> = Model<N, H, Chain<Queue>>;

/// A frame of the engine's: a front of the MSDU in two bytes and the byte of the
/// model's Retry bit, clear; no payload.
fn frame(msdu: u16) -> impl FnOnce(Queue, &mut [u8]) -> Result<Laying<Rec, BYTES>, Refused> {
    sealed(msdu, Seal::Open)
}

/// The same, laid with `seal`.
fn sealed(
    msdu: u16,
    seal: Seal,
) -> impl FnOnce(Queue, &mut [u8]) -> Result<Laying<Rec, BYTES>, Refused> {
    move |_, front| {
        let [low, high] = msdu.to_le_bytes();
        front.copy_from_slice(&[low, high, 0]);
        Ok(Laying {
            seal,
            record: Rec::laid(msdu),
            length: Length::constant::<3>(),
        })
    }
}

/// The front of the engine's frames.
const FRONT: FrontLength = Length::constant::<3>();

/// The engine refused a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Refused;

/// Each category on hardware queue `on`.
fn all_on<const H: usize>(on: Index<H>) -> ByContender<Index<H>> {
    ByContender {
        categories: ByCategory::from_fn(|_| on),
        beacon: on,
    }
}

/// The engine's next MSDU a queue, and its lays.
#[derive(Default)]
struct Engine {
    next: ByQueue<u16>,
}

impl Engine {
    fn lay<const N: usize, P: TxPort<Queue, Rec, Caps, BYTES, N>>(
        &mut self,
        port: &mut P,
        queue: Queue,
    ) -> Option<u16> {
        let msdu = *self.next.at(queue);
        let room = port.lend(queue, FRONT).ok()?;
        assert_eq!(port.lay::<Station, _>(room, frame(msdu)), Ok(()));
        *self.next.at_mut(queue) = msdu + 1;
        Some(msdu)
    }
}

/// The PPDU a publication is for.
#[derive(Clone, Copy)]
enum Goes {
    Single,
    Aggregate,
}

/// The engine's publication: a PPDU for the head, and as many frames
/// joining an aggregate as `lets` says. It keeps the MSDUs it was asked of
/// and the one the book showed after the head.
struct Publication {
    ppdu: Option<Goes>,
    lets: usize,
    joined: usize,
    asked: Vec<u16>,
    next: Vec<Option<u16>>,
    /// How many times the book asked the contention.
    contended: usize,
    /// How many had joined as the book asked the protection, each time.
    protected: Vec<usize>,
    /// What it is answered.
    protection: Protection,
    /// The MSDUs the book asked the key of.
    keyed: Vec<u16>,
}

/// The key of every sealed frame here.
const KEY: ChainKey = ChainKey::Group(GroupAt::at(Index::<2>::constant::<1>()));

impl Publication {
    fn single() -> Self {
        Self::of(Some(Goes::Single), 0)
    }

    fn aggregate(lets: usize) -> Self {
        Self::of(Some(Goes::Aggregate), lets)
    }

    fn of(ppdu: Option<Goes>, lets: usize) -> Self {
        Self {
            ppdu,
            lets,
            joined: 0,
            asked: Vec::new(),
            next: Vec::new(),
            contended: 0,
            protected: Vec::new(),
            protection: Protection::None,
            keyed: Vec::new(),
        }
    }
}

/// Publish the head of `queue` as `publication` says.
fn publish<const N: usize, const H: usize>(
    port: &mut Port<'_, Queue, Rec, M<N, H>, N, H, QUEUES>,
    queue: Queue,
    publication: &mut Publication,
) -> Published {
    on_channel(|on| port.publish(queue, &mut Minting(publication, on)))
}

/// A publication in the call that mints its rates.
struct Minting<'a, 'c>(&'a mut Publication, &'a OnChannel<'c, Caps>);

impl<'c> Publish<'c, Rec, Caps> for Minting<'_, 'c> {
    fn contention(&mut self) -> Contention<Caps> {
        self.0.contended += 1;
        a_contention()
    }

    fn lifetime<'r>(
        &mut self,
        _head: &'r Rec,
        _rest: impl Iterator<Item = &'r Rec>,
    ) -> RemainingLifetime {
        a_lifetime()
    }

    fn first(
        &mut self,
        head: &Rec,
        next: Option<&Rec>,
    ) -> Option<Ppdu<SinglePpdu<'c, Caps>, AggregatePpdu<'c, Caps>>> {
        self.0.asked.push(head.msdu);
        self.0.next.push(next.map(|record| record.msdu));
        Some(match self.0.ppdu? {
            Goes::Single => {
                let single = SingleAt::Acked(self.1.legacy(LegacyRate::Ofdm6M).any());
                Ppdu::Single(single.in_bss(BssColor::ZERO))
            }
            Goes::Aggregate => {
                let rate = self
                    .1
                    .rate(burst())
                    .and_then(|rate| self.1.ampdu_rate(rate));
                let rate = rate.expect("the model aggregates at MCS 7");
                Ppdu::Aggregate(AggregatePpdu {
                    rate: rate.in_bss(BssColor::ZERO),
                    minimum: rate.minimum_subframe(MinimumMpduStartSpacing::NoRestriction),
                })
            }
        })
    }

    fn joins(&mut self, next: &Rec) -> Joins {
        self.0.asked.push(next.msdu);
        self.0.joined += 1;
        if self.0.joined <= self.0.lets {
            Joins::Yes
        } else {
            Joins::No
        }
    }

    fn protection(&mut self) -> Protection {
        self.0.protected.push(self.0.joined.min(self.0.lets));
        self.0.protection
    }

    fn key(&mut self, head: &Rec) -> ChainKey {
        self.0.keyed.push(head.msdu);
        KEY
    }
}

/// The engine's settlement: it decides each frame from the chain as it
/// went, by the frame's position in the chain.
struct ByPosition {
    queue: Queue,
    acked: u64,
    position: u32,
    left: Vec<u16>,
}

impl Settlement<Rec> for ByPosition {
    fn frame(&mut self, record: &mut Rec) -> Delivery {
        let bit = self.acked.checked_shr(self.position).unwrap_or(0) & 1;
        self.position += 1;
        if bit == 1 {
            self.left.push(record.msdu);
            Delivery::Leaves
        } else {
            record.attempts += 1;
            Delivery::Kept
        }
    }

    fn left(&mut self, record: &mut Rec) {
        let _ = self.frame(record);
    }

    fn retry(&mut self, _: &Rec, mpdu: &mut [u8]) {
        if let Some(byte) = mpdu.get_mut(RETRY) {
            *byte |= 1;
        }
    }
}

/// The frames a BlockAck acknowledged, by their position in the chain.
fn reported(outcome: &AggregateOutcome<(), ()>) -> u64 {
    match outcome {
        TxOutcome::Ended(AggregateEnd::Delivered { report, .. }) => report.bitmap,
        _ => 0,
    }
}

/// The peer acknowledges the positions of `acked`; the settlement answers
/// its chain's category and the MSDUs that left, or `None`.
fn settle_with<const N: usize, const H: usize>(
    port: &mut Port<'_, Queue, Rec, M<N, H>, N, H, QUEUES>,
    acked: u64,
) -> Option<(Queue, Vec<u16>)> {
    settle_next(port, acked, |_| None)
}

/// The same, `next` saying whether a ready chain goes.
fn settle_next<const N: usize, const H: usize>(
    port: &mut Port<'_, Queue, Rec, M<N, H>, N, H, QUEUES>,
    acked: u64,
    next: impl FnOnce(Behind<'_, Queue, Rec, Sent<(), (), ()>>) -> Option<Start<Caps>>,
) -> Option<(Queue, Vec<u16>)> {
    port.device.acked = [Acked::positions(acked); H];
    let settled = port.settle(
        next,
        |queue, sent: SentOf<Port<'_, Queue, Rec, M<N, H>, N, H, QUEUES>>| {
            let acked = match sent {
                Sent::Single { outcome, .. } => u64::from(outcome.is_delivered()),
                Sent::Aggregate { outcome, .. } => reported(&outcome),
            };
            ByPosition {
                queue,
                acked,
                position: 0,
                left: Vec::new(),
            }
        },
    )?;
    Some((settled.queue, settled.left))
}

fn records<const N: usize, const H: usize>(
    book: &Book<Queue, Rec, Memory, Stamp, N, H, QUEUES>,
    queue: Queue,
) -> Vec<u16> {
    book.frames(queue.place()).map(|(_, r)| r.msdu).collect()
}

fn walk<const N: usize, const H: usize>(
    book: &Book<Queue, Rec, Memory, Stamp, N, H, QUEUES>,
    list: List<N>,
) -> Vec<Index<N>> {
    let mut at = list.head;
    (0..list.length)
        .map(|_| {
            let here = at.at();
            at = here.read(&book.links);
            here
        })
        .collect()
}

/// Every buffer in exactly one list, and every queue that holds one of the set; each category's length.
fn each_in_one_list<const N: usize, const H: usize>(
    book: &Book<Queue, Rec, Memory, Stamp, N, H, QUEUES>,
) -> ByQueue<usize> {
    let mut seen = [0_u8; N];
    let lengths = book.queues.map(|Line { list, .. }| {
        let buffers = walk(book, list);
        for at in &buffers {
            *at.slot(&mut seen) += 1;
        }
        buffers.len()
    });
    for at in walk(book, book.free) {
        *at.slot(&mut seen) += 1;
    }
    let mut out = [0; QUEUES];
    for (seen, buffer) in seen.iter_mut().zip(&book.buffers) {
        match buffer {
            Buffer::Free(_) | Buffer::Lies(_) => {}
            Buffer::Lent(queue) => {
                *seen += 1;
                *queue.place().slot(&mut out) += 1;
            }
            Buffer::Disowned | Buffer::Block => *seen += 1,
        }
    }
    assert_eq!(seen, [1; N], "every buffer is in exactly one list or lent");
    assert_eq!(book.queues.map(|line| line.lent), out, "each queue's lent");
    let holds = Queue::all().fold(Held::EMPTY, |mut holds, queue| {
        let place = queue.place();
        if place.read(&lengths) != 0 || place.read(&out) != 0 {
            holds.insert(queue);
        }
        holds
    });
    assert_eq!(*book.held(), holds, "the queues that hold something");
    ByQueue(lengths)
}

const ONE: Index<1> = Index::FIRST;
const ALL: u64 = u64::MAX;

#[test]
fn a_lay_takes_a_free_buffer_and_answers_no_buffer_when_none_is_free() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 3, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<3, 1>::new();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    let mut engine = Engine::default();
    for queue in [A, B, A] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert!(matches!(port.lend(B, FRONT), Err(NoBuffer)));
    assert_eq!(records(book, A), [0, 1]);
    assert_eq!(records(book, B), [0]);
    each_in_one_list(book);
}

/// A buffer that was lent for a queue is out until it comes back, a disowned one too, and the book is not home. A
/// block holds nothing up: it is its holder's, and comes back as any other buffer.
#[test]
fn what_was_lent_for_a_queue_is_out_and_a_block_is_its_holders() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 4, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<4, 1>::new();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    let mut engine = Engine::default();
    let out = |port: &Port<'_, _, _, _, 4, 1, QUEUES>| {
        let out = port.book.rooms_out().get();
        assert_eq!(port.book.home().err().map_or(0, Length::get), out);
        out
    };
    assert!(engine.lay(&mut port, A).is_some());
    assert_eq!(out(&port), 0, "a frame that is laid is home");
    let lent = port.lend(A, FRONT).expect("a buffer is free");
    let disowned = port.lend(B, FRONT).expect("a buffer is free");
    port.disown(B);
    let block = port.lend_block().expect("a buffer is free");
    assert_eq!(out(&port), 2, "a block is no queue's");
    port.block_unused(block);
    assert_eq!(out(&port), 2);
    assert_eq!(port.book.buffers_free().get(), 1, "it is free again");
    port.unused(disowned);
    port.unused(lent);
    assert_eq!(out(&port), 0);
}

/// A block that its holder is given in place of its buffer's gift is laid in a queue of the book's as any other, and
/// its buffer is free behind that.
#[test]
fn a_block_of_the_composition_is_laid_as_any_other() {
    let mut place = BookPlace::EMPTY;
    let book = Book::<Queue, Rec, Memory, Stamp, 2, 1, QUEUES>::place(&mut place, all_on(ONE));
    let block = book.block(Index::constant::<0>(), [0xee; BYTES]);
    assert!(book.home().is_err(), "the other has no memory yet");
    book.give(Index::constant::<1>(), [0xee; BYTES]);
    assert!(book.home().is_ok());
    let mut model = M::<2, 1>::new();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    let laid = port.lay_block::<Station, ()>(A, block, Length::constant::<30>(), |_| {
        Ok(LayingBlock {
            seal: Seal::Open,
            record: Rec::default(),
        })
    });
    assert_eq!(laid, Ok(()));
    assert_eq!(port.book.buffers_free().get(), 1);
    assert!(port.withdraw(A).is_some());
    assert_eq!(port.book.buffers_free().get(), 2);
}

#[test]
fn a_publication_is_asked_of_the_head_and_of_each_next_frame_in_order() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    // An empty queue asks nothing.
    let mut nothing = Publication::aggregate(9);
    assert_eq!(publish(&mut port, A, &mut nothing), Published::Nothing);
    assert!(nothing.asked.is_empty());
    for _ in 0..4 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    // The head's record chooses nothing: nothing goes, nothing else asked.
    // The book shows the record after the head beside it.
    let mut none = Publication::of(None, 9);
    assert_eq!(publish(&mut port, A, &mut none), Published::Nothing);
    assert_eq!(none.asked, [0]);
    assert_eq!(none.next, [Some(1)]);
    // A single asks the head alone.
    let mut single = Publication::single();
    assert_eq!(publish(&mut port, A, &mut single), Published::Sent);
    assert_eq!(single.asked, [0]);
    assert_eq!(single.next, [Some(1)]);
    port.device.finish(ONE);
    assert_eq!(settle_with(&mut port, 0), Some((A, Vec::new())));
    // An aggregate asks each next one until one does not join.
    let mut two = Publication::aggregate(1);
    assert_eq!(publish(&mut port, A, &mut two), Published::Sent);
    assert_eq!(two.asked, [0, 1, 2]);
    assert_eq!(two.next, [Some(1)]);
    assert_eq!(
        model.went,
        [
            (ONE, Went::Single(SINGLE, (0, false))),
            (
                ONE,
                Went::Aggregate(aggregate(), std::vec![(0, true), (1, false)])
            ),
        ]
    );
}

#[test]
fn kept_frames_stay_in_front_in_the_order_they_went_with_their_retry_set() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for _ in 0..5 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(3)),
        Published::Sent
    );
    assert_eq!(engine.lay(&mut port, A), Some(5));
    port.device.finish(ONE);
    assert_eq!(settle_with(&mut port, 0b10), Some((A, std::vec![1])));
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(9)),
        Published::Sent
    );
    assert_eq!(
        model.went.last().map(|(_, s)| s.clone()),
        Some(Went::Aggregate(
            aggregate(),
            std::vec![(0, true), (2, true), (3, true), (4, false), (5, false)]
        ))
    );
}

/// Two neighbours kept and the next leaving: the frame that leaves is
/// unlinked behind the second kept one, so both kept frames stay at the
/// front in the order they went, and the frame after the chain follows.
/// The next publication reads that order, and a withdrawal takes the oldest.
#[test]
fn two_neighbours_kept_and_the_next_leaving_keep_their_order() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for _ in 0..4 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(2)),
        Published::Sent
    );
    port.device.finish(ONE);
    // 0 and 1 kept, 2 leaves.
    assert_eq!(settle_with(&mut port, 0b100), Some((A, std::vec![2])));
    assert_eq!(records(port.book, A), [0, 1, 3]);
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(9)),
        Published::Sent
    );
    assert_eq!(
        port.device.went.last().map(|(_, s)| s.clone()),
        Some(Went::Aggregate(
            aggregate(),
            std::vec![(0, true), (1, true), (3, false)]
        ))
    );
    port.device.finish(ONE);
    // Nothing acknowledged: all three stay, in the same order.
    assert_eq!(settle_with(&mut port, 0), Some((A, std::vec![])));
    assert_eq!(records(port.book, A), [0, 1, 3]);
    assert_eq!(
        port.withdraw(A),
        Some(Rec {
            msdu: 0,
            attempts: 2
        })
    );
    assert_eq!(records(book, A), [1, 3]);
    each_in_one_list(book);
}

#[test]
fn a_head_alone_in_its_queue_is_shown_with_no_next_record() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    assert!(engine.lay(&mut port, A).is_some());
    // Another category's frame is not the next of this queue's head.
    assert!(engine.lay(&mut port, B).is_some());
    let mut alone = Publication::single();
    assert_eq!(publish(&mut port, A, &mut alone), Published::Sent);
    assert_eq!(alone.next, [None]);
}

#[test]
fn a_kept_frame_rests_with_what_its_settlements_wrote() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for _ in 0..2 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    // Twice an aggregate goes and frame 1 is not acknowledged: first as
    // the second frame of 0 and 1, then as the first of 1 and 2.
    for acked in [0b01, 0b10] {
        assert_eq!(
            publish(&mut port, A, &mut Publication::aggregate(9)),
            Published::Sent
        );
        port.device.finish(ONE);
        assert!(settle_with(&mut port, acked).is_some());
        assert!(engine.lay(&mut port, A).is_some());
    }
    // The kept frame's record holds both attempts; the frames that left
    // went each with the attempts it had.
    assert_eq!(
        port.withdraw(A),
        Some(Rec {
            msdu: 1,
            attempts: 2
        })
    );
    assert_eq!(port.withdraw(A), Some(Rec::laid(3)));
}

#[test]
fn a_queue_that_cannot_go_holds_no_other() {
    // Neither one of another category nor another of its own.
    for other in [B, C] {
        holds_no_other(other);
    }
}

fn holds_no_other(other: Queue) {
    const N: usize = 6;
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, N, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<N, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    // Queue A: two frames, the first sent and kept; A is never sent
    // again.
    assert_eq!(engine.lay(&mut port, A), Some(0));
    assert_eq!(engine.lay(&mut port, A), Some(1));
    assert_eq!(
        publish(&mut port, A, &mut Publication::single()),
        Published::Sent
    );
    port.device.finish(ONE);
    assert_eq!(settle_with(&mut port, 0), Some((A, Vec::new())));
    // The other: every other buffer, laid, published and settled, more
    // rounds than there are buffers.
    let mut delivered = Vec::new();
    for _ in 0..3 * N {
        while engine.lay(&mut port, other).is_some() {}
        assert_eq!(
            publish(&mut port, other, &mut Publication::aggregate(N)),
            Published::Sent
        );
        port.device.finish(ONE);
        let (queue, done) = settle_with(&mut port, ALL).expect("the chain ended");
        assert_eq!(queue, other);
        delivered.extend(done);
    }
    assert_eq!(delivered, (0..(3 * N * (N - 2)) as u16).collect::<Vec<_>>());
    assert_eq!(records(book, A), [0, 1]);
    assert!(records(book, other).is_empty());
    each_in_one_list(book);
}

#[test]
fn a_chain_out_refuses_a_send_and_settles_only_when_it_ended_and_let_go() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for _ in 0..3 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert_eq!(settle_with(&mut port, ALL), None, "no chain out");
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(9)),
        Published::Sent
    );
    assert_eq!(
        publish(&mut port, B, &mut Publication::single()),
        Published::Busy
    );
    assert_eq!(port.withdraw(A), None, "every frame of it is on the air");
    assert_eq!(settle_with(&mut port, ALL), None, "on the air");
    port.device.finish(ONE);
    port.device.detach = [Detach::Holds];
    assert_eq!(settle_with(&mut port, ALL), None, "held: nothing given");
    assert_eq!(
        publish(&mut port, A, &mut Publication::single()),
        Published::Busy
    );
    assert_eq!(settle_with(&mut port, ALL), None, "nothing until the stop");
    port.device.stop();
    assert_eq!(
        settle_with(&mut port, ALL),
        Some((A, Vec::new())),
        "aborted"
    );
    assert_eq!(settle_with(&mut port, ALL), None, "settled once");
}

/// A chain the hardware held gives nothing, and the settlement that met it
/// answers the chain of another hardware queue that ended.
#[test]
fn a_held_chain_does_not_hide_another_that_ended() {
    const H: usize = 2;
    let second: Index<H> = Index::constant::<1>();
    let mut hardware = all_on(Index::FIRST);
    *hardware.at_mut(TxContender::Category(B.category)) = second;
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, H, QUEUES>::place(
        &mut place, hardware,
    ));
    let mut model = M::<6, H>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for queue in [A, B] {
        assert!(engine.lay(&mut port, queue).is_some());
        assert_eq!(
            publish(&mut port, queue, &mut Publication::single()),
            Published::Sent
        );
    }
    port.device.finish(Index::FIRST);
    port.device.finish(second);
    port.device.detach = [Detach::Holds, Detach::Lets];
    assert_eq!(settle_with(&mut port, ALL), Some((B, std::vec![0])));
    assert_eq!(settle_with(&mut port, ALL), None, "A's chain is held");
}

/// A contender's air is that of its hardware queue, whoever's chain is out of it: the beacon that
/// shares voice's waits for voice, and one that has its own does not.
#[test]
fn a_beacons_air_is_that_of_its_hardware_queue() {
    const H: usize = 2;
    let second: Index<H> = Index::constant::<1>();
    for (beacon, told) in [(Index::FIRST, HardwareIs::Out), (second, HardwareIs::Free)] {
        let hardware = ByContender {
            beacon,
            ..all_on(Index::FIRST)
        };
        let mut place = BookPlace::EMPTY;
        let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, H, QUEUES>::place(
            &mut place, hardware,
        ));
        let mut model = M::<6, H>::new();
        let mut port = Port {
            book: &mut *book,
            device: &mut model,
        };
        assert!(Engine::default().lay(&mut port, B).is_some());
        assert_eq!(
            publish(&mut port, B, &mut Publication::single()),
            Published::Sent
        );
        let air = |contender| TxPort::<Queue, Rec, Caps, BYTES, 6>::air(&port, contender);
        assert_eq!(air(TxContender::Beacon), told);
        assert_eq!(air(B.contender()), HardwareIs::Out);
    }
}

#[test]
fn a_settlement_of_a_shared_hardware_queue_answers_the_chains_own_category() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for queue in [A, B, B] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        publish(&mut port, B, &mut Publication::aggregate(9)),
        Published::Sent
    );
    port.device.finish(ONE);
    // A and B share the hardware queue: its settlement names B, and the
    // engine's settlement is asked of B's frames only.
    assert_eq!(settle_with(&mut port, 0b01), Some((B, std::vec![0])));
    assert_eq!(records(book, A), [0]);
    assert_eq!(records(book, B), [1]);
    each_in_one_list(book);
}

/// The frames behind a chain out are withdrawn while it is on the air, the
/// tail among them, and their buffers are laid again: the chain's bytes stay
/// as they went, and it settles as it was.
#[test]
fn a_withdrawal_takes_the_oldest_that_waits_whatever_is_on_the_air() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    assert_eq!(port.withdraw(A), None, "an empty queue");
    for _ in 0..4 {
        assert!(engine.lay(&mut port, A).is_some());
    }
    assert!(engine.lay(&mut port, C).is_some());
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(1)),
        Published::Sent
    );
    // Another queue of the category, whose chain is not out.
    assert_eq!(port.withdraw(C), Some(Rec::laid(0)));
    assert_eq!(port.withdraw(A), Some(Rec::laid(2)));
    assert_eq!(port.withdraw(A), Some(Rec::laid(3)), "the tail");
    assert_eq!(port.withdraw(A), None, "the chain's stay");
    for _ in 0..4 {
        assert!(engine.lay(&mut port, A).is_some(), "their buffers are free");
    }
    assert_eq!(records(port.book, A), [0, 1, 4, 5, 6, 7]);
    port.device.finish(ONE);
    assert_eq!(settle_with(&mut port, 0b01), Some((A, std::vec![0])));
    assert_eq!(records(port.book, A), [1, 4, 5, 6, 7]);
    // With nothing out, the oldest of all.
    assert_eq!(
        port.withdraw(A),
        Some(Rec {
            msdu: 1,
            attempts: 1
        })
    );
    each_in_one_list(book);
}

#[test]
fn two_categories_of_two_hardware_queues_have_chains_out_at_once_and_settle_in_any_order() {
    const H: usize = 4;
    let one: Index<H> = Index::constant::<1>();
    let three: Index<H> = Index::constant::<3>();
    let mut hardware = all_on(Index::FIRST);
    *hardware.at_mut(TxContender::Category(A.category)) = one;
    *hardware.at_mut(TxContender::Category(B.category)) = three;
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 8, H, QUEUES>::place(
        &mut place, hardware,
    ));
    let mut model = M::<8, H>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for queue in [A, B, A, B, A, B] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(9)),
        Published::Sent
    );
    assert_eq!(
        publish(&mut port, B, &mut Publication::aggregate(1)),
        Published::Sent
    );
    // Both chains are out; a lay and a withdrawal go on while they are, a
    // publication of either waits.
    assert!(matches!(port.device.airs[1], ModelAir::OnAir(_)));
    assert!(matches!(port.device.airs[3], ModelAir::OnAir(_)));
    assert_eq!(engine.lay(&mut port, B), Some(3));
    assert_eq!(port.withdraw(B), Some(Rec::laid(2)));
    assert_eq!(settle_with(&mut port, ALL), None, "neither ended");
    // B's chain ends first: its settlement comes while A's is on the air.
    port.device.finish(three);
    assert_eq!(settle_with(&mut port, 0b01), Some((B, std::vec![0])));
    assert!(matches!(port.device.airs[1], ModelAir::OnAir(_)));
    // A's chain kept whole: its Retry is written through A's hardware
    // queue's free view.
    port.device.finish(one);
    assert_eq!(settle_with(&mut port, 0), Some((A, Vec::new())));
    assert_eq!(records(book, A), [0, 1, 2]);
    assert_eq!(records(book, B), [1, 3]);
    assert_eq!(
        model.went,
        [
            (
                one,
                Went::Aggregate(aggregate(), std::vec![(0, false), (1, false), (2, false)])
            ),
            (
                three,
                Went::Aggregate(aggregate(), std::vec![(0, false), (1, false)])
            ),
        ]
    );
    each_in_one_list(book);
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
    fn acked(self) -> u64 {
        match self {
            Peer::All => ALL,
            Peer::None => 0,
            Peer::AllButFirst => !1,
        }
    }

    /// Whether the frame at `position` is kept, as the engine's settlement
    /// reads the chain: a single by its delivery, an aggregate by its set.
    fn kept(self, position: usize) -> bool {
        match self {
            Peer::All => false,
            Peer::None => true,
            Peer::AllButFirst => position == 0,
        }
    }
}

/// One operation of the enumeration; the hardware's own events name their
/// hardware queue.
#[derive(Clone, Copy, Debug)]
enum Step {
    Lay(Queue),
    Single(Queue),
    Aggregate(Queue),
    Finish(usize),
    Settle(Peer),
    /// Make an aggregate ready.
    Prepare(Queue),
    /// Settle a chain that was acknowledged whole, a ready one going behind it.
    SettleAndGo,
    Withdraw(Queue),
    Hold(usize),
    /// Lend a buffer.
    Lend(Queue),
    /// One of the buffers out comes back, its frame written.
    Back(Which),
    /// The oldest out comes back unused.
    Unused,
    Disown(Queue),
}

/// Which of the buffers that are out.
#[derive(Clone, Copy, Debug)]
enum Which {
    Oldest,
    Newest,
}

/// The steps with buffers out between a queue's lays, over one hardware queue that two
/// queues of one category share.
const STEPS_LENT: [Step; 12] = [
    Step::Lend(A),
    Step::Lend(C),
    Step::Back(Which::Oldest),
    Step::Back(Which::Newest),
    Step::Unused,
    Step::Disown(A),
    Step::Lay(A),
    Step::Aggregate(A),
    Step::Finish(0),
    Step::Settle(Peer::AllButFirst),
    Step::Withdraw(A),
    Step::Withdraw(C),
];

/// The steps over one hardware queue that two queues of one
/// category share.
const STEPS_ONE: [Step; 13] = [
    Step::Lay(A),
    Step::Lay(C),
    Step::Single(A),
    Step::Single(C),
    Step::Aggregate(A),
    Step::Aggregate(C),
    Step::Finish(0),
    Step::Settle(Peer::All),
    Step::Settle(Peer::None),
    Step::Settle(Peer::AllButFirst),
    Step::Withdraw(A),
    Step::Withdraw(C),
    Step::Hold(0),
];

/// The steps with a chain ready behind the one that is out, of its own queue or of another.
const STEPS_READY: [Step; 9] = [
    Step::Lay(A),
    Step::Lay(C),
    Step::Aggregate(A),
    Step::Prepare(A),
    Step::Prepare(C),
    Step::Finish(0),
    Step::SettleAndGo,
    Step::Settle(Peer::AllButFirst),
    Step::Withdraw(A),
];

/// The steps over two hardware queues, a category on each.
const STEPS_TWO: [Step; 15] = [
    Step::Lay(A),
    Step::Lay(B),
    Step::Single(A),
    Step::Single(B),
    Step::Aggregate(A),
    Step::Aggregate(B),
    Step::Finish(0),
    Step::Finish(1),
    Step::Settle(Peer::All),
    Step::Settle(Peer::None),
    Step::Settle(Peer::AllButFirst),
    Step::Withdraw(A),
    Step::Withdraw(B),
    Step::Hold(0),
    Step::Hold(1),
];

const E: usize = 4;

/// The PPDU an enumeration's publication asks.
#[derive(Clone, Copy)]
enum Kind {
    Single,
    Aggregate,
}

/// A chain out as the world expects it: its category and count, and
/// whether it ended.
#[derive(Clone, Copy, Debug)]
struct Expected {
    queue: Queue,
    count: usize,
    ended: bool,
}

/// The enumeration's world: the book and its device, and what the frames
/// should be, kept apart from the book.
struct World<'b, const H: usize> {
    book: &'b mut Book<Queue, Rec, Memory, Stamp, E, H, QUEUES>,
    model: M<E, H>,
    engine: Engine,
    hardware: ByContender<Index<H>>,
    expected: ByQueue<VecDeque<u16>>,
    out: [Option<Expected>; H],
    held: [bool; H],
    /// The frames that are ready on the first hardware queue.
    ready: Option<(Queue, Vec<u16>)>,
    left: ByQueue<Vec<u16>>,
    /// The buffers out, oldest first, and for whom each is.
    rooms: VecDeque<(Room<Memory, E>, Option<Queue>)>,
}

impl<'b, const H: usize> World<'b, H> {
    fn new(
        place: &'b mut BookPlace<Queue, Rec, Memory, Stamp, E, H, QUEUES>,
        hardware: ByContender<Index<H>>,
    ) -> Self {
        Self {
            book: with_memory(Book::place(place, hardware)),
            model: Model::new(),
            engine: Engine::default(),
            hardware,
            expected: ByQueue::default(),
            out: [None; H],
            held: [false; H],
            ready: None,
            left: ByQueue::default(),
            rooms: VecDeque::new(),
        }
    }

    fn port(&mut self) -> Port<'_, Queue, Rec, M<E, H>, E, H, QUEUES> {
        Port {
            book: &mut *self.book,
            device: &mut self.model,
        }
    }

    fn publish(&mut self, queue: Queue, kind: Kind) {
        // The engine lets three frames go as an aggregate, one as a single.
        let (mut publication, most) = match kind {
            Kind::Aggregate => (Publication::aggregate(2), 3),
            Kind::Single => (Publication::single(), 1),
        };
        let published = publish(&mut self.port(), queue, &mut publication);
        let hardware = *self.hardware.at(queue.contender());
        let frames = self.expected.at(queue);
        match (published, hardware.read(&self.out)) {
            (Published::Busy, Some(_)) => {}
            (Published::Nothing, None) => assert!(frames.is_empty()),
            (Published::Sent, None) => {
                let count = frames.len().min(most);
                let went: Vec<u16> = match self.model.went.last() {
                    Some((on, Went::Single(_, (m, _)))) if *on == hardware => std::vec![*m],
                    Some((on, Went::Aggregate(_, chain))) if *on == hardware => {
                        chain.iter().map(|(m, _)| *m).collect()
                    }
                    other => panic!("a send went on its hardware queue: {other:?}"),
                };
                assert_eq!(went, frames.iter().take(count).copied().collect::<Vec<_>>());
                *hardware.slot(&mut self.out) = Some(Expected {
                    queue,
                    count,
                    ended: false,
                });
            }
            (published, out) => panic!("{published:?} with {out:?}"),
        }
    }

    fn settle(&mut self, peer: Peer) {
        // The first hardware queue, in their order, whose chain ended and
        // is let go settles; none, and nothing is given.
        let due = Index::<H>::every().find_map(|hardware| {
            let chain = hardware.read(&self.out)?;
            (chain.ended && !hardware.read(&self.held)).then_some((hardware, chain))
        });
        let settled = settle_with(&mut self.port(), peer.acked());
        self.settled(due, settled, peer);
    }

    fn settle_and_go(&mut self) {
        let due = self.out.first().copied().flatten();
        let due = due
            .filter(|chain| chain.ended)
            .map(|chain| (Index::FIRST, chain));
        let went = self.model.went.len();
        let ready = self.ready.clone();
        let settled = settle_next(&mut self.port(), u64::MAX, |behind| {
            let (queue, frames) = ready.as_ref().expect("asked of a ready chain alone");
            let Frames { head, last, .. } = behind.ready;
            assert_eq!(behind.ready.queue, *queue);
            assert_eq!(behind.ready.count.get(), frames.len());
            assert_eq!(Some(&head.msdu), frames.first());
            assert_eq!(Some(&last.msdu), frames.last());
            Some(Start {
                contention: a_contention(),
                lifetime: a_lifetime(),
            })
        });
        self.settled(due, settled, Peer::All);
        let Some((queue, frames)) = due.and_then(|_| self.ready.take()) else {
            assert_eq!(self.model.went.len(), went, "nothing was ready");
            return;
        };
        let Some((_, Went::Aggregate(_, chain))) = self.model.went.last() else {
            panic!("the ready chain went")
        };
        let gone: Vec<u16> = chain.iter().map(|(msdu, _)| *msdu).collect();
        assert_eq!(gone, frames);
        self.out[0] = Some(Expected {
            queue,
            count: frames.len(),
            ended: false,
        });
    }

    fn prepare(&mut self, queue: Queue) {
        let mut publication = Publication::aggregate(2);
        let went = self.model.went.len();
        let prepared = on_channel(|on| {
            self.port()
                .prepare(queue, &mut Minting(&mut publication, on))
        });
        assert_eq!(self.model.went.len(), went, "nothing goes");
        let Some(out) = self.out.first().copied().flatten() else {
            assert_eq!(prepared, Prepared::Free);
            return;
        };
        let ahead = if out.queue == queue { out.count } else { 0 };
        let waits: Vec<u16> = self
            .expected
            .at(queue)
            .iter()
            .skip(ahead)
            .take(3)
            .copied()
            .collect();
        let is = match waits.is_empty() {
            true => Prepared::Nothing,
            false => Prepared::Ready,
        };
        assert_eq!(prepared, is);
        self.ready = (!waits.is_empty()).then_some((queue, waits));
    }

    /// The chain `due` was settled as `settled` says, the peer answering it as `peer`.
    fn settled(
        &mut self,
        due: Option<(Index<H>, Expected)>,
        settled: Option<(Queue, Vec<u16>)>,
        peer: Peer,
    ) {
        let Some((hardware, Expected { queue, count, .. })) = due else {
            assert_eq!(settled, None);
            return;
        };
        let chain: Vec<u16> = self
            .expected
            .at(queue)
            .iter()
            .take(count)
            .copied()
            .collect();
        let (answered, done) = settled.expect("the chain ended");
        assert_eq!(answered, queue, "the settlement names the chain's category");
        let mut position = 0;
        self.expected.at_mut(queue).retain(|_| {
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
        self.left.at_mut(queue).extend(done);
        *hardware.slot(&mut self.out) = None;
    }

    fn step(&mut self, step: Step) {
        match step {
            Step::Lay(queue) => {
                let mut port = Port {
                    book: &mut *self.book,
                    device: &mut self.model,
                };
                if let Some(msdu) = self.engine.lay(&mut port, queue) {
                    self.expected.at_mut(queue).push_back(msdu);
                }
            }
            Step::Single(queue) => self.publish(queue, Kind::Single),
            Step::Aggregate(queue) => self.publish(queue, Kind::Aggregate),
            Step::Finish(hardware) => {
                let hardware = Index::residue(hardware);
                self.model.finish(hardware);
                if let Some(chain) = hardware.slot(&mut self.out) {
                    chain.ended = true;
                }
            }
            Step::Settle(peer) => {
                let due = self.out.iter().flatten().any(|chain| chain.ended);
                self.settle(peer);
                if due {
                    self.ready = None;
                }
            }
            Step::Prepare(queue) => self.prepare(queue),
            Step::SettleAndGo => self.settle_and_go(),
            Step::Withdraw(queue) => {
                let taken = self.port().withdraw(queue);
                self.ready.take_if(|(of, _)| *of == queue);
                let out = match self.hardware.at(queue.contender()).read(&self.out) {
                    Some(chain) if chain.queue == queue => chain.count,
                    _ => 0,
                };
                let oldest = self.expected.at_mut(queue).remove(out);
                assert_eq!(taken.map(|record| record.msdu), oldest);
                self.left.at_mut(queue).extend(oldest);
            }
            Step::Hold(hardware) => {
                let hardware = Index::<H>::residue(hardware);
                *hardware.slot(&mut self.model.detach) = Detach::Holds;
                *hardware.slot(&mut self.held) = true;
            }
            Step::Lend(queue) => {
                let free =
                    E - self.rooms.len() - self.expected.0.iter().map(VecDeque::len).sum::<usize>();
                let lent = self.port().lend(queue, FRONT);
                assert_eq!(lent.is_ok(), free != 0, "a free buffer is lent");
                self.rooms.extend(lent.ok().map(|room| (room, Some(queue))));
            }
            Step::Back(which) => {
                let back = match which {
                    Which::Oldest => self.rooms.pop_front(),
                    Which::Newest => self.rooms.pop_back(),
                };
                let Some((room, lent_for)) = back else {
                    return;
                };
                let Some(queue) = lent_for else {
                    let laid = self
                        .port()
                        .lay::<Station, Refused>(room, |_, _| panic!("nobody's frame"));
                    assert_eq!(laid, Err(NotLaid::Disowned));
                    return;
                };
                let msdu = *self.engine.next.at(queue);
                *self.engine.next.at_mut(queue) += 1;
                let laid = self.port().lay::<Station, _>(room, |of, front| {
                    assert_eq!(of, queue, "the queue it was lent for");
                    frame(msdu)(of, front)
                });
                assert_eq!(laid, Ok(()));
                self.expected.at_mut(queue).push_back(msdu);
            }
            Step::Unused => {
                if let Some((room, _)) = self.rooms.pop_front() {
                    self.port().unused(room);
                }
            }
            Step::Disown(queue) => {
                self.port().disown(queue);
                for (_, lent_for) in &mut self.rooms {
                    lent_for.take_if(|of| *of == queue);
                }
            }
        }
    }

    /// No frame lost or doubled, each category's order kept, every buffer
    /// in exactly one list.
    fn check(&mut self) {
        let contender = A.contender();
        let ready = self.port().ready(contender);
        if H == 1 {
            assert_eq!(ready, self.ready.as_ref().map(|(queue, _)| *queue));
        }
        let lengths = each_in_one_list(self.book);
        let out = self.book.buffers.iter();
        let out = out.filter(|buffer| !matches!(buffer, Buffer::Free(_) | Buffer::Lies(_)));
        assert_eq!(out.count(), self.rooms.len());
        for queue in Queue::all() {
            let lent = self.rooms.iter().filter(|(_, of)| *of == Some(queue));
            let line = queue.place().read(&self.book.queues);
            assert_eq!(usize::from(line.lent), lent.count());
            let frames: Vec<u16> = self.expected.at(queue).iter().copied().collect();
            assert_eq!(records(self.book, queue), frames);
            assert_eq!(*lengths.at(queue), frames.len());
            let mut all = frames.clone();
            all.extend(self.left.at(queue));
            all.sort_unstable();
            assert_eq!(all, (0..*self.engine.next.at(queue)).collect::<Vec<_>>());
        }
    }
}

/// Every order of `steps` to `depth`, each from a new world.
fn every_order<const H: usize>(hardware: ByContender<Index<H>>, steps: &[Step], depth: u32) -> u64 {
    let mut orders = 0_u64;
    for number in 0..steps.len().pow(depth) {
        let mut place = BookPlace::EMPTY;
        let mut world = World::new(&mut place, hardware);
        let mut rest = number;
        for _ in 0..depth {
            world.step(steps[rest % steps.len()]);
            rest /= steps.len();
            // The orders that begin alike are at one world here: it is
            // checked in the first of them, whose other steps are zero.
            if rest == 0 {
                world.check();
            }
        }
        orders += 1;
    }
    orders
}

/// Every order of the steps over two queues of one category.
#[test]
fn every_order_of_operations_over_one_hardware_queue_keeps_every_frame_and_each_order() {
    let orders = every_order::<1>(all_on(ONE), &STEPS_ONE, 6);
    assert_eq!(orders, 4_826_809);
}

/// Every order of the steps over two categories, each on a hardware
/// queue of its own.
#[test]
fn every_order_over_two_hardware_queues_keeps_every_frame_and_each_order() {
    let mut hardware = all_on(Index::<2>::FIRST);
    *hardware.at_mut(TxContender::Category(B.category)) = Index::constant::<1>();
    let orders = every_order::<2>(hardware, &STEPS_TWO, 6);
    assert_eq!(orders, 11_390_625);
}

/// Every order of the steps with a chain made ready, let go behind a whole end, and taken back by
/// another end or by a withdrawal: each frame goes once and in its queue's order, none is lost, and a
/// frame that was ready goes as any other where its chain did not.
#[test]
fn every_order_with_a_ready_chain_keeps_every_frame_and_each_order() {
    let orders = every_order::<1>(all_on(ONE), &STEPS_READY, 7);
    assert_eq!(orders, 4_782_969);
}

/// Every order of the steps with buffers out while the queue's frames are laid, sent,
/// settled and withdrawn: each buffer is in one list or out, a queue's order is that of
/// its lays, and a disowned buffer's frame is laid nowhere.
#[test]
fn every_order_with_buffers_lent_keeps_each_buffer_in_one_place() {
    let orders = every_order::<1>(all_on(ONE), &STEPS_LENT, 6);
    assert_eq!(orders, 2_985_984);
}

/// Every frame that the publication let join is in the chain that starts, and the protection is
/// asked once, behind the last of them: the publication goes by the length that it counted.
/// Whatever ends the chain (the publication's own no, a frame of another seal, the end of the
/// queue, the longest chain) is met before a frame is asked about.
#[test]
fn a_chain_holds_every_frame_that_joined_as_its_protection_is_asked() {
    const LAID: u16 = 66;
    let rts = Protection::RtsCts {
        rate: LegacyRate::Ofdm24M,
    };
    // How many the publication lets join, where another seal begins, and how many go.
    for (lets, seal_ends, goes) in [
        (0, None, 1),
        (1, None, 2),
        (99, Some(3), 3),
        (99, None, CHAIN_FRAMES),
    ] {
        let mut place = BookPlace::EMPTY;
        let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 66, 1, QUEUES>::place(
            &mut place,
            all_on(ONE),
        ));
        let mut model = M::<66, 1>::new();
        let mut port = Port {
            book: &mut *book,
            device: &mut model,
        };
        for msdu in 0..LAID {
            let seal = match seal_ends {
                Some(at) if usize::from(msdu) >= at => Seal::Ccmp128,
                _ => Seal::Open,
            };
            let room = port.lend(A, FRONT).unwrap();
            assert_eq!(port.lay::<Station, _>(room, sealed(msdu, seal)), Ok(()));
        }
        let mut chain = Publication::aggregate(lets);
        chain.protection = rts;
        assert_eq!(publish(&mut port, A, &mut chain), Published::Sent);
        assert_eq!(chain.protected, [goes - 1], "asked once, behind the last");
        let Some((_, Went::Aggregate(went, frames))) = port.device.went.last() else {
            panic!("an aggregate went");
        };
        assert_eq!(frames.len(), goes);
        assert_eq!(went.protection, rts, "it goes behind what was answered");
    }
}

/// A frame of another seal than the head's ends the chain, and the engine is neither asked
/// about it nor shown it. A sealed chain starts under the key that its head's record gives, asked once; an
/// open one is asked for none. A frame that a chain leaves keeps its seal for the next.
#[test]
fn a_chain_is_of_one_seal_and_an_open_one_is_asked_for_no_key() {
    use Seal::{Ccmp128, Open};
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 6, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<6, 1>::new();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for (msdu, seal) in (0..).zip([Open, Open, Ccmp128, Ccmp128, Open, Ccmp128]) {
        let room = TxPort::<Queue, Rec, Caps, BYTES, 6>::lend(&mut port, A, FRONT);
        let laid = port.lay::<Station, _>(room.expect("a buffer is free"), sealed(msdu, seal));
        assert_eq!(laid, Ok(()));
    }
    // What the engine is asked of each chain, its head first; the one it is shown after the head;
    // whether the chain is sealed; and which of its frames leave.
    let chains: [(&[u16], Option<u16>, Seal, u64); 5] = [
        (&[0, 1], Some(1), Open, ALL),
        // The second is kept, and goes again before the open one behind it.
        (&[2, 3], Some(3), Ccmp128, 0b01),
        (&[3], None, Ccmp128, ALL),
        (&[4], None, Open, ALL),
        (&[5], None, Ccmp128, ALL),
    ];
    for (asked, next, seal, acked) in chains {
        let keyed = if seal == Open { &[][..] } else { &asked[..1] };
        let mut chain = Publication::aggregate(9);
        assert_eq!(publish(&mut port, A, &mut chain), Published::Sent);
        assert_eq!(chain.asked, asked);
        assert_eq!(chain.next, [next]);
        assert_eq!(chain.keyed, keyed);
        assert_eq!(
            port.device.keys.last(),
            Some(&(seal == Ccmp128).then_some(KEY))
        );
        port.device.finish(ONE);
        assert!(settle_with(&mut port, acked).is_some());
    }
    assert!(records(port.book, A).is_empty());
    each_in_one_list(port.book);
}

/// A free list that holds a buffer which is out lends nothing by it, and lends the next.
#[test]
fn a_free_buffer_that_is_out_is_not_lent() {
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, 2, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<2, 1>::new();
    let head = book.free.head.at();
    *head.slot(&mut book.buffers) = Buffer::Disowned;
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    let mut lend = || TxPort::<Queue, Rec, Caps, BYTES, 2>::lend(&mut port, A, FRONT).is_ok();
    assert_eq!([lend(), lend(), lend()], [false, true, false]);
}

/// A buffer costs its frame, which its memory, its record and what its lay answered are of, a word
/// that says what it is and an octet of its list; a queue of the engine's four octets: 544 for an access point of sixteen clients
/// and its group, of eight TIDs each. A buffer lent is two words.
#[test]
fn a_queue_costs_four_octets_and_a_room_two_words() {
    use core::mem::size_of;
    type Octets = &'static mut [u8; BYTES];
    assert_eq!(size_of::<Place<32>>(), 1);
    assert_eq!(size_of::<[Line<32>; 17 * 8]>(), 544);
    assert_eq!(size_of::<Room<Octets, 32>>(), 2 * size_of::<usize>());
    assert_eq!(
        size_of::<Buffer<Queue, Rec, Octets, Stamp>>(),
        size_of::<Lies<Rec, Octets, Stamp>>() + size_of::<usize>(),
    );
}

/// A stop ends the chain on the air as aborted and leaves every frame in
/// its list: the chain settles, what rests is withdrawn, and every buffer
/// is free again.
#[test]
fn the_stop_ends_the_air_and_leaves_every_frame_in_its_list() {
    const N: usize = 5;
    let mut place = BookPlace::EMPTY;
    let book = with_memory(Book::<Queue, Rec, Memory, Stamp, N, 1, QUEUES>::place(
        &mut place,
        all_on(ONE),
    ));
    let mut model = M::<N, 1>::new();
    let mut engine = Engine::default();
    let mut port = Port {
        book: &mut *book,
        device: &mut model,
    };
    for queue in [A, B, A, A, B] {
        assert!(engine.lay(&mut port, queue).is_some());
    }
    assert_eq!(
        publish(&mut port, A, &mut Publication::aggregate(9)),
        Published::Sent
    );
    port.device.stop();
    let laid = |port: &Port<'_, Queue, Rec, M<N, 1>, N, 1, QUEUES>, queue| {
        let now = TxPort::<Queue, Rec, Caps, BYTES, N>::queue(port, queue);
        let air = TxPort::<Queue, Rec, Caps, BYTES, N>::air(port, queue.contender());
        (now.laid.get(), air)
    };
    assert_eq!(laid(&port, A), (3, HardwareIs::Out));
    assert_eq!(laid(&port, B), (2, HardwareIs::Out), "B shares the queue");
    let mut outcome = None;
    let settled = port.settle(
        |_| None,
        |queue, sent: SentOf<Port<'_, Queue, Rec, M<N, 1>, N, 1, QUEUES>>| {
            if let Sent::Aggregate { outcome: ended, .. } = sent {
                outcome = Some(ended);
            }
            // The engine gives up a frame whose end is not known.
            ByPosition {
                queue,
                acked: u64::MAX,
                position: 0,
                left: Vec::new(),
            }
        },
    );
    let Some(settled) = settled else {
        panic!("the aborted chain settles");
    };
    assert_eq!(settled.queue, A);
    assert_eq!(settled.left, [0, 1, 2]);
    assert_eq!(
        outcome,
        Some(aborted()),
        "its end is not known: the stop aborted it"
    );
    assert_eq!(laid(&port, A), (0, HardwareIs::Free), "its frames left");
    assert_eq!(
        port.withdraw(B),
        Some(Rec::laid(0)),
        "what rests is where it lay"
    );
    assert_eq!(port.withdraw(B), Some(Rec::laid(1)));
    each_in_one_list(port.book);
    for _ in 0..N {
        assert!(
            engine.lay(&mut port, B).is_some(),
            "every buffer free again"
        );
    }
}

/// The conformance suite's transmit cases over the book and a model of the
/// device.
mod suite {
    use super::*;
    use oer_protocols_ieee80211_contracts_lower_mac::FrameSet;
    use oer_protocols_ieee80211_testing_conformance::transmit::{
        self, Answer, Record, TxHarness, block_ack,
    };

    /// The suite's buffers: as many as its cases lay at most, each the
    /// longest frame it writes.
    const SUITE_BUFFERS: usize = 8;
    const SUITE_BYTES: usize = 64;

    type SuiteModel<const H: usize> =
        Model<SUITE_BUFFERS, H, Chain<WmmAccessCategory>, SUITE_BYTES>;

    /// Every frame of a chain.
    const EVERY: FrameSet = FrameSet::from_bits(ALL);

    /// What the air does with the chains of one hardware queue.
    #[derive(Clone, Copy)]
    enum SuiteAir {
        Hold,
        Answers(FrameSet),
    }

    /// The book and the device under the suite: the air of each hardware
    /// queue ends its chain as soon as the port is reached again.
    struct BookTx<'a, const H: usize> {
        port: Port<'a, WmmAccessCategory, Record, SuiteModel<H>, SUITE_BUFFERS, H, 4>,
        hardware: ByContender<Index<H>>,
        airs: [SuiteAir; H],
        /// The frames the next chain to end acknowledges, if the suite
        /// named them.
        next: Option<FrameSet>,
        read: usize,
    }

    impl<'a, const H: usize> TxHarness<SUITE_BYTES, SUITE_BUFFERS> for BookTx<'a, H> {
        type Port = Port<'a, WmmAccessCategory, Record, SuiteModel<H>, SUITE_BUFFERS, H, 4>;
        type Caps = Caps;

        /// The port, after the air of each hardware queue that answers
        /// ended the chain it carried.
        fn port(&mut self) -> &mut Self::Port {
            for at in Index::<H>::every() {
                let SuiteAir::Answers(acked) = at.read(&self.airs) else {
                    continue;
                };
                if let ModelAir::OnAir(out) = at.entry(&self.port.device.airs) {
                    let frames = out
                        .frames
                        .iter()
                        .map(|(_, sent)| sent.bytes[..sent.length].to_vec())
                        .collect::<Vec<_>>();
                    self.port.device.finish(at);
                    *at.slot(&mut self.port.device.acked) =
                        Acked(block_ack(&frames, self.next.take().unwrap_or(acked)));
                }
            }
            &mut self.port
        }
        fn on_channel<T>(
            &mut self,
            call: impl for<'c> FnOnce(&mut Self::Port, &OnChannel<'c, Caps>) -> T,
        ) -> T {
            let port = self.port();
            super::on_channel(|on| call(port, on))
        }
        fn aggregate_rate(&self) -> PhyRate {
            burst()
        }
        fn contention(&self) -> Contention<Caps> {
            a_contention()
        }
        fn contended(&mut self) -> Vec<Contended> {
            core::mem::take(&mut self.port.device.contended)
        }
        type Hardware = Index<H>;
        fn hardware(&self, category: WmmAccessCategory) -> Index<H> {
            *self.hardware.categories.at(category)
        }
        fn hold(&mut self, category: WmmAccessCategory) {
            *self.hardware.categories.at(category).slot(&mut self.airs) = SuiteAir::Hold;
        }
        fn answer(&mut self, category: WmmAccessCategory, answer: Answer) {
            let acked = match answer {
                Answer::Ack => EVERY,
                Answer::Nothing => FrameSet::EMPTY,
            };
            *self.hardware.categories.at(category).slot(&mut self.airs) = SuiteAir::Answers(acked);
        }
        fn acknowledge(&mut self, frames: FrameSet) {
            self.next = Some(frames);
        }
        fn went(&mut self) -> Vec<Vec<Vec<u8>>> {
            let went = self.port.device.sent[self.read..].to_vec();
            self.read = self.port.device.sent.len();
            went
        }
        type Key = ChainKey;
        fn key(&self, key: ChainKey) -> ChainKey {
            key
        }
        fn went_under(&mut self) -> Vec<ChainKey> {
            let went = &self.port.device.keys[self.read..];
            went.iter().copied().flatten().collect()
        }
        fn chains_on(&self, hardware: Index<H>) -> usize {
            match hardware.entry(&self.port.device.airs) {
                ModelAir::Free => 0,
                ModelAir::OnAir(_)
                | ModelAir::Ended(_)
                | ModelAir::Held(_)
                | ModelAir::Aborted(_) => 1,
            }
        }
        fn stop(&mut self) {
            self.port.device.stop();
        }
    }

    /// Every transmit case of the suite over the book of `hardware`.
    fn every_case<const H: usize>(hardware: ByContender<Index<H>>) {
        let mut place = BookPlace::EMPTY;
        let book = with_memory(Book::<
            WmmAccessCategory,
            Record,
            Memory<SUITE_BYTES>,
            Stamp,
            SUITE_BUFFERS,
            H,
            4,
        >::place(&mut place, hardware));
        let mut model = SuiteModel::<H>::new();
        model.retry = RetryRule::Unchecked;
        let mut tx = BookTx {
            port: Port {
                book,
                device: &mut model,
            },
            hardware,
            airs: [SuiteAir::Answers(EVERY); H],
            next: None,
            read: 0,
        };
        transmit::every_case(&mut tx);
    }

    #[test]
    fn the_suite_runs_over_a_hardware_queue_an_access_category() {
        every_case::<4>(ByContender {
            categories: ByCategory::from_fn(|category| {
                Index::new(category as usize).expect("four hardware queues")
            }),
            beacon: Index::constant::<3>(),
        });
    }

    #[test]
    fn the_suite_runs_over_one_hardware_queue_for_every_access_category() {
        every_case(all_on(ONE));
    }
}
