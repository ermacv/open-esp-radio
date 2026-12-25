//! A typed channel between two of the image's futures: `A` values go from the first
//! end to the second, `B` values back, each way a queue of `N`.
//!
//! It lies in a place of the program's, which the start opens by a right and splits into
//! its two halves. A half crosses to the hart whose future has it, and is made an end
//! there ([`Half::here`]). An end stays with the future that polls it (`!Send`): its waits
//! wake that one task.

use core::marker::PhantomData;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{
    AtomicWaker, QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};

/// How a wait of an end is told: both ends are futures of thread-mode executors, of one
/// hart or of two, so an ordinary waker tells either and interrupts neither.
pub type Notify = AtomicWaker;

/// A channel of `A` to the second end and `B` back, `N` deep each way.
pub struct Channel<A, B, const N: usize> {
    there: WakingSpscQueue<A, N, Notify, Notify>,
    back: WakingSpscQueue<B, N, Notify, Notify>,
}

/// The first half of a channel of `A` and `B`, and the second.
pub type Halves<A, B, const N: usize> = (Half<A, B, N>, Half<B, A, N>);

/// An end of a channel before its future has it: it sends `O` and receives `I`.
#[must_use = "the other end waits for this one"]
pub struct Half<O: 'static, I: 'static, const N: usize> {
    send: WakingSpscSender<'static, O, N, Notify, Notify>,
    receive: WakingSpscReceiver<'static, I, N, Notify, Notify>,
}

impl<O, I, const N: usize> Half<O, I, N> {
    /// The end, for a future of this executor.
    pub const fn here(self) -> End<O, I, N, Notify, Notify> {
        End {
            send: self.send,
            receive: self.receive,
            _local: PhantomData,
        }
    }
}

impl<A, B, const N: usize> Channel<A, B, N> {
    /// A channel with nothing in it.
    pub const fn empty() -> Self {
        Self {
            there: WakingSpscQueue::new(),
            back: WakingSpscQueue::new(),
        }
    }

    /// Its halves. The channel is lent for good, so there is one of each.
    pub fn split(&'static mut self) -> Halves<A, B, N> {
        let (send, receive_there) = self.there.split();
        let (send_there, receive) = self.back.split();
        (
            Half { send, receive },
            Half {
                send: send_there,
                receive: receive_there,
            },
        )
    }
}

/// One end of a channel: it sends `O` and receives `I`. `W` is the notify
/// its own waits register with, `P` its peer's.
pub struct End<O: 'static, I: 'static, const N: usize, W: 'static, P: 'static> {
    send: WakingSpscSender<'static, O, N, P, W>,
    receive: WakingSpscReceiver<'static, I, N, W, P>,
    _local: PhantomData<*mut ()>,
}

impl<O, I, const N: usize, W: QueueNotify, P: QueueNotify> End<O, I, N, W, P> {
    /// Send `value` once the queue has room.
    pub async fn send(&mut self, value: O) {
        self.send.ready().await.send(value);
    }

    /// Send `value` now.
    ///
    /// # Errors
    /// The queue is full: `value` comes back.
    pub fn try_send(&self, value: O) -> Result<(), O> {
        self.send.try_send(value).map_err(|full| full.0)
    }

    /// The next value the other end sent, once there is one.
    pub async fn receive(&mut self) -> I {
        loop {
            if let Some(value) = self.receive.try_receive() {
                return value;
            }
            self.receive.ready().await;
        }
    }

    /// The next value the other end sent, if there is one now.
    pub fn try_receive(&self) -> Option<I> {
        self.receive.try_receive()
    }

    /// Ready if a value came; `cx` hears the next. For a task that waits for
    /// more than this end: [`Self::receive`] waits for it alone.
    pub fn poll_receive_ready(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.receive.poll_ready(cx)
    }
}

#[cfg(test)]
mod tests;
