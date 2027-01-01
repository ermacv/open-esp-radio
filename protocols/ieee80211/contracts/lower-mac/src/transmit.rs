//! The transmit side as the engine sees it: its calls, with
//! the engine's logical queue `Q`, its record `R` and its publications, at rates of the
//! port's capabilities `K`.
//!
//! The buffers, their book and the hardware queues are the port's side.
//! The engine is lent a buffer for a queue's next frame ([`TxPort::lend`]). Whoever
//! writes the frame's payload holds it meanwhile, on another task too. The engine
//! then lays the frame, writing its front, or gives the buffer back unused. It
//! publishes the frames at a queue's head, settles each chain that ended and
//! withdraws, or writes what waits again for another key. It sees no buffer by its
//! index and holds no list of what it was lent: the port knows for which queue each
//! buffer is out. A record is the engine's: the port carries it and gives it back,
//! and never reads it.
//! A publication is the engine's too, and of the call it is given in: the port gives it to its
//! hardware as the rate and the format of the PPDU. What went of it, as plain values, the port
//! carries with the chain and tells at the chain's end, so that the engine keeps nothing of what
//! is on the air.

use core::ops::Deref;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::ethernet::{EthernetHeader, HEADER_LEN as ETHERNET_HEADER_LEN};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, PrefixLength};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::security::LinkProtection;

use crate::{
    AggregateOutcome, AggregatePpdu, AggregateWent, ByCategory, ChainLength, GroupAt,
    Ieee80211Capabilities, InterfaceRole, PairwiseAt, SingleOutcome, SinglePpdu, SingleWent,
};

/// A logical queue of the engine: the frames of one lie in one list, in the
/// order they were laid, and wait for no other queue's.
pub trait TxQueue: Copy + Eq {
    /// Whose contention its frames are sent by, which names its hardware queue.
    fn contender(self) -> TxContender;
    /// A set of the engine's queues, in the form in which the engine reads it.
    type Set: TxQueueSet<Self>;
    /// One of those queues that a buffer is lent for ([`TxPort::lend`]): of an engine that has queues for what it
    /// writes itself, none of these.
    type Lent: Copy + Eq + Into<Self>;
}

/// A set of logical queues `Q`: the engine's form of it, which a port fills without reading it.
pub trait TxQueueSet<Q>: Clone + Eq {
    /// None: zeros, so that the place of a port's book is.
    const EMPTY: Self;
    /// `queue` is of the set from now on.
    fn insert(&mut self, queue: Q);
    /// And no more.
    fn remove(&mut self, queue: Q);
}

/// Who contends for the air: each has one chain out at most.
///
/// Two of them may lie on one hardware queue of a port. Then a chain of either is a chain out of
/// both, and an engine that has a beacon to send offers it before every other frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxContender {
    /// An access category, by its EDCA parameters.
    Category(WmmAccessCategory),
    /// An access point's beacon, which goes a PIFS after the medium falls idle: the standard lets
    /// that be done for it, and neither for a Probe Response nor for data to the group (IEEE Std
    /// 802.11-2024, 10.3.2.3.4). Nothing else is sent by it.
    Beacon,
}

/// A `V` for each contender, by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ByContender<V> {
    /// The access categories'.
    pub categories: ByCategory<V>,
    /// The beacon's.
    pub beacon: V,
}

impl<V> ByContender<V> {
    /// The value of `contender`.
    #[optimize(speed)] pub const fn at(&self, contender: TxContender) -> &V {
        match contender {
            TxContender::Category(category) => self.categories.at(category),
            TxContender::Beacon => &self.beacon,
        }
    }

    /// The same, lent.
    pub const fn at_mut(&mut self, contender: TxContender) -> &mut V {
        match contender {
            TxContender::Category(category) => self.categories.at_mut(category),
            TxContender::Beacon => &mut self.beacon,
        }
    }
}

