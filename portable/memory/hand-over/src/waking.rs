//! Wake policy around the audited affine SPSC queue: one producer and one
//! consumer endpoint, each with its own notify, by default an ordinary
//! atomic waker. A freed cell tells the producer only while it waits; a
//! producer that knows where its burst ends notifies the consumer once for
//! it ([`WakingSpscSender::try_send_held`], [`WakingSpscSender::flush`]). A consumer
//! that wants a value only now and then says so ([`WakingSpscReceiver::poll_asked`]),
//! and a producer that sends in a burst for it ([`WakingSpscSender::to_asker`]) tells it then alone,
//! once, as the burst is let go.

use crate::queue::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSendPermit, AffineSpscSender,
    AffineSpscTrySendError,
};
use crate::word::Word;
use core::cell::Cell;
use core::future::{Future, poll_fn};
use core::pin::Pin;
use core::task::{Context, Poll};
use oer_portable_memory_waker::{AtomicWaker, cell::AtomicUsize};

/// How one end of a queue waits for its peer and how the peer tells it.
///
/// Who may interrupt whom decides the notify, and one rule holds: an end that may
/// interrupt the one that tells it stores no waker.
///
/// - Told by a task the end never interrupts: an [`AtomicWaker`], the default. Where
///   neither interrupts the other, [`one_context`](crate::one_context) has a cell
///   with no atomic.
/// - Told by a task the end may interrupt: never that cell
///   ([why](oer_portable_memory_waker)). A level's task is told by a pend of its line.
/// - Told by a task of another hart: an [`AtomicWaker`] too. Neither interrupts the
///   other, and a waker reaches its task from any hart. The cell may then be found in
///   the middle of the other hart's wake: the end asks again until that is over.
/// - Told by an interrupt's handler: a notify that stores no waker, since a handler
///   calls none.
///
/// The composition names the notifies' types, so every call is direct.
pub trait QueueNotify {
    /// Make the polling task the one [`Self::notify`] wakes. The caller then
    /// checks the queue, so a notify before this registration is found.
    fn register(&self, cx: &mut Context<'_>);
    /// Tell the registered end that the queue changed, after publishing.
    fn notify(&self);
}

/// A notify that is a cell of its own, with nobody registered at first.
pub trait NotifyCell: QueueNotify {
    /// Nobody waits.
    const EMPTY: Self;
}

impl NotifyCell for AtomicWaker {
    const EMPTY: Self = Self::new();
}

/// A notify borrowed from where several queues share it.
impl<N: QueueNotify + ?Sized> QueueNotify for &N {
    fn register(&self, cx: &mut Context<'_>) {
        N::register(self, cx);
    }
    fn notify(&self) {
        N::notify(self);
    }
}

impl QueueNotify for AtomicWaker {
    fn register(&self, cx: &mut Context<'_>) {
        AtomicWaker::register(self, cx.waker());
    }
    fn notify(&self) {
        self.wake();
    }
}

/// Queue storage and its two notifies: `C` tells the consumer that a value
/// was published, `P` the producer that a cell was freed. The composition
/// splits it once and moves the two non-cloneable endpoints to their tasks.
///
/// `W` is what the cursors lie in ([`Word`]). [`one_context`](crate::one_context)
/// names the one whose ends never preempt each other.
pub struct WakingSpscQueue<
    T,
    const DEPTH: usize,
    C = AtomicWaker,
    P = AtomicWaker,
    W: Word = AtomicUsize,
> {
    queue: AffineSpscQueue<T, DEPTH, W>,
    consumer: C,
    producer: P,
    /// The producer found no free cell after its registration.
    producer_waits: W,
    /// The consumer asked for a value and found none after its registration.
    consumer_waits: W,
}

type Endpoints<'a, T, const DEPTH: usize, C, P, W> = (
    WakingSpscSender<'a, T, DEPTH, C, P, W>,
    WakingSpscReceiver<'a, T, DEPTH, C, P, W>,
);

