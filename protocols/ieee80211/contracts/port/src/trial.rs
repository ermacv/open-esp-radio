//! TRIAL (tasks/701, the form of 9cad984e as read in 10e05071; not for
//! merge): the transmit side as the engine sees it, four calls with the
//! engine's logical queue `Q`, access category `C` and record `R`, and the
//! hardware's observation `O` of a chain's end.
//!
//! The buffers, their book and the hardware queues are the port's side.
//! The engine lays a frame (it writes the bytes it is lent for the call),
//! publishes a single or an aggregate, settles an access category and
//! withdraws; it sees no buffer, handle, index or view. A record is the
//! engine's: the port carries it and gives it back, and never reads it.

use oer_portable_bounded::Length;

/// No buffer is free: a frame is laid again after a settlement or a
/// withdrawal gives one back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoBuffer;

/// The PPDU a publication sends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ppdu {
    /// The oldest frame alone.
    Single,
    /// The oldest frames, as many as join, as one aggregate.
    Aggregate,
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
    /// The queue's hardware queue has a chain out: nothing went; its
    /// settlement comes first.
    Busy,
}

/// Why a settlement gave nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotSettled {
    /// The access category has no chain out.
    Free,
    /// The chain is still on the air: its end comes.
    OnAir,
    /// The hardware held the ended chain: the port's indication is raised
    /// and its stop comes.
    Held,
}

/// What the peer did with one frame of an ended chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// The peer acknowledged it: it leaves its queue.
    Acknowledged,
    /// It was not acknowledged: it stays at its queue's front, marked Retry.
    Kept,
}

/// The engine's settlement of one ended chain, made from the chain's
/// logical queue and the hardware's observation before any frame is asked
/// about.
pub trait Settlement<R> {
    /// The next frame of the chain, oldest first.
    fn frame(&mut self, record: &R) -> Delivery;
    /// Mark the MPDU of a frame [`Delivery::Kept`] for its next send: its
    /// Retry bit set (IEEE 802.11-2020 9.2.4.1.6), in `mpdu`, its bytes.
    fn retry(&mut self, record: &R, mpdu: &mut [u8]);
    /// The record of a frame [`Delivery::Acknowledged`], after it left its
    /// queue.
    fn done(&mut self, record: R);
}

/// What a withdrawal answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Withdrawn<R> {
    /// The frame left the queue: its record.
    Taken(R),
    /// No frame of the queue was chosen.
    None,
    /// The queue's hardware queue has a chain out: the acceptance point is
    /// the next free queue, after the settlement.
    Busy,
}

/// The transmit side of a port: frames of the engine's logical queues `Q`,
/// each with the engine's record `R`, in buffers of `BYTES` bytes, sent on
/// the access categories `C`; a chain's end observed as `O`.
pub trait TxPort<Q: Copy, C: Copy, R: Copy, O, const BYTES: usize> {
    /// Lay a frame at the tail of `queue`: `write` writes its bytes into
    /// the buffer it is lent for the call and answers their length.
    ///
    /// # Errors
    ///
    /// [`NoBuffer`]: nothing written, `write` not called.
    fn lay(
        &mut self,
        queue: Q,
        record: R,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Result<(), NoBuffer>;

    /// Send the oldest frames of `queue` that `decide` lets join, in their
    /// order: the first alone for a [`Ppdu::Single`].
    fn publish(&mut self, queue: Q, ppdu: Ppdu, decide: impl FnMut(&R) -> Joins) -> Published;

    /// A turn of the end of the chain out on `category`: when it ended,
    /// `ended` is given the logical queue the chain went from and the
    /// hardware's observation, and makes the settlement; each frame of the
    /// chain is asked of it in order, and one acknowledged leaves its queue,
    /// its record to [`Settlement::done`], one kept stays at its queue's
    /// front, marked Retry. The settlement comes back.
    ///
    /// # Errors
    ///
    /// [`NotSettled`]: nothing given, `ended` not called.
    fn settle<S: Settlement<R>>(
        &mut self,
        category: C,
        ended: impl FnOnce(Q, O) -> S,
    ) -> Result<S, NotSettled>;

    /// Withdraw the oldest frame of `queue` that `chosen` names.
    fn withdraw(&mut self, queue: Q, chosen: impl FnMut(&R) -> bool) -> Withdrawn<R>;
}
