//! The transmit side as the engine sees it (`tasks/712`): its calls, with
//! the engine's logical queue `Q`, its record `R` and its publications, a
//! single's `S` and an aggregate's `A`.
//!
//! The buffers, their book and the hardware queues are the port's side.
//! The engine lays a frame (it writes the bytes it is lent for the call),
//! publishes the frames at a queue's head, settles each chain that ended
//! and withdraws, or writes what waits again for another key; it sees no buffer, handle, index or view. A record is
//! the engine's: the port carries it and gives it back, and never reads it.
//! A publication is the engine's too: the port gives it to its hardware as
//! the rate and the format of the PPDU, carries it with the chain and gives
//! it back with the chain's end, so that the engine keeps nothing of what
//! is on the air.

use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

use crate::{AggregateOutcome, ChainLength, InterfaceRole, SingleOutcome};

/// A logical queue of the engine: the frames of one lie in one list, in the
/// order they were laid, and wait for no other queue's.
pub trait TxQueue: Copy + Eq {
    /// The access category its frames contend in, which names its hardware
    /// queue.
    fn category(self) -> WmmAccessCategory;
}

/// A logical queue as one of `QUEUES`: what a port keeps its lists by.
pub trait TxQueuePlace<const QUEUES: usize>: TxQueue {
    /// Its place, which no other queue has.
    fn place(self) -> Index<QUEUES>;
}

/// An engine with one queue an access category.
impl TxQueue for WmmAccessCategory {
    fn category(self) -> WmmAccessCategory {
        self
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

/// No buffer is free: nothing was laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoBuffer;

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

/// The engine's publication of one queue's head, asked of the records in
/// their order: the head's chooses the PPDU, each next one of an aggregate
/// whether it joins, and the queue's category its contention, of a port
/// whose capabilities are `K`.
pub trait Publish<R, S, A, K> {
    /// The PPDU the frame of `head` begins, `next` the record of the frame
    /// after it in its queue, if one is laid; `None`: nothing goes.
    fn first(&mut self, head: &R, next: Option<&R>) -> Option<Ppdu<S, A>>;
    /// Whether the frame of `next`, after those that joined, joins the
    /// aggregate.
    fn joins(&mut self, next: &R) -> Joins;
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

/// An ended chain as it went: its publication and what the hardware
/// observed of its end, a single's evidence `K` or an aggregate's `B`, the
/// air's denial `D`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent<S, A, K, B, D> {
    /// A single MPDU went.
    Single {
        /// Its publication.
        plan: S,
        /// How it ended.
        outcome: SingleOutcome<K, D>,
    },
    /// An aggregate went. Which of its frames were acknowledged the engine
    /// reads from the BlockAck's report by their sequence numbers, which
    /// its records hold.
    Aggregate {
        /// Its publication.
        plan: A,
        /// How it ended.
        outcome: AggregateOutcome<B, D>,
    },
}

/// The engine's settlement of one ended chain, made from the chain's
/// logical queue, its publication and the hardware's observation before any
/// frame is asked about.
pub trait Settlement<R> {
    /// The next frame of the chain, oldest first. Its record is lent: a
    /// frame [`Delivery::Kept`] rests in its queue with what the settlement
    /// wrote in it (its attempts).
    fn frame(&mut self, record: &mut R) -> Delivery;
    /// Mark the MPDU of a frame [`Delivery::Kept`] for its next send: its
    /// Retry bit set (IEEE Std 802.11-2020, 9.2.4.1.6), in `mpdu`, its
    /// bytes.
    fn retry(&mut self, record: &R, mpdu: &mut [u8]);
}

/// The hardware queue of a queue's category has a chain out, this queue's or
/// another's, which is settled first: the frames that wait may be written once
/// the hardware queue is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueBusy;

/// A hardware queue's air, as a read of it answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HardwareIs {
    /// No chain out: a publication may go.
    Free,
    /// A chain is on the air.
    Sending,
    /// A chain ended: its settlement comes first.
    Ended,
}

/// A logical queue now, read at once: the frames laid in its list and the
/// chain out of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueNow<const FRAMES: usize> {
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
    pub const fn waiting(self) -> Length<FRAMES> {
        self.laid.less(self.out)
    }
}