impl<T, const DEPTH: usize> WakingSpscQueue<T, DEPTH> {
    pub const fn new() -> Self {
        Self::with_notifies(AtomicWaker::new(), AtomicWaker::new())
    }
}

impl<T, const DEPTH: usize, C: QueueNotify, P: QueueNotify> WakingSpscQueue<T, DEPTH, C, P> {
    /// A queue whose ends wake through `consumer` when a value is
    /// published and through `producer` when a cell is freed.
    pub const fn with_notifies(consumer: C, producer: P) -> Self {
        Self::of(consumer, producer)
    }
}

impl<T, const DEPTH: usize, C: QueueNotify, P: QueueNotify, W: Word>
    WakingSpscQueue<T, DEPTH, C, P, W>
{
    const fn of(consumer: C, producer: P) -> Self {
        Self {
            queue: const { AffineSpscQueue::of_words() },
            consumer,
            producer,
            producer_waits: W::ZERO,
            consumer_waits: W::ZERO,
        }
    }

    /// An empty queue of the kind its type names.
    #[must_use]
    pub const fn empty() -> Self
    where
        C: NotifyCell,
        P: NotifyCell,
    {
        Self::of(C::EMPTY, P::EMPTY)
    }

    /// Exclusively borrow the storage to grant its sole endpoint pair.
    /// A later pair receives any values left in the queue by its predecessor.
    pub fn split(&mut self) -> Endpoints<'_, T, DEPTH, C, P, W> {
        let (sender, receiver) = self.queue.split();
        let (consumer, producer) = (&self.consumer, &self.producer);
        let (producer_waits, consumer_waits) = (&self.producer_waits, &self.consumer_waits);
        (
            WakingSpscSender {
                sender,
                consumer,
                producer,
                producer_waits,
                consumer_waits,
                held: Cell::new(false),
            },
            WakingSpscReceiver {
                receiver,
                consumer,
                producer,
                producer_waits,
                consumer_waits,
            },
        )
    }
}

impl<T, const DEPTH: usize> Default for WakingSpscQueue<T, DEPTH> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct WakingSpscSender<
    'a,
    T,
    const DEPTH: usize,
    C = AtomicWaker,
    P = AtomicWaker,
    W: Word = AtomicUsize,
> {
    sender: AffineSpscSender<'a, T, DEPTH, W>,
    consumer: &'a C,
    producer: &'a P,
    producer_waits: &'a W,
    consumer_waits: &'a W,
    /// A value waits for [`Self::flush`] to notify the consumer.
    held: Cell<bool>,
}

