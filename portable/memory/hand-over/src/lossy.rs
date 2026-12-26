//! A queue whose sender never waits and never keeps what found no room: the value is lost and
//! counted, and the receiver is told how many were lost where they are missing. The other way
//! goes one word, the receiver's wish ([`Wish`]): what is worth sending, which the sender reads
//! before it makes a value.
#![forbid(unsafe_code)]

use core::future::poll_fn;
use core::marker::PhantomData;
use core::num::NonZeroU32;
use core::sync::atomic::Ordering;
use core::task::{Context, Poll};

use oer_portable_memory_waker::{AtomicWaker, cell::AtomicU32};

use crate::queue::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use crate::waking::QueueNotify;

/// What a receiver asks of its sender: a value of one word.
pub trait Wish: Copy {
    /// Its word.
    fn word(self) -> u32;
    /// The wish whose word is `word`, which [`Self::word`] gave.
    fn of_word(word: u32) -> Self;
}

/// A value, and how many were lost before it when it was sent.
struct Numbered<T> {
    value: T,
    lost: u32,
}

/// The place of a lossy queue: `DEPTH` values, the sender's count of the lost, the receiver's
/// wish, and what tells the receiver. [`Self::split`] gives its two ends.
///
/// ```compile_fail,E0499
/// use oer_portable_memory_hand_over::{LossyQueue, Wish};
/// #[derive(Clone, Copy)]
/// struct All;
/// impl Wish for All {
///     fn word(self) -> u32 { 0 }
///     fn of_word(_: u32) -> Self { All }
/// }
/// let mut queue = LossyQueue::<u8, All, 2>::new(All);
/// let (sender, _receiver) = queue.split();
/// let (second, _) = queue.split();
/// drop(sender);
/// ```
pub struct LossyQueue<T, S, const DEPTH: usize, N = AtomicWaker> {
    queue: AffineSpscQueue<Numbered<T>, DEPTH>,
    /// How many values found no room, ever; past `u32::MAX` it begins anew.
    lost: AtomicU32,
    wish: AtomicU32,
    notify: N,
    wishes: PhantomData<fn() -> S>,
}

impl<T, S, const DEPTH: usize> LossyQueue<T, S, DEPTH> {
    /// An empty queue whose receiver begins with the wish of the word `wish`: a constant has no
    /// other way to say one.
    pub const fn of_word(wish: u32) -> Self {
        Self::with_notify(wish, AtomicWaker::new())
    }

    /// An empty queue whose receiver wishes `wish`.
    pub fn new(wish: S) -> Self
    where
        S: Wish,
    {
        Self::of_word(wish.word())
    }
}

impl<T, S, const DEPTH: usize, N> LossyQueue<T, S, DEPTH, N> {
    /// As [`LossyQueue::of_word`], its receiver told by `notify`.
    pub const fn with_notify(wish: u32, notify: N) -> Self {
        Self {
            queue: AffineSpscQueue::new(),
            lost: AtomicU32::new(0),
            wish: AtomicU32::new(wish),
            notify,
            wishes: PhantomData,
        }
    }

    /// Its two ends. What an earlier pair left, values and losses, the new receiver is told.
    pub fn split(
        &mut self,
    ) -> (
        LossySender<'_, T, S, DEPTH, N>,
        LossyReceiver<'_, T, S, DEPTH, N>,
    ) {
        let (sender, receiver) = self.queue.split();
        let word = Shared {
            lost: &self.lost,
            wish: &self.wish,
            notify: &self.notify,
            wishes: PhantomData,
        };
        (
            LossySender {
                sender,
                shared: word,
            },
            LossyReceiver {
                receiver,
                shared: word,
                told: 0,
            },
        )
    }
}

/// What both ends see beside the values.
struct Shared<'a, S, N> {
    lost: &'a AtomicU32,
    wish: &'a AtomicU32,
    notify: &'a N,
    wishes: PhantomData<fn() -> S>,
}

impl<S, N> Clone for Shared<'_, S, N> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, N> Copy for Shared<'_, S, N> {}

/// Where a value went.
#[must_use]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent {
    Queued,
    /// There was no room: it is lost, and counted.
    Lost,
}