/// A logical queue as one of `QUEUES`: what a port keeps its lists by.
pub trait TxQueuePlace<const QUEUES: usize>: TxQueue {
    /// Its place, which no other queue has.
    fn place(self) -> Index<QUEUES>;
}

/// An engine with one queue an access category.
impl TxQueue for WmmAccessCategory {
    type Set = ByCategory<bool>;
    type Lent = Self;

    fn contender(self) -> TxContender {
        TxContender::Category(self)
    }
}

impl TxQueueSet<WmmAccessCategory> for ByCategory<bool> {
    const EMPTY: Self = Self {
        background: false,
        best_effort: false,
        video: false,
        voice: false,
    };

    fn insert(&mut self, category: WmmAccessCategory) {
        *self.at_mut(category) = true;
    }

    fn remove(&mut self, category: WmmAccessCategory) {
        *self.at_mut(category) = false;
    }
}

impl TxQueuePlace<4> for WmmAccessCategory {
    fn place(self) -> Index<4> {
        match self {
            Self::BestEffort => Index::constant::<0>(),
            Self::Background => Index::constant::<1>(),
            Self::Video => Index::constant::<2>(),
            Self::Voice => Index::constant::<3>(),
        }
    }
}

/// No buffer is free: nothing was lent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoBuffer;

/// The length of a frame's front: what the engine writes before the payload, from
/// the MPDU's first octet. It is the queue's link's, and stands for that link's life. The payload's writer
/// leaves the Ethernet header at its end, so it is as long as that at the least.
pub type FrontLength = PrefixLength;

/// How many octets of a room lie before its payload: the front's that it was lent with, or none in a block.
pub type BeforePayload = Length<{ DataHeaderTemplate::MAX_PREFIX_LEN }>;

/// The front of a frame whose payload is written: its octets, over which the engine writes its own, and the Ethernet
/// header that the payload's writer left at their end.
pub struct Front<'f> {
    octets: &'f mut [u8],
    ethernet: EthernetHeader,
}

impl<'f> Front<'f> {
    /// The front of `length` octets of the MPDU's room `mpdu`, which holds the longest one: what lies behind it is let go.
    ///
    /// A port calls it with a buffer's whole memory, whose size its build holds against the longest front, and no
    /// front is shorter than an Ethernet header: so both are there whole.
    #[optimize(speed)] pub fn of(mpdu: &'f mut [u8], length: FrontLength) -> Self {
        let mut octets = mpdu.iter_mut();
        if let Some(last) = octets.len().saturating_sub(length.get()).checked_sub(1) {
            octets.nth_back(last);
        }
        let octets = octets.into_slice();
        // Whole, for it is one load of so many octets: one by one it cost a frame a hundred instructions.
        let ethernet = match octets.last_chunk() {
            Some(ethernet) => EthernetHeader::from_bytes(ethernet),
            // Not a case, as above.
            None => EthernetHeader::from_bytes(&[0; ETHERNET_HEADER_LEN]),
        };
        Self { octets, ethernet }
    }

    /// The Ethernet header of the payload.
    pub const fn ethernet(&self) -> EthernetHeader {
        self.ethernet
    }

    /// The front's octets, as many as the buffer was lent with.
    pub const fn octets(&mut self) -> &mut [u8] {
        self.octets
    }
}

/// One buffer of a port, lent: whoever holds it writes the payload. It goes back to
/// its port once, laid or unused, and one that is let go is lost to the port until
/// its retirement, which waits for it.
#[must_use = "a buffer that is let go is lost to its port until the installation's \
              retirement, which waits for it and never ends"]
pub trait FrameRoom {
    /// How many octets lie before the payload.
    fn front(&self) -> BeforePayload;
    /// The octets of the MPDU's room, from its first.
    fn octets(&mut self) -> &mut [u8];
}

/// The unit's MPDU does not begin where the room's does behind fronts of one length: nothing changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Elsewhere;

/// An offset among the octets of a received unit.
pub type UnitOffset = Length<{ u16::MAX as usize }>;