impl<'a, T, const DEPTH: usize, C: QueueNotify, P: QueueNotify, W: Word>
    WakingSpscSender<'a, T, DEPTH, C, P, W>
{
    /// Cells free now, observed without reserving one; a concurrent receive
    /// may free another before the next send.
    pub fn free_capacity(&self) -> usize {
        self.sender.free_capacity()
    }

    /// A full queue returns the original value and all its ownership.
    pub fn try_send(&self, value: T) -> Result<(), AffineSpscTrySendError<T>> {
        self.sender.try_send(value)?;
        self.consumer.notify();
        Ok(())
    }

    /// [`Self::try_send`] within a burst: the consumer is notified once, by
    /// the burst's [`Self::flush`], so ends on different harts exchange one
    /// signal per burst, not one per value.
    pub fn try_send_held(&self, value: T) -> Result<(), AffineSpscTrySendError<T>> {
        self.sender.try_send(value)?;
        self.held.set(true);
        Ok(())
    }

    /// End a burst: notify the consumer if a held value waits for it.
    pub fn flush(&self) {
        if self.held.take() {
            self.consumer.notify();
        }
    }

    /// Reserve one vacant cell now, without waiting or registering a wake;
    /// `None` while the queue is full. The caller keeps its value until it
    /// sends through the permit.
    pub fn try_reserve(&mut self) -> Option<WakingSpscSendPermit<'_, T, DEPTH, C, P, W>> {
        // The look is the permit's proof, and the borrow of this end keeps it: see `AffineSpscQueue::publish`.
        if self.sender.try_reserve().is_err() {
            return None;
        }
        Some(WakingSpscSendPermit { sender: self })
    }

    /// A burst for a consumer that wants a value only now and then: it is told once, by the burst's end,
    /// if it asked ([`BurstToAsker`]).
    pub fn to_asker(&mut self) -> BurstToAsker<'_, 'a, T, DEPTH, C, W> {
        BurstToAsker {
            sender: &mut self.sender,
            consumer: self.consumer,
            consumer_waits: self.consumer_waits,
            sent: false,
        }
    }

    /// Poll for a free cell without reserving one: ready while a cell is
    /// free. Otherwise this endpoint's one producer registration is armed as
    /// [`Self::ready`] arms it (register, mark the wait, fence, then check
    /// the queue again), so a cell freed after that check wakes the task,
    /// and nothing else does. It takes no cell and publishes nothing; the
    /// caller keeps its value. The exclusive borrow keeps one waiter per
    /// endpoint: no [`Self::ready`] wait is outstanding meanwhile.
    pub fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        // As in `SendReady`: a reclamation before the flag is found by the
        // check below; one after it sees the flag and wakes this
        // registration.
        self.producer.register(cx);
        self.producer_waits.raise();
        if self.sender.free_capacity() == 0 {
            Poll::Pending
        } else {
            // It waits no more: the next cell that is freed tells nobody.
            self.producer_waits.was_raised();
            Poll::Ready(())
        }
    }

    /// The same for a queue that is empty: ready while nothing is in it. A queue of which the consumer took a part
    /// leaves the wait armed, so whoever takes the rest wakes it: [`Self::poll_room`], which is ready with the first
    /// free cell, waits no more from there on, and what is taken behind that tells nobody.
    ///
    /// A consumer that tells of each cell wakes it for each, and it waits again.
    pub fn poll_empty(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        // As in `poll_room`.
        self.producer.register(cx);
        self.producer_waits.raise();
        if self.sender.free_capacity() == DEPTH {
            self.producer_waits.was_raised();
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Wait for capacity while retaining the sole producer wake registration.
    /// The returned permit keeps the exclusive sender borrow and publishes
    /// without another capacity check. The caller owns its value until send;
    /// cancelling the wait or dropping a permit consumes no credit.
    ///
    /// ```compile_fail,E0499
    /// use oer_portable_memory_hand_over::WakingSpscQueue;
    /// let mut queue = WakingSpscQueue::<u8, 1>::new();
    /// let (mut sender, receiver) = queue.split();
    /// let first = sender.ready();
    /// let second = sender.ready();
    /// drop((first, second));
    /// ```
    ///
    /// ```
    /// use oer_portable_memory_hand_over::WakingSpscQueue;
    /// async fn sequential() {
    ///     let mut queue = WakingSpscQueue::<u8, 1>::new();
    ///     let (mut sender, receiver) = queue.split();
    ///     sender.ready().await.send(1);
    ///     assert_eq!(receiver.try_receive(), Some(1));
    ///     drop(sender.ready().await);
    /// }
    /// ```
    pub async fn ready(&mut self) -> WakingSpscSendPermit<'_, T, DEPTH, C, P, W> {
        SendReady { sender: Some(self) }.await
    }
}

/// Exclusive capacity obtained by [`WakingSpscSender::ready`].
///
/// ```compile_fail,E0502
/// use oer_portable_memory_hand_over::WakingSpscQueue;
/// async fn cannot_publish_twice() {
///     let mut queue = WakingSpscQueue::<u8, 1>::new();
///     let (mut sender, receiver) = queue.split();
///     let permit = sender.ready().await;
///     sender.try_send(1).unwrap();
///     permit.send(2);
/// }
/// ```
///
/// It is one machine word.
#[must_use = "send a value or drop the permit to release the sender borrow"]
pub struct WakingSpscSendPermit<
    'sender,
    T,
    const DEPTH: usize,
    C = AtomicWaker,
    P = AtomicWaker,
    W: Word = AtomicUsize,
