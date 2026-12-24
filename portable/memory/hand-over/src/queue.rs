//! Audited bounded SPSC ownership transfer.
//!
//! The queue moves affine values between one producer and one consumer. It is
//! intentionally executor-agnostic: higher layers may wrap its non-blocking
//! endpoints in their own wake and telemetry policy without reopening unsafe
//! slot access.
//!
//! A take moves a value out and leaves its octets in the cell until the next one lies there, where
//! no destructor reaches them. So a secret is no value of a queue: it crosses as the handle of the
//! place that it lies in (`oer_portable_memory_placement::Occupied`), and who reads it erases it
//! there.

use core::{
    cell::{Cell, UnsafeCell},
    marker::PhantomData,
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::AtomicUsize,
};

use crate::word::Word;

/// Full value returned when a bounded SPSC publication finds no free slot.
#[derive(Debug)]
pub struct AffineSpscTrySendError<T>(pub T);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AffineSpscTryReceiveError {
    Empty,
}

/// Storage for one bounded single-producer/single-consumer stream.
///
/// Endpoint uniqueness is proved by the exclusive storage borrow, including
/// across lifecycle transitions. Move the receiver itself to the next phase:
/// a producer cannot manufacture another receiver.
///
/// ```compile_fail,E0499
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// let mut queue = AffineSpscQueue::<u8, 2>::new();
/// let (first, consumer) = queue.split();
/// let second = queue.split();
/// first.try_send(1).unwrap();
/// ```
///
/// Capacity checks run at compile time even in an ordinary function call.
///
/// ```compile_fail,E0080
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// let queue = AffineSpscQueue::<u8, 0>::new();
/// ```
///
/// ```compile_fail,E0080
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// let queue = AffineSpscQueue::<(), { usize::MAX / 2 + 1 }>::new();
/// ```
///
/// A value crosses with its queue, so one that may not leave its context keeps
/// the queue there, and with it both ends:
///
/// ```compile_fail,E0277
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// fn shared(_: impl Sync) {}
/// shared(AffineSpscQueue::<*const u8, 1>::new());
/// ```
///
/// ```
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// fn shared(_: impl Sync) {}
/// shared(AffineSpscQueue::<u8, 1>::new());
/// ```
///
/// `W` is what the two cursors lie in ([`Word`]): an atomic word for ends that
/// preempt each other, or a cell for two that are in one context.
pub struct AffineSpscQueue<T, const DEPTH: usize, W: Word = AtomicUsize> {
    values: [UnsafeCell<MaybeUninit<T>>; DEPTH],
    producer: W,
    consumer: W,
}

#[expect(
    unsafe_code,
    reason = "bounded SPSC cursor ownership serializes every value slot"
)]
// SAFETY: a word that is not `Sync`, a cell, leaves the queue so: both its ends are
// of one context. With one that is, an atomic word (`Word` is nobody else's to
// write), each slot has exactly one producer context before its Release publication
// and exactly one consumer after the matching Acquire load. The consumer's
// Release cursor prevents reuse until the affine value has moved out.
// Short local endpoint loans suspend the original endpoint. A local producer
// loan is copyable only within its context and offers synchronous publication,
// with no reservation that could overlap another local copy's publication.
unsafe impl<T: Send, const DEPTH: usize, W: Word + Sync> Sync for AffineSpscQueue<T, DEPTH, W> {}

impl<T, const DEPTH: usize> AffineSpscQueue<T, DEPTH> {
    /// An empty queue between contexts that may preempt each other.
    pub const fn new() -> Self {
        Self::of_words()
    }
}

impl<T, const DEPTH: usize, W: Word> AffineSpscQueue<T, DEPTH, W> {
    /// The queue's depth, not zero: its one statement of the lower bound.
    const SLOTS: NonZeroUsize = match NonZeroUsize::new(DEPTH) {
        Some(depth) => depth,
        None => panic!("a queue has at least one slot"),
    };

    const fn check_capacity() {
        const {
            let _ = Self::SLOTS;
            if DEPTH > usize::MAX / 2 {
                panic!("affine SPSC cursor domain must fit usize");
            }
        }
    }

    /// An empty queue, its cursors in words of `W`.
    pub const fn of_words() -> Self {
        Self::check_capacity();
        Self {
            values: [const { UnsafeCell::new(MaybeUninit::uninit()) }; DEPTH],
            producer: W::ZERO,
            consumer: W::ZERO,
        }
    }

    /// Exclusively borrow the storage to grant its sole endpoint pair.
    /// Both endpoints retain this borrow: another split cannot overlap them.
    /// Values left by an earlier pair stay owned by the queue and are received
    /// by the next consumer in their original order.
    pub fn split(
        &mut self,
    ) -> (
        AffineSpscSender<'_, T, DEPTH, W>,
        AffineSpscReceiver<'_, T, DEPTH, W>,
    ) {
        (
            AffineSpscSender {
                queue: self,
                _not_sync: PhantomData,
            },
            AffineSpscReceiver {
                queue: self,
                _not_sync: PhantomData,
            },
        )
    }

