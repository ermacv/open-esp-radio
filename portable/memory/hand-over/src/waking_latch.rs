//! A latch whose raise tells who waits for it: a [`Latch`] and one notify ([`QueueNotify`]).
//!
//! Its raising end lies with its one raiser, a handler's in the handler's part, and its taking end with the one task that
//! waits. No raise is lost: the waiting end registers and then looks, the raising one latches and then tells, and a
//! fence on each side keeps the two from passing each other, so one of them sees the other.
#![forbid(unsafe_code)]

use core::{
    future::poll_fn,
    sync::atomic::Ordering,
    task::{Context, Poll},
};

use oer_portable_memory_waker::cell::fence;

use crate::{Latch, LatchRaise, LatchSet, LatchTake, NotifyCell, QueueNotify};

/// A latch of sets `S` and the notify `N` of who waits. [`Self::split`] gives its two ends for as long as it lends the
/// place: a next pair waits for both of them. The notify has no default: a handler, which mostly raises, calls no waker.
///
/// ```compile_fail,E0499
/// let mut latch = oer_portable_memory_hand_over::WakingLatch::<u32, ()>::of(());
/// let (kept, _) = latch.split();
/// let (second, _) = latch.split();
/// drop(kept);
/// ```
pub struct WakingLatch<S, N> {
    latch: Latch<S>,
    notify: N,
}

impl<S, N: NotifyCell> Default for WakingLatch<S, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, N: NotifyCell> WakingLatch<S, N> {
    /// The latch holding nothing, with nobody that waits.
    #[must_use]
    pub const fn new() -> Self {
        Self::of(N::EMPTY)
    }
}

impl<S, N> WakingLatch<S, N> {
    /// The latch holding nothing, whose waiter `notify` tells.
    #[must_use]
    pub const fn of(notify: N) -> Self {
        Self {
            latch: Latch::new(),
            notify,
        }
    }

    /// The raiser's end and the waiter's, nothing raised: what an earlier pair of ends left is forgotten here.
    pub fn split(&mut self) -> (WakingRaise<'_, S, N>, WakingTake<'_, S, N>) {
        let (raise, take) = self.latch.split();
        let notify = &self.notify;
        (WakingRaise { raise, notify }, WakingTake { take, notify })
    }
}

/// The raiser's end. Neither `Copy` nor `Clone`: one raiser.
pub struct WakingRaise<'a, S, N> {
    raise: LatchRaise<'a, S>,
    notify: &'a N,
}

/// The waiter's end. Neither `Copy` nor `Clone`: one waiter.
pub struct WakingTake<'a, S, N> {
    take: LatchTake<'a, S>,
    notify: &'a N,
}

impl<S: LatchSet, N: QueueNotify> WakingRaise<'_, S, N> {
    /// Add `set` to what the latch holds, and tell who waits of what is new in it. What the raiser wrote before is seen
    /// by the waiter whose take holds it.
    #[inline(always)]
    pub fn raise(&self, set: S) {
        // What stands there already was told by the raise that brought it, and its waiter has not looked since.
        if self.raise.add(set) {
            // ORDERING: SeqCst: the latch is written before the notify is read; `WakingTake::poll_taken` has the other
            // half.
            fence(Ordering::SeqCst);
            self.notify.notify();
        }
    }
}

impl<S: LatchSet, N: QueueNotify> WakingTake<'_, S, N> {
    /// Everything raised since the last take, the latch empty again.
    pub fn take(&mut self) -> S {
        self.take.take()
    }

    /// Everything raised since the last take, once there is something: until then `cx` hears of it.
    pub fn poll_taken(&mut self, cx: &mut Context<'_>) -> Poll<S> {
        if let Some(taken) = self.take.take_some() {
            return Poll::Ready(taken);
        }
        self.notify.register(cx);
        // ORDERING: SeqCst: the registration is written before the latch is read again, so of it and a raise in the middle
        // one sees the other: `WakingRaise::raise` has the other half.
        fence(Ordering::SeqCst);
        self.take.take_some().map_or(Poll::Pending, Poll::Ready)
    }

    /// Wait for something raised, and take it all. Let go before that, it has taken nothing.
    pub async fn taken(&mut self) -> S {
        poll_fn(|cx| self.poll_taken(cx)).await
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