/// A room that takes the buffer of a received unit `H` in place of its own, so that a frame goes on
/// out of the buffer it came in, and no octet of its payload is copied.
///
/// A port whose two sides share no memory has no such room; whoever forwards asks for one by this
/// bound.
///
/// **Why a buffer may go to the receive side here.** It is a room's, and a room is lent of a free
/// buffer alone: the port settled the chain that this buffer last went in, so the hardware reads it
/// no more. A buffer that a chain holds has no room, and there is no other way across.
pub trait Exchange<H>: FrameRoom {
    /// Have `held`'s buffer, with the frame that lies in it, and leave `held` this room's own, which
    /// comes home as the unit's would have. The unit's payload begins at `payload` of its octets.
    ///
    /// The payload is not moved: it must lie where a room's of this front does.
    ///
    /// # Errors
    ///
    /// [`Elsewhere`]: it does not. The frame is copied then.
    fn exchange(&mut self, held: &mut H, payload: UnitOffset) -> Result<(), Elsewhere>;
}

/// Whether the hardware seals a frame.
///
/// It says what the Protected bit of the frame's own header says (IEEE Std 802.11-2024,
/// 9.2.4.1.9), and the engine writes both from one value: hardware that seals by the header's
/// bit asks a sealed frame's chain for its key, and there is none to give for a chain that is
/// taken for an open one.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Seal {
    /// It goes as it was laid.
    #[default]
    Open,
    /// CCMP-128: the hardware encrypts its body and puts the MIC behind it. The CCMP header
    /// lies in the frame already.
    Ccmp128,
}

impl Seal {
    /// The seal of the frames that `protection` says: the one value of the header's Protected
    /// bit.
    pub const fn of(protection: LinkProtection) -> Self {
        match protection {
            LinkProtection::Open => Self::Open,
            LinkProtection::Ccmp => Self::Ccmp128,
        }
    }
}

/// The key that a sealed chain goes under: its place among those of the interface that the
/// chain's frames were laid for.
///
/// There is no word for "none": the port asks it of a sealed chain alone
/// ([`Publish::key`]) and starts an open one by itself.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChainKey {
    /// A peer's pairwise key.
    Pairwise(PairwiseAt),
    /// A group key.
    Group(GroupAt),
}

/// A frame as the engine lays it in a buffer that came back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Laying<R, const BYTES: usize> {
    /// Whether the hardware seals it.
    pub seal: Seal,
    /// The engine's record of it.
    pub record: R,
    /// Its MPDU's length: the front the buffer was lent with, and the payload.
    pub length: Length<BYTES>,
}

/// What goes with a frame that lies whole in a block ([`TxPort::lay_block`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayingBlock<R> {
    /// Whether the hardware seals it.
    pub seal: Seal,
    /// The engine's record of it.
    pub record: R,
}

/// Why a frame was not laid. Its buffer is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotLaid<T> {
    /// The buffer was for nobody any more ([`TxPort::disown`]).
    Disowned,
    /// The engine refused the frame.
    Refused(T),
}

/// A PPDU of a publication, with what the engine gives it: a single
/// MPDU's `S` or an aggregate's `A`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ppdu<S, A> {
    /// The oldest frame alone.
    Single(S),
    /// The oldest frames, as many as join, as one aggregate.
    Aggregate(A),
}

/// Whether a frame joins an aggregate.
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
    /// Nothing went: the queue holds no frame, or the publication chose
    /// none for its head.
    Nothing,
    /// The queue's hardware queue has a chain out: nothing went; its
    /// settlement comes first.
    Busy,
}

/// What making a chain ready did ([`TxPort::prepare`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prepared {
    /// It is ready behind the chain that its hardware queue has out.
    Ready,
    /// None is: nothing of the queue waits, or the publication chose none for its head.
    Nothing,
    /// Its hardware queue has no chain out: there is nothing to be ready behind, and a publication
    /// may go.
    Free,
}