/// The types of a port's transmit side.
pub trait TxTypes {
    /// The link of the interface `I` a frame is laid for: it names the
    /// interface the frame goes as and whether a key protects it.
    type Link<I: InterfaceRole>;
    /// The evidence of a single's acknowledgement.
    type Ack;
    /// The evidence of an aggregate's BlockAck.
    type BlockAck;
    /// The air's denial.
    type Denial;
}

/// An ended chain of the port `P`, as [`TxPort::settle`] tells it.
pub type SentOf<P, S, A> =
    Sent<S, A, <P as TxTypes>::Ack, <P as TxTypes>::BlockAck, <P as TxTypes>::Denial>;

/// The transmit side of a port: frames of the engine's logical queues `Q`,
/// each with the engine's record `R`, in `FRAMES` buffers of `BYTES` bytes,
/// sent as the engine's publications, a single's `S` or an aggregate's
/// `A`.
///
/// The radio's stop ends each chain on the air, its outcome
/// [`Indeterminate`](crate::TxOutcome::Indeterminate) with
/// [`Aborted`](crate::IndeterminateCause::Aborted), and drops no frame: the
/// engine settles those chains and withdraws what rests, and so accounts
/// for every frame it laid.
pub trait TxPort<Q: TxQueue, R: Copy, S: Copy, A: Copy, const BYTES: usize, const FRAMES: usize>:
    TxTypes
{
    /// Lay a frame of `link` at the tail of `queue`: `write` writes its
    /// MPDU into the buffer it is lent for the call and answers its length.
    ///
    /// # Errors
    ///
    /// [`NoBuffer`]: nothing written, `write` not called.
    fn lay<I: InterfaceRole>(
        &mut self,
        queue: Q,
        link: &Self::Link<I>,
        record: R,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Result<(), NoBuffer>;

    /// Send the frames at the head of `queue` as `publication` chooses: the
    /// head's record names the PPDU, and an aggregate takes each next frame
    /// while it joins, in their order.
    /// The chain starts with the contention the publication gives it, asked
    /// once as it starts.
    fn publish<K: crate::Ieee80211Capabilities>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<R, S, A, K>,
    ) -> Published;

    /// Settle one ended chain, of any hardware queue: `ended` is given the
    /// logical queue it went from, the chain as it went, and makes the
    /// settlement; each frame of the chain is asked of it in order, one
    /// that leaves goes with its record, one kept stays at
    /// its queue's front, marked Retry. The settlement comes back; `None`
    /// while no chain ended, and `ended` is not called.
    fn settle<T: Settlement<R>>(
        &mut self,
        ended: impl FnOnce(Q, SentOf<Self, S, A>) -> T,
    ) -> Option<T>;

    /// The frames `queue` holds and those of its chain out, at once and
    /// changing nothing.
    fn queue(&self, queue: Q) -> QueueNow<FRAMES>;

    /// The air of `category`'s hardware queue, whichever queue of the
    /// category its chain is of, changing nothing.
    fn air(&self, category: WmmAccessCategory) -> HardwareIs;

    /// Withdraw the oldest frame of `queue` that waits: its record. `None`:
    /// none waits. What the hardware reads is not touched, the frames of a
    /// chain out: so it is never refused, also while one is on the air.
    fn withdraw(&mut self, queue: Q) -> Option<R>;

    /// Lend each frame of `queue`, oldest first, to `write`: its record and
    /// its MPDU, of the length it was laid with, which stays. It is for a
    /// frame that goes on under another key, whose packet number it takes.
    ///
    /// # Errors
    ///
    /// [`QueueBusy`]: nothing was lent.
    fn rewrite(&mut self, queue: Q, write: impl FnMut(&R, &mut [u8])) -> Result<(), QueueBusy>;
}