    fn len(&self) -> usize {
        // The length is a snapshot that decides no access to a slot;
        // `vacant_slot` and `try_receive` take their own looks.
        let consumer = self.consumer.theirs();
        let producer = self.producer.theirs();
        Self::cursor_distance(consumer, producer).min(DEPTH)
    }

    const fn cursor_distance(consumer: usize, producer: usize) -> usize {
        // Both cursors are below `2 * DEPTH`, which fits `usize`
        // (`check_capacity`): no operation here wraps.
        if producer >= consumer {
            producer.wrapping_sub(consumer)
        } else {
            DEPTH
                .wrapping_mul(2)
                .wrapping_sub(consumer.wrapping_sub(producer))
        }
    }

    /// The cell a cursor position names: the cursor's residue by `DEPTH`.
    fn slot(&self, cursor: usize) -> &UnsafeCell<MaybeUninit<T>> {
        oer_portable_values_bounded::Index::<DEPTH>::residue(cursor).entry(&self.values)
    }

    const fn advance(cursor: usize) -> usize {
        // A cursor is below `2 * DEPTH`, which fits `usize`
        // (`check_capacity`): neither operation wraps.
        let next = cursor.wrapping_add(1);
        if next == DEPTH.wrapping_mul(2) {
            0
        } else {
            next
        }
    }

    fn vacant_slot(&self) -> Option<AffineSpscSendPermit<'_, T, DEPTH, W>> {
        let producer = self.producer.own();
        // The slot this cursor frees was read before this side writes it.
        let consumer = self.consumer.theirs();
        if Self::cursor_distance(consumer, producer) >= DEPTH {
            return None;
        }
        Some(AffineSpscSendPermit {
            queue: self,
            producer,
            _not_sync: PhantomData,
        })
    }

    #[inline]
    fn try_send(&self, value: T) -> Result<(), AffineSpscTrySendError<T>> {
        let Some(permit) = self.vacant_slot() else {
            return Err(AffineSpscTrySendError(value));
        };
        permit.send(value);
        Ok(())
    }

    #[inline]
    fn try_receive(&self) -> Result<T, AffineSpscTryReceiveError> {
        let consumer = self.consumer.own();
        // The slot this cursor passed was written before this side reads it.
        let producer = self.producer.theirs();
        if consumer == producer {
            return Err(AffineSpscTryReceiveError::Empty);
        }
        #[expect(
            unsafe_code,
            reason = "the single consumer owns this published SPSC slot"
        )]
        // SAFETY: only the consumer reaches a published slot, and the
        // producer writes it again only after the cursor below moves on.
        let slot = unsafe { &*self.slot(consumer).get() };
        #[expect(
            unsafe_code,
            reason = "the producer's Release cursor published this slot's value"
        )]
        // SAFETY: the producer's Release cursor initialized this slot, and
        // only the consumer moves its affine value out before returning it.
        let value = unsafe { slot.assume_init_read() };
        // The read of the slot above comes before it.
        self.consumer.publish(Self::advance(consumer));
        Ok(value)
    }

    /// Drop every value still in the queue: no endpoint exists, the
    /// exclusive borrow proves it. The queue is empty after.
    fn drain(&mut self) {
        let mut consumer = *self.consumer.alone();
        let producer = *self.producer.alone();
        while consumer != producer {
            #[expect(
                unsafe_code,
                reason = "the drain releases every still-published affine value"
            )]
            // SAFETY: exclusive queue ownership proves no endpoint exists, so
            // this reference to the slot is the only one.
            let slot = unsafe { &mut *self.slot(consumer).get() };
            #[expect(
                unsafe_code,
                reason = "a cursor-visible slot holds one published affine value"
            )]
            // SAFETY: every cursor-visible slot still contains one initialized
            // value, dropped once here.
            unsafe {
                slot.assume_init_drop();
            }
            consumer = Self::advance(consumer);
        }
        *self.consumer.alone() = producer;
    }

    /// Write `value` in the cell the producer's cursor `producer` names and
    /// publish it: the one write of a cell, for both ways a sender has to
    /// a vacant one.
    fn publish(&self, producer: usize, value: T) {
        #[expect(
            unsafe_code,
            reason = "the sole producer writes a cell proven vacant, by its permit, by the tickets' count or by the exchange's turn"
        )]
        // SAFETY: the cell at `producer` is vacant and no other context
        // writes it, by one of two proofs.
        // - A permit: `vacant_slot`'s Acquire load of the consumer's cursor
        //   saw the cell's prior read complete, and the producer stays
        //   borrowed by the permit until this write.
        // - A circulation's ticket (`circulation.rs`): its brand is one
        //   grant's, unique to the circulation, and the grant's split minted
        //   `DEPTH` tickets. A ticket has one holder, so it is a value's in
        //   this queue, one of its two, or outside it. The sender holds one, so
        //   among the `DEPTH` cells written before this one some ticket went
        //   twice, and its second send came after its receive from this queue,
        //   which came after the receive of the cell written `DEPTH` sends
        //   ago, this one: that read happened before this write. What carried
        //   the ticket from the receive to this sender, the other queue, orders
        //   the two. The sender's end is the producer's sole one.
        // - An exchange's turn (`exchange.rs`): its place has one cell, and the
        //   end that writes it exists only once the value before was received:
        //   the asking end comes back with the answer to its last question,
        //   which was sent after that question's receive, and a reply is made
        //   by the receive of a question asked after the last answer's. What an
        //   earlier pair of ends left is received by the split. That receive
        //   happened before this write, by the other place's own hand-over.
        // The consumer can only free more cells before the Release below.
        unsafe {
            (*self.slot(producer).get()).write(value);
        }
        // The write of the slot above comes before it.
        self.producer.publish(Self::advance(producer));
    }
}

