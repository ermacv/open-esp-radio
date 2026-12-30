use core::{
    marker::PhantomData,
    sync::atomic::{AtomicPtr, Ordering},
    task::Context,
};

use oer_portable_memory_hand_over::{NotifyCell, QueueNotify};

use crate::task::{Wakes, wake_data, word_of};

/// The notify of who is told by a **hardware handler**, which lies above every executor and every level's task, of whatever
/// hart: [`WakingLatch`](oer_portable_memory_hand_over::WakingLatch)'s, whose raising end is in the handler's part.
///
/// A handler calls no waker: its vtable lies in cached memory. So this keeps the word of the waiting task's waker, which
/// names a task by its number or a level's task by its line, and tells that task as its waker does, by direct calls.
///
/// It stands in the SRAM, where the handler reaches it.
pub struct HandlerNotify<B> {
    /// The word of who waits; null where nobody does.
    waits: AtomicPtr<()>,
    binding: PhantomData<fn() -> B>,
}

impl<B: Wakes> HandlerNotify<B> {
    /// Nobody waits.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            waits: AtomicPtr::new(core::ptr::null_mut()),
            binding: PhantomData,
        }
    }
}

impl<B: Wakes> Default for HandlerNotify<B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: Wakes> NotifyCell for HandlerNotify<B> {
    const EMPTY: Self = Self::new();
}

impl<B: Wakes> QueueNotify for HandlerNotify<B> {
    /// A waker that is not the binding's, a combinator's own, cannot be told by a handler: it is woken at once, so its
    /// wait asks again in each round and never waits in silence.
    fn register(&self, cx: &mut Context<'_>) {
        let word = word_of::<B>(cx.waker());
        if word.is_none() {
            cx.waker().wake_by_ref();
        }
        // ORDERING: Relaxed: the word carries nothing but itself; who registers and who tells are kept apart by the
        // fences of the hand-over that has this notify.
        self.waits.store(
            word.map_or(core::ptr::null_mut(), |word| word.as_ptr()),
            Ordering::Relaxed,
        );
    }

    #[inline(always)]
    fn notify(&self) {
        // ORDERING: Relaxed: as the store above.
        let word = self.waits.load(Ordering::Relaxed);
        if !word.is_null() {
            wake_data::<B>(word);
        }
    }
}
