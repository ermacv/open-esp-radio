//! The queue between two tasks of one executor: neither preempts the other, so
//! its words are cells and its wakes a waker in a cell. Nothing of it is
//! atomic, and an end that would leave the executor does not build:
//!
//! ```compile_fail,E0277
//! use oer_portable_hand_over::one_executor::Queue;
//! fn carried(_: impl Send) {}
//! let mut queue = Queue::<u8, 1>::empty();
//! let (sender, _receiver) = queue.split();
//! carried(sender);
//! ```
//!
//! An end of a queue between contexts may:
//!
//! ```
//! use oer_portable_hand_over::WakingSpscQueue;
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
//! use oer_portable_hand_over::one_executor::Queue;
//! fn carried(_: impl Send) {}
//! carried(Queue::<u8, 1>::empty());
//! ```
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::task::{Context, Waker};

use crate::waking::{
    NotifyCell, QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSendPermit,
    WakingSpscSender,
};

/// A [`WakingSpscQueue`] whose ends are two tasks of one executor, or one task.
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
    WakingSpscSendPermit<'a, T, DEPTH, TaskWaker, Cell<usize>>;

/// The waker of the one task that waits, registered and woken by tasks of its
/// own executor.
pub struct TaskWaker {
    waker: Cell<Option<Waker>>,
}

impl NotifyCell for TaskWaker {
    const EMPTY: Self = Self {
        waker: Cell::new(None),
    };
}

impl QueueNotify for TaskWaker {
    fn register(&self, cx: &mut Context<'_>) {
        let waker = match self.waker.take() {
            Some(waker) if waker.will_wake(cx.waker()) => waker,
            _ => cx.waker().clone(),
        };
        self.waker.set(Some(waker));
    }

    fn notify(&self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests;