/// A chain as its records tell of it: the oldest frame of it and the youngest, which is the same of
/// a chain of one.
#[derive(Debug)]
pub struct Frames<'f, Q, R> {
    /// The queue it is of.
    pub queue: Q,
    /// The record of its first frame.
    pub head: &'f R,
    /// The record of its last.
    pub last: &'f R,
    /// How many it has.
    pub count: ChainLength,
}

/// A ready chain and the one ahead of it, which was delivered: what the engine decides by whether
/// the ready one goes ([`TxPort::settle`]).
#[derive(Debug)]
pub struct Behind<'f, Q, R, S> {
    /// The chain that ended, none of its records settled yet.
    pub ended: Frames<'f, Q, R>,
    /// What went of it and how it ended.
    pub sent: &'f S,
    /// The chain that is ready.
    pub ready: Frames<'f, Q, R>,
}

/// What a ready chain starts with: of the moment it goes, and not of the one it was made ready at.
#[derive(Debug)]
pub struct Start<K> {
    /// Its category's AIFSN and the backoff drawn for this start.
    pub contention: crate::Contention<K>,
    /// The time its frames have left to live, as of [`Publish::lifetime`].
    pub lifetime: crate::RemainingLifetime,
}

/// The engine's publication of one queue's head, asked of the records in
/// their order: the head's chooses the PPDU, each next one of an aggregate
/// whether it joins, and the queue's category its contention, of a port
/// whose capabilities are `K`. Its rates are of the call `'c`
/// ([`PortRates::on_channel`](crate::PortRates::on_channel)), and the port keeps none of them.
///
/// **A chain is of one seal.** The port compares the seals its frames were laid with
/// ([`Laying::seal`]) and offers only those of the head's: a frame of another ends the chain
/// before it, and the publication is not asked about it.
///
/// Of a chain that is made ready ([`TxPort::prepare`]) the port asks neither the contention nor the
/// lifetime: they are of its start ([`Start`]).
pub trait Publish<'c, R, K> {
    /// The PPDU the frame of `head` begins, `next` the record of the frame
    /// after it in its queue, if one is laid with the same seal; `None`: nothing goes.
    fn first(
        &mut self,
        head: &R,
        next: Option<&R>,
    ) -> Option<Ppdu<SinglePpdu<'c, K>, AggregatePpdu<'c, K>>>;
    /// Whether the frame of `next`, after those that joined, joins the
    /// aggregate.
    ///
    /// **A frame to which the answer is yes is in the chain that starts.** The port asks this of
    /// no frame that it would then leave out, and starts no chain without one that joined: the
    /// publication counts the chain's length by its own answers, and [`Self::protection`] goes
    /// by that length.
    fn joins(&mut self, next: &R) -> Joins;
    /// The control exchange that goes ahead of the chain. The port asks it once, as it starts the
    /// chain, after the last frame joined, and never when nothing goes: how long the PPDU lasts
    /// is known by then, and what goes ahead of it may hang on that.
    fn protection(&mut self) -> crate::Protection;
    /// The key that seals the chain, of the record of its `head`: the one that the frame's
    /// packet number was drawn of, whatever key its peer or group has now. The port asks it once,
    /// as it starts a chain whose head is sealed, and never of an open one.
    fn key(&mut self, head: &R) -> ChainKey;
    /// The contention the chain starts with: its category's AIFSN and a
    /// backoff drawn for this start. The port asks it once, as
    /// it starts the chain, and never when nothing goes or the queue is
    /// busy: one draw a start.
    fn contention(&mut self) -> crate::Contention<K>;
    /// The time the chain's frames, `head` and then `rest` in their order,
    /// have left to live: the largest remaining lifetime among them. The
    /// port asks it once, with the contention, as it starts the chain.
    fn lifetime<'r>(
        &mut self,
        head: &'r R,
        rest: impl Iterator<Item = &'r R>,
    ) -> crate::RemainingLifetime
    where
        R: 'r;
}

