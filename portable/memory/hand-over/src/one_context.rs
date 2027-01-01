//! The queue whose two ends are in one context: neither preempts the other, as
//! two tasks of one executor, so its words are cells and its wakes a waker in a
//! cell. Nothing of it is atomic, and an end that would leave the context does
//! not build:
//!
//! ```compile_fail,E0277
//! use oer_portable_memory_hand_over::one_context::Queue;
//! fn carried(_: impl Send) {}
//! let mut queue = Queue::<u8, 1>::empty();
//! let (sender, _receiver) = queue.split();
//! carried(sender);
//! ```
//!
//! An end of a queue between contexts may:
//!
//! ```
//! use oer_portable_memory_hand_over::WakingSpscQueue;
//! fn carried(_: impl Send) {}
//! let mut queue = WakingSpscQueue::<u8, 1>::new();
//! let (sender, _receiver) = queue.split();
//! carried(sender);
//! ```
//!
//! The place itself may be carried before its split, so it lies in a static as
//! any other: a claim of it needs `Send`, and this has it.
//!
//! ```
//! use oer_portable_memory_hand_over::one_context::Queue;
//! fn carried(_: impl Send) {}
//! carried(Queue::<u8, 1>::empty());
//! ```
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::task::{Context, Poll, Waker};

use crate::waking::{
    NotifyCell, QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSendPermit,
    WakingSpscSender,
};

/// A [`WakingSpscQueue`] whose ends are in one context, or one task's.
pub type Queue<T, const DEPTH: usize> =
    WakingSpscQueue<T, DEPTH, TaskWaker, TaskWaker, Cell<usize>>;
/// Its sender.
pub type Sender<'a, T, const DEPTH: usize> =
    WakingSpscSender<'a, T, DEPTH, TaskWaker, TaskWaker, Cell<usize>>;
/// Its receiver.
pub type Receiver<'a, T, const DEPTH: usize> =
    WakingSpscReceiver<'a, T, DEPTH, TaskWaker, TaskWaker, Cell<usize>>;
/// Its sender's right to one cell.
pub type SendPermit<'a, T, const DEPTH: usize> =
    WakingSpscSendPermit<'a, T, DEPTH, TaskWaker, TaskWaker, Cell<usize>>;

/// The waker of the one task that waits, registered and woken in its own
/// context.
pub struct TaskWaker {
    waker: Cell<Option<Waker>>,
}

impl TaskWaker {
    #[optimize(speed)] fn forget(&self) {
        drop(self.waker.take());
    }
}

impl NotifyCell for TaskWaker {
    const EMPTY: Self = Self {
        waker: Cell::new(None),
    };
}

impl QueueNotify for TaskWaker {
    #[optimize(speed)] fn register(&self, cx: &mut Context<'_>) {
        let waker = match self.waker.take() {
            Some(waker) if waker.will_wake(cx.waker()) => waker,
            _ => cx.waker().clone(),
        };
        self.waker.set(Some(waker));
    }

    #[optimize(speed)] fn notify(&self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

/// How often something happened, for one task that waits for it: a queue of
/// nothing but its count. Whoever has it may ring.
pub struct Bell {
    rung: Cell<u32>,
    waker: TaskWaker,
}

impl Bell {
    /// Not rung.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rung: Cell::new(0),
            waker: TaskWaker::EMPTY,
        }
    }

    /// Once more, and tell who waits.
    #[optimize(speed)] pub fn ring(&self) {
        self.rung.set(self.rung.get().saturating_add(1));
        self.waker.notify();
    }

    /// How often it rang since the count was last [taken](Self::take).
    #[must_use]
    #[optimize(speed)] pub const fn count(&self) -> u32 {
        self.rung.get()
    }

    /// That count, which begins anew.
    #[optimize(speed)] pub fn take(&self) -> u32 {
        self.rung.replace(0)
    }

    /// Nobody waits for it any more: until the next [`Self::poll`] a ring is counted and wakes
    /// nobody.
    #[optimize(speed)] pub fn hush(&self) {
        self.waker.forget();
    }

    /// Whether it rang since then; if not, `cx` hears the next.
    #[optimize(speed)] pub fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.waker.register(cx);
        if self.count() == 0 {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl Default for Bell {
    fn default() -> Self {
        Self::new()
    }
}

/// The last value one side said, for one that reads it: what came between is
/// not told.
pub struct Latest<T: Copy> {
    value: Cell<T>,
    said: Bell,
}

impl<T: Copy> Latest<T> {
    /// `value`, with nothing said.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self {
            value: Cell::new(value),
            said: Bell::new(),
        }
    }

    /// It is `value` now.
    pub fn say(&self, value: T) {
        self.value.set(value);
        self.said.ring();
    }

    /// The value now.
    #[must_use]
    pub const fn read(&self) -> T {
        self.value.get()
    }

    /// Whether anything was said since [`Self::heard`]; if not, `cx` hears the
    /// next.
    pub fn poll_said(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.said.poll(cx)
    }

    /// What was said so far is known.
    pub fn heard(&self) {
        self.said.take();
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