> {
    /// The sender, borrowed alone since a vacant cell was seen.
    sender: &'sender WakingSpscSender<'sender, T, DEPTH, C, P, W>,
}

impl<T, const DEPTH: usize, C: QueueNotify, P: QueueNotify, W: Word>
    WakingSpscSendPermit<'_, T, DEPTH, C, P, W>
{
    /// Publish once and wake the consumer. The reserved cell cannot be full.
    pub fn send(self, value: T) {
        self.sender.sender.send_to_the_vacant(value);
        self.sender.consumer.notify();
    }

    /// The same within a burst, whose end tells the consumer ([`WakingSpscSender::flush`]).
    pub fn send_held(self, value: T) {
        self.sender.sender.send_to_the_vacant(value);
        self.sender.held.set(true);
    }
}

/// A burst of values for a consumer that asks ([`WakingSpscSender::to_asker`]). **Its destructor tells the
/// consumer**, if a value was sent in it and the consumer asked for one and found none
/// ([`WakingSpscReceiver::poll_asked`]); so no way out of the burst leaves one asleep that asked, and
/// one that did not ask finds the values when it looks. Across harts, and to a level above the
/// sender's, a wake is an interrupt.
#[must_use = "it tells the consumer as it is let go"]
pub struct BurstToAsker<'sender, 'queue, T, const DEPTH: usize, C: QueueNotify, W: Word> {
    sender: &'sender mut AffineSpscSender<'queue, T, DEPTH, W>,
    consumer: &'sender C,
    consumer_waits: &'sender W,
    /// A value was sent in it.
    sent: bool,
}

impl<T, const DEPTH: usize, C: QueueNotify, W: Word> BurstToAsker<'_, '_, T, DEPTH, C, W> {
    /// Reserve one vacant cell now; `None` while the queue is full.
    pub fn try_reserve(&mut self) -> Option<BurstPermit<'_, T, DEPTH, W>> {
        Some(BurstPermit {
            permit: self.sender.try_reserve().ok()?,
            sent: &mut self.sent,
        })
    }
}

impl<T, const DEPTH: usize, C: QueueNotify, W: Word> Drop for BurstToAsker<'_, '_, T, DEPTH, C, W> {
    fn drop(&mut self) {
        // An ask that no value answers stands for the next burst.
        if self.sent && self.consumer_waits.was_raised() {
            self.consumer.notify();
        }
    }
}

/// A cell of a burst for a consumer that asks ([`BurstToAsker::try_reserve`]).
#[must_use = "send a value or drop the permit to release the burst's borrow"]
pub struct BurstPermit<'burst, T, const DEPTH: usize, W: Word> {
    permit: AffineSpscSendPermit<'burst, T, DEPTH, W>,
    sent: &'burst mut bool,
}

impl<T, const DEPTH: usize, W: Word> BurstPermit<'_, T, DEPTH, W> {
    /// Publish once. The consumer is told by the burst's end.
    pub fn send(self, value: T) {
        self.permit.send(value);
        *self.sent = true;
    }
}

struct SendReady<'sender, 'queue, T, const DEPTH: usize, C, P, W: Word> {
    // None only after returning the permit; repolling a completed wait parks.
    sender: Option<&'sender mut WakingSpscSender<'queue, T, DEPTH, C, P, W>>,
}

impl<'sender, T, const DEPTH: usize, C: QueueNotify, P: QueueNotify, W: Word> Future
    for SendReady<'sender, '_, T, DEPTH, C, P, W>
{
    type Output = WakingSpscSendPermit<'sender, T, DEPTH, C, P, W>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let Some(sender) = this.sender.take() else {
            return Poll::Pending;
        };
        // Reclamation before the flag is seen by the Acquire load in
        // try_reserve; reclamation after it sees the flag and wakes this
        // sole registration. A ready poll keeps the flag: its caller may
        // wait for more than this cell, and the next reclamation clears it.
        sender.producer.register(cx);
        sender.producer_waits.raise();
        if sender.sender.try_reserve().is_ok() {
            Poll::Ready(WakingSpscSendPermit { sender })
        } else {
            this.sender = Some(sender);
            Poll::Pending
        }
    }
}