/// The sending end: one context's.
pub struct LossySender<'a, T, S, const DEPTH: usize, N = AtomicWaker> {
    sender: AffineSpscSender<'a, Numbered<T>, DEPTH>,
    shared: Shared<'a, S, N>,
}

impl<T, S: Wish, const DEPTH: usize, N: QueueNotify> LossySender<'_, T, S, DEPTH, N> {
    /// What the receiver wished last.
    #[inline]
    pub fn wish(&self) -> S {
        // ORDERING: Relaxed: the word is the whole of the wish, and nothing else is read by it.
        // A wish that is seen late costs values that nobody asked for, or misses the first.
        S::of_word(self.shared.wish.load(Ordering::Relaxed))
    }

    /// Send the value that `make` makes, or lose it where there is no room: it is not made then.
    pub fn send(&mut self, make: impl FnOnce() -> T) -> Sent {
        // ORDERING: Relaxed: this end alone writes the count.
        let lost = self.shared.lost.load(Ordering::Relaxed);
        let sent = match self.sender.try_reserve() {
            Ok(cell) => {
                cell.send(Numbered {
                    value: make(),
                    lost,
                });
                Sent::Queued
            }
            Err(_) => {
                // ORDERING: Release: the receiver that sees the loss sees the values that were
                // sent before it, so it finds the queue empty only behind them.
                self.shared
                    .lost
                    .store(lost.wrapping_add(1), Ordering::Release);
                Sent::Lost
            }
        };
        // Of a loss too: the receiver may have taken the last value since the queue was full.
        self.shared.notify.notify();
        sent
    }
}

/// What a receiver takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Came<T> {
    /// The next value, and how many were lost between it and the one before.
    Value { lost: u32, value: T },
    /// Nothing is here, and so many were lost behind the last value.
    Lost(NonZeroU32),
}

/// The receiving end: one context's.
pub struct LossyReceiver<'a, T, S, const DEPTH: usize, N = AtomicWaker> {
    receiver: AffineSpscReceiver<'a, Numbered<T>, DEPTH>,
    shared: Shared<'a, S, N>,
    /// The losses it was told of.
    told: u32,
}

impl<T, S: Wish, const DEPTH: usize, N: QueueNotify> LossyReceiver<'_, T, S, DEPTH, N> {
    /// Wish `wish` from now on: a value that is on its way was sent by the last one.
    pub fn set_wish(&mut self, wish: S) {
        // ORDERING: Relaxed: as in [`LossySender::wish`].
        self.shared.wish.store(wish.word(), Ordering::Relaxed);
    }

    /// What it wishes.
    pub fn wish(&self) -> S {
        // ORDERING: Relaxed: this end alone writes the wish.
        S::of_word(self.shared.wish.load(Ordering::Relaxed))
    }

    /// What came next; `None` while nothing did.
    pub fn take(&mut self) -> Option<Came<T>> {
        // ORDERING: Acquire: pairs with the `Release` of the loss, so an empty queue below is
        // empty behind every value sent before the losses counted here.
        let counted = self.shared.lost.load(Ordering::Acquire);
        match self.receiver.try_receive() {
            Ok(Numbered { value, lost }) => Some(Came::Value {
                lost: self.untold(lost),
                value,
            }),
            Err(_) => NonZeroU32::new(self.untold(counted)).map(Came::Lost),
        }
    }

    /// How many of the `lost` it was not told of; it is now.
    fn untold(&mut self, lost: u32) -> u32 {
        let untold = lost.wrapping_sub(self.told);
        self.told = lost;
        untold
    }

    /// Ready once [`Self::take`] gives something; it takes nothing itself.
    pub fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.has_something() {
            return Poll::Ready(());
        }
        self.shared.notify.register(cx);
        // What was sent before the registration is seen here; what comes after wakes it.
        if self.has_something() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn has_something(&self) -> bool {
        // ORDERING: Acquire: as in [`Self::take`].
        !self.receiver.is_empty() || self.shared.lost.load(Ordering::Acquire) != self.told
    }

    /// Wait until [`Self::take`] gives something.
    pub async fn ready(&mut self) {
        poll_fn(|cx| self.poll_ready(cx)).await;
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
