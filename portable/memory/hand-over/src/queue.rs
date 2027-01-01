//! Audited bounded SPSC ownership transfer.
//!
//! The queue moves affine values between one producer and one consumer. It is
//! intentionally executor-agnostic: higher layers may wrap its non-blocking
//! endpoints in their own wake and telemetry policy without reopening unsafe
//! slot access.
//!
//! A take moves a value out and leaves its octets in the cell until the next one lies there, where
//! no destructor reaches them. So a secret is no value of a queue: it crosses in an exchange, whose takes erase
//! the cell ([`crate::exchange`]), or as the handle of the place that it lies in
//! (`oer_portable_memory_placement::Occupied`), and who reads it erases it there.

use core::{cell::Cell, marker::PhantomData, mem::MaybeUninit, num::NonZeroUsize};

use oer_portable_memory_waker::cell::{AtomicUsize, UnsafeCell};
use oer_portable_values_bounded::{Index, Length};

use zeroize::Zeroize;

use crate::word::Word;

/// Full value returned when a bounded SPSC publication finds no free slot.
#[derive(Debug)]
pub struct AffineSpscTrySendError<T>(pub T);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AffineSpscTryReceiveError {
    Empty,
}

/// Where an end of a queue of `DEPTH` cells stands in its ring: a position of twice the
/// cells, so that a full queue is not an empty one.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Cursor<const DEPTH: usize>(usize);

impl<const DEPTH: usize> Cursor<DEPTH> {
    /// The cell it names.
    #[optimize(speed)] fn cell(self) -> Index<DEPTH> {
        Index::residue(self.0)
    }

    /// The position behind it.
    #[optimize(speed)] const fn next(self) -> Self {
        // A position is below `2 * DEPTH`, which fits `usize`
        // (`check_capacity`): neither operation wraps.
        let next = self.0.wrapping_add(1);
        if next == DEPTH.wrapping_mul(2) {
            Self(0)
        } else {
            Self(next)
        }
    }

    /// The cells from it to `later`: at most all of them, as the ends keep it. Two looks
    /// of a third may see more.
    #[optimize(speed)] const fn to(self, later: Self) -> Length<DEPTH> {
        // Both are below `2 * DEPTH`, which fits `usize`
        // (`check_capacity`): no operation here wraps.
        Length::clamped(if later.0 >= self.0 {
            later.0.wrapping_sub(self.0)
        } else {
            DEPTH
                .wrapping_mul(2)
                .wrapping_sub(self.0.wrapping_sub(later.0))
        })
    }
}

/// What a take leaves in the cell behind the value that it moves out.
#[derive(Clone, Copy)]
enum Leaves {
    /// The value's octets, until the next one lies there: a queue's.
    Octets,
    /// Nothing of them: an exchange's.
    Zeroes,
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