pub struct WakingSpscReceiver<
    'a,
    T,
    const DEPTH: usize,
    C = AtomicWaker,
    P = AtomicWaker,
    W: Word = AtomicUsize,
> {
    receiver: AffineSpscReceiver<'a, T, DEPTH, W>,
    consumer: &'a C,
    producer: &'a P,
    producer_waits: &'a W,
    consumer_waits: &'a W,
}

impl<T, const DEPTH: usize, C: QueueNotify, P: QueueNotify, W: Word>
    WakingSpscReceiver<'_, T, DEPTH, C, P, W>
{
    /// Current queued owners, observed without consuming one or changing wakes.
    pub fn len(&self) -> usize {
        self.receiver.len()
    }

    pub fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }

    #[must_use]
    pub fn try_receive(&self) -> Option<T> {
        let value = self.receiver.try_receive().ok()?;
        // Only a producer waiting for a cell hears of it: across harts a
        // notify is an interrupt.
        self.tell_room();
        Some(value)
    }

    /// [`Self::try_receive`] within a burst: a producer that waits for a cell is
    /// notified once, by the burst's [`Self::tell_room`], and finds as many as the
    /// burst freed. One that waits stays unheard until then.
    pub fn try_receive_held(&self) -> Option<T> {
        self.receiver.try_receive().ok()
    }

    /// End a burst of takes: notify a producer that waits for a cell.
    pub fn tell_room(&self) {
        if self.producer_waits.was_raised() {
            self.producer.notify();
        }
    }

    /// Wait for a value without consuming it. The exclusive borrow lasts for
    /// the entire future, so the queue's sole consumer waker cannot be replaced
    /// by another outstanding wait. Cancellation leaves the value in the queue.
    ///
    /// ```compile_fail,E0499
    /// use oer_portable_memory_hand_over::WakingSpscQueue;
    /// let mut queue = WakingSpscQueue::<u8, 1>::new();
    /// let (sender, mut receiver) = queue.split();
    /// let first = receiver.ready();
    /// let second = receiver.ready();
    /// drop((first, second));
    /// ```
    ///
    /// ```
    /// use oer_portable_memory_hand_over::WakingSpscQueue;
    /// async fn sequential() {
    ///     let mut queue = WakingSpscQueue::<u8, 1>::new();
    ///     let (sender, mut receiver) = queue.split();
    ///     sender.try_send(1).unwrap();
    ///     receiver.ready().await;
    ///     assert_eq!(receiver.try_receive(), Some(1));
    /// }
    /// ```
    pub async fn ready(&mut self) {
        poll_fn(|cx| self.poll_ready(cx)).await;
    }

    /// Whether a value is there; if none is, `cx` hears the next. For an end that
    /// several parts of one context share: the last to ask is the one that is
    /// told. [`Self::ready`] keeps that to one by its borrow.
    pub fn poll_ready(&self, cx: &mut Context<'_>) -> Poll<()> {
        // Register before testing the queue: a publication before registration
        // is found by the load; a later one wakes this registration.
        self.consumer.register(cx);
        if self.receiver.is_empty() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }

    /// [`Self::poll_ready`] of a consumer that a producer tells only where it asked
    /// ([`WakingSpscSender::to_asker`]). One that finds a value asks nothing; one that finds none
    /// is woken by the next that is sent so, once.
    pub fn poll_asked(&self, cx: &mut Context<'_>) -> Poll<()> {
        if self.receiver.is_empty() {
            // As the producer's `poll_room`: a publication before the flag is found by the check below;
            // one after it sees the flag and wakes this registration. What is said is not taken back
            // where the check finds a value: the next one that is sent wakes once more than it had to.
            self.consumer.register(cx);
            self.consumer_waits.raise();
            if self.receiver.is_empty() {
                return Poll::Pending;
            }
        }
        Poll::Ready(())
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