/// What the peer did with one frame of an ended chain, as the engine's
/// settlement decides it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// It leaves its queue: acknowledged, or given up.
    Leaves,
    /// It stays at its queue's front, marked Retry.
    Kept,
}

/// An ended chain as it went, and what the hardware
/// observed of its end, a single's evidence `K` or an aggregate's `B`, the
/// air's denial `D`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent<K, B, D> {
    /// A single MPDU went.
    Single {
        /// What went.
        went: SingleWent,
        /// How it ended.
        outcome: SingleOutcome<K, D>,
    },
    /// An aggregate went. Which of its frames were acknowledged the engine
    /// reads from the BlockAck's report by their sequence numbers, which
    /// its records hold.
    Aggregate {
        /// What went.
        went: AggregateWent,
        /// How it ended.
        outcome: AggregateOutcome<B, D>,
    },
}

impl<K, B, D> Sent<K, B, D> {
    /// Whether the receiver answered for it: a single's acknowledgement, or a BlockAck, whatever that
    /// says of the frames.
    #[must_use]
    pub const fn answered(&self) -> bool {
        match self {
            Self::Single { outcome, .. } => {
                matches!(
                    outcome,
                    crate::TxOutcome::Ended(crate::SingleEnd::Delivered(_))
                )
            }
            Self::Aggregate { outcome, .. } => matches!(
                outcome,
                crate::TxOutcome::Ended(crate::AggregateEnd::Delivered { .. })
            ),
        }
    }
}

/// The engine's settlement of one ended chain, made from the chain's
/// logical queue, its publication and the hardware's observation before any
/// frame is asked about.
pub trait Settlement<R> {
    /// The next frame of the chain, oldest first. Its record is lent: a
    /// frame [`Delivery::Kept`] rests in its queue with what the settlement
    /// wrote in it (its attempts).
    fn frame(&mut self, record: &mut R) -> Delivery;
    /// The next frame of a chain that was delivered whole and behind which a ready one went: it
    /// leaves its queue. Nothing is asked, since a frame that stayed would lie before frames on the
    /// air.
    fn left(&mut self, record: &mut R);
    /// Mark the MPDU of a frame [`Delivery::Kept`] for its next send: its
    /// Retry bit set (IEEE Std 802.11-2024, 9.2.4.1.6), in `mpdu`, its
    /// bytes, of the length it was laid with, which stays.
    fn retry(&mut self, record: &R, mpdu: &mut [u8]);
}

/// A hardware queue's air, as a read of it answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HardwareIs {
    /// No chain out: a publication may go.
    Free,
    /// A chain is out until its settlement, whether the air has it still or has
    /// ended it: only [`TxPort::settle`] asks the hardware for an end.
    Out,
}

/// A logical queue now, read at once: the frames laid in its list and the
/// chain out of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueNow<const FRAMES: usize> {
    /// The buffers lent for the queue's next frames, not come back.
    pub lent: Length<FRAMES>,
    /// The frames in the queue's list, the chain out's among them.
    pub laid: Length<FRAMES>,
    /// The frames of the chain out of this queue, at its list's head until
    /// its settlement; zero while no chain is out or the chain out is
    /// another queue's.
    pub out: ChainLength,
}

impl<const FRAMES: usize> QueueNow<FRAMES> {
    /// The frames that wait: those of the list not in the chain out.
    #[must_use]
    #[optimize(speed)] pub const fn waiting(self) -> Length<FRAMES> {
        self.laid.less(self.out)
    }
}

/// The types of a port's transmit side.
pub trait TxTypes {
    /// One of its buffers, lent.
    type Room: FrameRoom;
    /// One of its buffers, lent for no queue: whoever encodes a frame whole holds it from one
    /// frame to the next. Its front is empty, since the MPDU begins at its first octet. A type of
    /// its own, so that neither loan is taken for the other.
    type Block: FrameRoom + 'static;
    /// The evidence of a single's acknowledgement.
    type Ack;
    /// The evidence of an aggregate's BlockAck.
    type BlockAck;
    /// The air's denial.
    type Denial;
}