    #[optimize(speed)] fn len(&self) -> usize {
        // The length is a snapshot that decides no access to a slot;
        // `vacant_slot` and `try_receive` take their own looks.
        let consumer = Cursor::<DEPTH>(self.consumer.theirs());
        consumer.to(Cursor(self.producer.theirs())).get()
    }

    /// Whether it has none, by the same snapshot.
    #[optimize(speed)] fn is_empty(&self) -> bool {
        self.consumer.theirs() == self.producer.theirs()
    }

    #[optimize(speed)] fn slot(&self, cursor: Cursor<DEPTH>) -> &UnsafeCell<MaybeUninit<T>> {
        cursor.cell().entry(&self.values)
    }

    #[optimize(speed)] fn vacant_slot(&self) -> Option<AffineSpscSendPermit<'_, T, DEPTH, W>> {
        let producer = Cursor(self.producer.own());
        // The slot this cursor frees was read before this side writes it.
        let consumer = Cursor(self.consumer.theirs());
        if consumer.to(producer).get() == DEPTH {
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
    #[optimize(speed)] fn try_receive(&self, leaves: Leaves) -> Result<T, AffineSpscTryReceiveError> {
        let consumer = Cursor(self.consumer.own());
        // The slot this cursor passed was written before this side reads it.
        let producer = Cursor(self.producer.theirs());
        if consumer == producer {
            return Err(AffineSpscTryReceiveError::Empty);
        }
        Ok(self.take(consumer, leaves))
    }

    /// Take the value at the consumer's cursor `consumer`, whose slot is published, and leave in its cell what
    /// `leaves` says.
    #[optimize(speed)] fn take(&self, consumer: Cursor<DEPTH>, leaves: Leaves) -> T {
        let value = self.slot(consumer).with_mut(|slot| {
            #[expect(
                unsafe_code,
                reason = "the single consumer owns this published SPSC slot"
            )]
            // SAFETY: only the consumer reaches a published slot, and the
            // producer writes it again only after the consumer's cursor moved
            // on, below. The consumer has no other reference to it: a look
            // (`look_at_next`) ends before its end is used again or spent.
            // The slot at `consumer` is published, by one of these proofs.
            // - `try_receive` saw the producer's cursor behind it.
            // - A reply (`exchange.rs`) was made by such a look, and lends the
            //   answering end. The question that it is of stays in its cell
            //   until the reply's own answer takes it: nobody else is the
            //   consumer while it lives.
            // An exchange's asker is the consumer of its questions' cell once
            // the answering end wrote that it let the question go, or that it
            // is gone: that end reaches the cell no more, before the asker
            // wrote that it took the question back, or for good. The word that
            // says whose turn it is carries the order between the two.
            let slot = unsafe { &mut *slot };
            #[expect(
                unsafe_code,
                reason = "the producer's Release cursor published this slot's value"
            )]
            // SAFETY: the producer's Release cursor initialized this slot, and
            // only the consumer moves its affine value out before returning it.
            let value = unsafe { slot.assume_init_read() };
            match leaves {
                Leaves::Octets => {}
                Leaves::Zeroes => slot.zeroize(),
            }
            value
        });
        // The read of the slot above comes before it, and so does its erasure.
        self.consumer.publish(consumer.next().0);
        value
    }

    /// Take the next value, which is there by the caller's proof
    /// ([`Self::take`]) and not by a look at the producer: an exchange's.
    fn take_next(&self) -> T {
        self.take(Cursor(self.consumer.own()), Leaves::Zeroes)
    }

    /// Lend the next value to `look`, which is there by the same proof. It stays.
    #[optimize(speed)] fn look_at_next<V>(&self, look: impl FnOnce(&T) -> V) -> V {
        self.slot(Cursor(self.consumer.own())).with(|slot| {
            #[expect(
                unsafe_code,
                reason = "the producer's Release cursor published this slot's value"
            )]
            // SAFETY: the slot is published and the consumer's alone, by the
            // proof of a reply in `take`, so the producer initialized it and
            // writes it no more. Its value is moved out only by the consumer,
            // which is here: the reply is borrowed as long as this reference is.
            // What is next (`AffineSpscNext`) saw the slot published as it was made, and has the
            // consumer's end alone since.
            let value = unsafe { &*slot.cast::<T>() };
            look(value)
        })
    }

    /// Drop every value still in the queue: no endpoint exists, the
    /// exclusive borrow proves it. The queue is empty after.
    fn drain(&mut self) {
        // What brought the borrow here brought both cursors with it.
        let mut consumer = Cursor(self.consumer.own());
        let producer = Cursor(self.producer.own());
        while consumer != producer {
            self.let_go(consumer);
            consumer = consumer.next();
        }
    }

    /// Drop the value at the consumer's cursor `consumer`, whose slot is published, where it lies. The cell
    /// is the producer's behind it, also where the value's own destructor unwinds.
    #[optimize(speed)] fn let_go(&self, consumer: Cursor<DEPTH>) {
        /// Moves the consumer's cursor on as it ends.
        struct Behind<'a, W: Word, const DEPTH: usize>(&'a W, Cursor<DEPTH>);
        impl<W: Word, const DEPTH: usize> Drop for Behind<'_, W, DEPTH> {
            #[optimize(speed)] fn drop(&mut self) {
                self.0.publish(self.1.next().0);
            }
        }
        let behind = Behind(&self.consumer, consumer);
        self.slot(consumer).with_mut(|slot| {
            #[expect(
                unsafe_code,
                reason = "the single consumer owns this published SPSC slot"
            )]
            // SAFETY: the consumer alone reaches a published slot, by the argument of `take`, and
            // has no other reference to it: a drain has the queue alone, and what is next
            // (`AffineSpscNext`) has the consumer's end alone and is used up. The producer writes the
            // slot again only after the cursor moved on, behind this.
            let slot = unsafe { &mut *slot };
            #[expect(
                unsafe_code,
                reason = "a cursor-visible slot holds one published affine value"
            )]
            // SAFETY: a cursor-visible slot contains one initialized value, and the cursor moves on
            // behind this whatever its destructor does, so it is dropped once.
            unsafe {
                slot.assume_init_drop();
            }
        });
        drop(behind);
    }

    /// Write `value` in the cell the producer's cursor `producer` names and
    /// publish it: the one write of a cell, for both ways a sender has to
    /// a vacant one.
    #[optimize(speed)] fn publish(&self, producer: Cursor<DEPTH>, value: T) {
        self.slot(producer).with_mut(|slot| {
        #[expect(
            unsafe_code,
            reason = "the sole producer writes a cell proven vacant, by its permit, by the tickets' count, by the exchange's turn or by its one value's being out"
        )]
        // SAFETY: the cell at `producer` is vacant and no other context
        // writes it, by one of these proofs.
        // - A permit: `vacant_slot`'s Acquire load of the consumer's cursor
        //   saw the cell's prior read complete, and the producer stays
        //   borrowed by the permit until this write. A waking sender's permit
        //   (`waking.rs`) borrows its whole end alone since the same look, so
        //   the producer's cursor names the cell still that was seen.
        // - A circulation's ticket (`circulation.rs`): its brand is one
        //   grant's, unique to the circulation: of a scope's fresh lifetime,
        //   or of a type whose one value the grant used up (`Single`'s
        //   contract). The grant's split minted `DEPTH` tickets.
        //   A ticket has one holder, so it is a value's in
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
        // - A lent value's way home (`lending.rs`): its cells are two queues of
        //   depth one, which the one reference to the value enters, by the
        //   filling under an exclusive borrow that ends with the cells: they
        //   are filled once. The value outside them with its ways was made by
        //   the receive of that value from one of the two, and is the only one
        //   there is until this write takes it: so both are empty, and each
        //   earlier value of the cell written here was received before that
        //   one was sent on. What carried it from that receive to this context
        //   orders them.
        // The consumer can only free more cells before the Release below.
        unsafe {
            (*slot).write(value);
        }
        });
        // The write of the slot above comes before it.
        self.producer.publish(producer.next().0);
    }

    /// Write `value` in the next cell, which is vacant by the caller's proof
    /// ([`Self::publish`]) and not by a look at the consumer.
    #[optimize(speed)] fn publish_next(&self, value: T) {
        self.publish(Cursor(self.producer.own()), value);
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
    #[optimize(speed)] pub fn try_reserve(&mut self) -> Result<AffineSpscSendPermit<'_, T, DEPTH, W>, &mut Self> {
        match self.queue.vacant_slot() {
            Some(permit) => Ok(permit),
            None => Err(self),
        }
    }

    /// Send without asking whether the cell is vacant: the exchange's, whose ends'
    /// turns keep it so ([`AffineSpscQueue::publish`] has the argument).
    pub(crate) fn send_in_turn(&self, value: T) {
        self.queue.publish_next(value);
    }

    /// Send into the cell that [`Self::try_reserve`] found vacant, with this end borrowed alone since: a waking
    /// sender's permit ([`AffineSpscQueue::publish`] has the argument).
    #[optimize(speed)] pub(crate) fn send_to_the_vacant(&self, value: T) {
        self.queue.publish_next(value);
    }

    /// Take back the value that was sent, if it is there still: the exchange's asker, whose turn it is
    /// as the consumer ([`AffineSpscQueue::take`] has the argument). Its cell is erased.
    pub(crate) fn take_back_in_turn(&self) -> Option<T> {
        self.queue.try_receive(Leaves::Zeroes).ok()
    }

    #[optimize(speed)] pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[optimize(speed)] pub fn free_capacity(&self) -> usize {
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
    producer: Cursor<DEPTH>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<T, const DEPTH: usize, W: Word> AffineSpscSendPermit<'_, T, DEPTH, W> {
    /// Publish into the reserved cell, transferring the complete owner.
    #[optimize(speed)] pub fn send(self, value: T) {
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
    #[optimize(speed)] pub fn try_receive(&self) -> Result<T, AffineSpscTryReceiveError> {
        self.queue.try_receive(Leaves::Octets)
    }

    /// The next value where it lies, if one is there. Its cell stays the consumer's until it is
    /// taken or let go.
    ///
    /// ```compile_fail,E0502
    /// use oer_portable_memory_hand_over::AffineSpscQueue;
    /// let mut queue = AffineSpscQueue::<u8, 2>::new();
    /// let (sender, mut receiver) = queue.split();
    /// sender.try_send(1).unwrap();
    /// let next = receiver.try_next().unwrap();
    /// receiver.try_receive().unwrap();
    /// next.let_go();
    /// ```
    #[optimize(speed)] pub fn try_next(&mut self) -> Option<AffineSpscNext<'_, T, DEPTH, W>> {
        (!self.queue.is_empty()).then_some(AffineSpscNext {
            queue: self.queue,
            _alone: PhantomData,
        })
    }

    /// Take the next value, if one is there, and erase its cell: the exchange's.
    pub(crate) fn try_receive_and_erase(&self) -> Option<T> {
        self.queue.try_receive(Leaves::Zeroes).ok()
    }

    /// Take the value that is there, without asking whether it is, and erase its cell: a reply's
    /// ([`AffineSpscQueue::take`] has the argument).
    pub(crate) fn receive_in_turn(&self) -> T {
        self.queue.take_next()
    }

    /// Lend it to `look`, by the same argument. It stays.
    pub(crate) fn look_in_turn<V>(&self, look: impl FnOnce(&T) -> V) -> V {
        self.queue.look_at_next(look)
    }

    #[optimize(speed)] pub fn len(&self) -> usize {
        self.queue.len()
    }

    #[optimize(speed)] pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// The next value of a queue, where it lies ([`AffineSpscReceiver::try_next`]): it has the consumer's end alone.
