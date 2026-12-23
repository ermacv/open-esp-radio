#![expect(
    unsafe_code,
    reason = "a start lies in its task's static place, and the one handle to it reads it out once"
)]
//! What a task is started with, taken by its future from the start's own
//! place.
//!
//! A task's place keeps its start beside its future's storage. The future is
//! made around a [`Given`], one word, and takes the start at its first poll:
//! so a new future holds nothing but the handle, and a start goes from its
//! place to where its parts live.
//!
//! The handle's lifetime is its future's: a task's future is made by a
//! function generic over it, so a body that would keep the handle past its
//! future, in its output or in a static, does not compile. So once a future is
//! dropped, its start's place is free.

use core::cell::UnsafeCell;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::Poll;

/// The start in its place, taken once. Dropped untaken, it drops the start.
#[must_use = "a task takes its start"]
pub struct Given<'a, S> {
    slot: &'a mut MaybeUninit<S>,
}

impl<'a, S> Given<'a, S> {
    /// The handle of the start `slot` holds.
    ///
    /// # Safety
    ///
    /// `slot` holds a start that no handle took, and for `'a` nothing else
    /// reaches it.
    pub(crate) unsafe fn of(slot: &'a UnsafeCell<MaybeUninit<S>>) -> Self {
        Self {
            // SAFETY: the caller's contract: the only access for `'a`.
            slot: unsafe { &mut *slot.get() },
        }
    }

    /// The start, out of its place.
    #[inline(always)]
    #[expect(
        clippy::disallowed_types,
        reason = "the start leaves to the caller, and with it all the handle's destructor would drop: no guard is forgotten"
    )]
    pub fn take(self) -> S {
        let taken = core::mem::ManuallyDrop::new(self);
        // SAFETY: the slot holds the start (`of`'s contract); the handle is
        // spent, so it is read once and dropped by nobody else.
        unsafe { taken.slot.assume_init_read() }
    }
}

impl<S> Drop for Given<'_, S> {
    fn drop(&mut self) {
        // SAFETY: the slot holds the start (`of`'s contract), and this handle
        // did not take it: `take` ends the handle without this destructor.
        unsafe { self.slot.assume_init_drop() };
    }
}

/// What a slot holds as its turn begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Slot {
    /// The start alone: this turn makes the future.
    Started,
    /// The future an earlier turn made.
    Live,
}

/// What a turn left in its slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Turned {
    /// The future, which waits.
    Live,
    /// Nothing: the future finished and was dropped.
    Finished,
}

/// One turn of a future that lives in a static slot: made there around its
/// start's handle by `make` when the slot holds a start alone, polled there,
/// and dropped there when it finishes. What it held is given back by that
/// drop before `end` gets its output and its owner hears of the end.
///
/// # Safety
///
/// At [`Slot::Started`] `start` holds a start no handle took; at
/// [`Slot::Live`] `future` holds the future an earlier turn made. The caller
/// has the only access to both until this returns, and the start's handle does
/// not outlive the future `make` gives: `make` is generic over its lifetime. So
/// `start` is written again only after that future's drop.
#[inline(always)]
pub(crate) unsafe fn turn<S, F: Future>(
    start: &'static UnsafeCell<MaybeUninit<S>>,
    future: &'static UnsafeCell<MaybeUninit<F>>,
    slot: Slot,
    make: impl FnOnce(Given<'static, S>) -> F,
    poll: impl FnOnce(Pin<&mut F>) -> Poll<F::Output>,
    end: impl FnOnce(F::Output),
) -> Turned {
    // SAFETY: the caller's contract: the only access to the storage.
    let storage = unsafe { &mut *future.get() };
    if slot == Slot::Started {
        // SAFETY: the caller's contract: the slot holds the start, and nothing
        // else reaches it. The handle ends with the future made around it, and
        // a slot is written again, if ever, only after that future's drop.
        make_in_place(storage, unsafe { Given::of(start) }, make);
    }
    // SAFETY: the storage holds the future, made above or at an earlier turn.
    let live = unsafe { storage.assume_init_mut() };
    // SAFETY: the future lives in a static slot and never moves until it is
    // dropped in place below.
    match poll(unsafe { Pin::new_unchecked(live) }) {
        Poll::Ready(output) => {
            // SAFETY: the storage holds the future, which returned now:
            // nothing polls or reads it again.
            unsafe { drop_in_place(storage) };
            end(output);
            Turned::Finished
        }
        Poll::Pending => Turned::Live,
    }
}

/// The future made in its storage around the start's handle. Never inlined:
/// a future the compiler assembles in this frame before it is written stays
/// out of the turn's.
#[inline(never)]
fn make_in_place<S, F>(
    storage: &mut MaybeUninit<F>,
    start: Given<'static, S>,
    make: impl FnOnce(Given<'static, S>) -> F,
) {
    storage.write(make(start));
}

/// The finished future dropped in its storage. Never inlined: a large
/// future's state-dependent drop stays out of the turn's frame.
///
/// # Safety
///
/// `storage` holds a future, which nothing polls or reads after this.
#[inline(never)]
unsafe fn drop_in_place<F>(storage: &mut MaybeUninit<F>) {
    // SAFETY: the caller's contract.
    unsafe { storage.assume_init_drop() };
}

#[cfg(test)]
mod tests;