/// An ended chain of the port `P`, as [`TxPort::settle`] tells it.
pub type SentOf<P> = Sent<<P as TxTypes>::Ack, <P as TxTypes>::BlockAck, <P as TxTypes>::Denial>;

/// The transmit side of a port: frames of the engine's logical queues `Q`,
/// each with the engine's record `R`, in `FRAMES` buffers of `BYTES` bytes,
/// sent as the engine's publications at rates of the port's capabilities `K`.
///
/// The radio's stop ends each chain on the air, its outcome
/// [`Indeterminate`](crate::TxOutcome::Indeterminate) with
/// [`Aborted`](crate::IndeterminateCause::Aborted), and drops no frame: the
/// engine settles those chains and withdraws what rests, and so accounts
/// for every frame it laid.
pub trait TxPort<
    Q: TxQueue,
    R: Copy,
    K: Ieee80211Capabilities,
    const BYTES: usize,
    const FRAMES: usize,
>: TxTypes
{
    /// Lend a free buffer for the next frame of `queue`, whose front is `front`
    /// long. It counts for the queue ([`QueueNow::lent`]) until it comes back.
    ///
    /// # Errors
    ///
    /// [`NoBuffer`]: none is free.
    fn lend(&mut self, queue: Q::Lent, front: FrontLength) -> Result<Self::Room, NoBuffer>;

    /// `room` came back with its payload written: lay its frame, of the interface `I`, at the tail
    /// of the queue it was lent for. `write` is given that queue and the front of the length that the buffer was
    /// lent with ([`Front`]): it writes its own octets over it and answers the frame.
    ///
    /// The front's length is one value, the lending's: a link's front stands for the
    /// link's life, and a link that ended has disowned its buffers.
    ///
    /// # Errors
    ///
    /// [`NotLaid`]: the buffer is free. `write` is not called for one that nobody
    /// owns.
    fn lay<I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(Q::Lent, Front<'_>) -> Result<Laying<R, BYTES>, T>,
    ) -> Result<(), NotLaid<T>>;

    /// `room` came back unused: it is free.
    fn unused(&mut self, room: Self::Room);

    /// The buffers lent for a queue's frames and not come back, of every queue, and the disowned
    /// among them. A block is none ([`Self::lend_block`]).
    fn rooms_out(&self) -> Length<FRAMES>;

    /// The buffers that are free: neither lent, for a queue or as a block, nor laid, in a list or a
    /// chain.
    fn buffers_free(&self) -> Length<FRAMES>;

    /// The buffers lent for `queue` are nobody's from now on: each is free as it comes
    /// back, and its frame is not laid. The queue begins anew, with nothing lent.
    fn disown(&mut self, queue: Q::Lent);

    /// Lend a free buffer for a frame that somebody encodes whole, for no queue yet: `lay_block`
    /// names it. It is nobody's from the first, so nothing disowns it, and it counts for no
    /// queue and not among [`Self::rooms_out`]. The installation's retirement does not wait for it:
    /// it is its holder's, in the next one too.
    ///
    /// # Errors
    ///
    /// [`NoBuffer`]: none is free.
    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer>;

    /// `block` came back with an MPDU of `length` in it: lay it, of the interface `I`, at the
    /// tail of `queue`. `write` is given the MPDU's octets, numbers it and answers what goes with
    /// it.
    ///
    /// # Errors
    ///
    /// What `write` refused with: nothing is laid, and the buffer is free.
    fn lay_block<I: InterfaceRole, T>(
        &mut self,
        queue: Q,
        block: Self::Block,
        length: Length<BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<R>, T>,
    ) -> Result<(), T>;

    /// `block` came back unused: it is free.
    fn block_unused(&mut self, block: Self::Block);

    /// Send the frames at the head of `queue` as `publication` chooses: the
    /// head's record names the PPDU, and an aggregate takes each next frame
    /// while it joins, in their order.
    /// The chain starts with the contention the publication gives it, asked
    /// once as it starts.
    fn publish<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Published;

    /// Make the next chain of `queue` ready behind the one that its hardware queue has out, whichever
    /// queue that one is of: the publication is asked as in [`Self::publish`], of the frames that
    /// wait. It goes in [`Self::settle`] or not at all. A chain that was ready there before is none.
    ///
    /// **Nothing has left, and no record changes.** Its frames wait as they did: they are counted
    /// ([`QueueNow::waiting`]), and what withdraws or rewrites one of them takes the ready chain back
    /// first, by itself.
    fn prepare<'c>(&mut self, queue: Q, publication: &mut impl Publish<'c, R, K>) -> Prepared;

    /// The queue whose chain is ready on the hardware queue of `contender`.
    fn ready(&self, contender: TxContender) -> Option<Q>;

    /// The chain that is ready on the hardware queue of `contender` is none: its frames wait, and are
    /// published anew. It is never refused, and nothing is lost by it.
    fn unprepare(&mut self, contender: TxContender);

    /// Settle one ended chain, of any hardware queue: `ended` is given the
    /// logical queue it went from, the chain as it went, and makes the
    /// settlement; each frame of the chain is asked of it in order, one
    /// that leaves goes with its record, one kept stays at
    /// its queue's front, marked Retry. The settlement comes back; `None`
    /// while no chain ended, and `ended` is not called.
    ///
    /// **A chain that is ready behind it goes first, where `next` says how.** `next` is asked once, of a
    /// chain that was delivered with a ready one behind it, when all that the hardware says of the end
    /// is read: the start writes over it. `next` answers for this, that **each frame of the ended chain
    /// was acknowledged**: they all leave ([`Settlement::left`]). Where it answers none, and behind any
    /// other end, the ready chain is none.
    fn settle<T: Settlement<R>>(
        &mut self,
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<K>>,
        ended: impl FnOnce(Q, SentOf<Self>) -> T,
    ) -> Option<T>;

    /// The queues that hold something: a frame, laid or in the chain out, or a buffer lent for one.
    /// Of any other [`Self::queue`] answers zeros. It is what the port's lists say of themselves, so that
    /// nobody asks every queue for the one that has work. It is lent and not given: a port that keeps
    /// the set answers a reference to it.
    fn held(&self) -> impl Deref<Target = Q::Set>;

    /// The frames `queue` holds and those of its chain out, at once and
    /// changing nothing.
    fn queue(&self, queue: Q) -> QueueNow<FRAMES>;

    /// The air of `contender`'s hardware queue, whichever queue its chain is of, another
    /// contender's on the same hardware queue too, changing nothing.
    fn air(&self, contender: TxContender) -> HardwareIs;

    /// Withdraw the oldest frame of `queue` that waits: its record. `None`:
    /// none waits. What the hardware reads is not touched, the frames of a
    /// chain out: so it is never refused, also while one is on the air.
    fn withdraw(&mut self, queue: Q) -> Option<R>;

    /// Lend each frame of `queue` that waits, behind the chain out of it, oldest
    /// first, to `write`: its record and its MPDU, of the length it was laid
    /// with, which stays, as its seal does. It is for a frame that goes on under another key,
    /// whose packet number it takes: the record is written with it, since the chain's key is
    /// told of it ([`Publish::key`]). What the hardware reads is not touched, the
    /// frames of a chain out: so it is never refused, whatever is on the air.
    fn rewrite(&mut self, queue: Q, write: impl FnMut(&mut R, &mut [u8]));

    /// Lend the first of those alone, as [`Self::rewrite`] lends each; nothing where none waits.
    fn rewrite_head(&mut self, queue: Q, write: impl FnOnce(&mut R, &mut [u8]));
}