///
/// Let be, it leaves the value there, the next one still.
#[must_use = "the value stays in its cell until it is taken or let go"]
pub struct AffineSpscNext<'receiver, T, const DEPTH: usize, W: Word = AtomicUsize> {
    queue: &'receiver AffineSpscQueue<T, DEPTH, W>,
    _alone: PhantomData<&'receiver mut Cell<()>>,
}

impl<T, const DEPTH: usize, W: Word> AffineSpscNext<'_, T, DEPTH, W> {
    /// Lend it to `look`. It stays.
    #[optimize(speed)] pub fn look<V>(&self, look: impl FnOnce(&T) -> V) -> V {
        self.queue.look_at_next(look)
    }

    /// Move it out: its cell is the producer's.
    #[optimize(speed)] pub fn take(self) -> T {
        self.queue
            .take(Cursor(self.queue.consumer.own()), Leaves::Octets)
    }

    /// Drop it where it lies: its cell is the producer's.
    #[optimize(speed)] pub fn let_go(self) {
        self.queue.let_go(Cursor(self.queue.consumer.own()));
    }
}

mod circulation;
mod lending;

pub use circulation::{
    Circulating, Circulation, CirculationRaise, CirculationReceive, CirculationSend,
    CirculationTake, Ends, Grant, Scope, Ticket, Whole, generation,
};
pub use lending::{HandedIn, Lender, Lending, Lent};

#[cfg(all(test, not(feature = "loom")))]
mod tests;