impl<T, const DEPTH: usize> Default for AffineSpscQueue<T, DEPTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const DEPTH: usize, W: Word> Drop for AffineSpscQueue<T, DEPTH, W> {
    fn drop(&mut self) {
        self.drain();
    }
}

/// The only producer endpoint for one [`AffineSpscQueue`] ownership epoch.
pub struct AffineSpscSender<'queue, T, const DEPTH: usize, W: Word = AtomicUsize> {
    queue: &'queue AffineSpscQueue<T, DEPTH, W>,
    // Moving the endpoint is valid, but safe code must not share one endpoint
    // between concurrent producers and violate the SPSC cursor proof.
    _not_sync: PhantomData<Cell<()>>,
}

impl<T, const DEPTH: usize, W: Word> AffineSpscSender<'_, T, DEPTH, W> {
    #[inline]
    pub fn try_send(&self, value: T) -> Result<(), AffineSpscTrySendError<T>> {
        self.queue.try_send(value)
    }

    /// Reserve one vacant cell, exclusively borrowing the producer until
    /// the permit is sent or dropped. A full queue returns that same borrow,
    /// allowing a readiness future to keep its sole producer registration.
    /// Neither refusal nor dropping a permit advances the producer cursor.
    ///
    /// ```compile_fail,E0502
    /// use oer_portable_memory_hand_over::AffineSpscQueue;
    /// let mut queue = AffineSpscQueue::<u8, 1>::new();
    /// let (mut sender, receiver) = queue.split();
    /// let permit = sender.try_reserve().ok().unwrap();
    /// sender.try_send(1).unwrap();
    /// permit.send(2);
    /// ```
    ///
    /// ```
    /// use oer_portable_memory_hand_over::AffineSpscQueue;
    /// let mut queue = AffineSpscQueue::<u8, 1>::new();
    /// let (mut sender, receiver) = queue.split();
    /// sender.try_reserve().ok().unwrap().send(1);
    /// assert_eq!(receiver.try_receive(), Ok(1));
    /// ```
    pub fn try_reserve(&mut self) -> Result<AffineSpscSendPermit<'_, T, DEPTH, W>, &mut Self> {
        match self.queue.vacant_slot() {
            Some(permit) => Ok(permit),
            None => Err(self),
        }
    }

    /// Send without asking whether the cell is vacant: the exchange's, whose ends'
    /// turns keep it so ([`AffineSpscQueue::publish`] has the argument).
    pub(crate) fn send_in_turn(&self, value: T) {
        self.queue.publish(self.queue.producer.own(), value);
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn free_capacity(&self) -> usize {
        DEPTH.saturating_sub(self.len())
    }
}

/// Exclusive right to publish one value into a proven vacant SPSC cell.
///
/// The producer endpoint remains borrowed; the consumer can only free more
/// cells. Dropping an unused permit leaves the cursor and capacity unchanged.
#[must_use = "send a value or drop the permit to release the producer borrow"]
pub struct AffineSpscSendPermit<'sender, T, const DEPTH: usize, W: Word = AtomicUsize> {
    queue: &'sender AffineSpscQueue<T, DEPTH, W>,
    producer: usize,
    _not_sync: PhantomData<Cell<()>>,
}

impl<T, const DEPTH: usize, W: Word> AffineSpscSendPermit<'_, T, DEPTH, W> {
    /// Publish into the reserved cell, transferring the complete owner.
    pub fn send(self, value: T) {
        self.queue.publish(self.producer, value);
    }
}

/// The only consumer endpoint for one [`AffineSpscQueue`] ownership epoch.
pub struct AffineSpscReceiver<'queue, T, const DEPTH: usize, W: Word = AtomicUsize> {
    queue: &'queue AffineSpscQueue<T, DEPTH, W>,
    // Moving the endpoint is valid, but safe code must not share one endpoint
    // between concurrent consumers and violate the SPSC cursor proof.
    _not_sync: PhantomData<Cell<()>>,
}

impl<T, const DEPTH: usize, W: Word> AffineSpscReceiver<'_, T, DEPTH, W> {
    #[inline]
    pub fn try_receive(&self) -> Result<T, AffineSpscTryReceiveError> {
        self.queue.try_receive()
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

mod circulation;

pub use circulation::{
    Circulating, Circulation, CirculationRaise, CirculationReceive, CirculationSend,
    CirculationTake, Ends, Grant, Ticket, Whole, generation,
};

#[cfg(test)]
mod tests;
