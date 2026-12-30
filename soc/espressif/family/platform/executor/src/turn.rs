#![expect(
    unsafe_code,
    reason = "a future lives in its task's static place, where one entry at a time makes, polls and drops it"
)]
//! One turn of a future that lives in a static place: made there from what it is started with,
//! polled there, and dropped there as it finishes.

use core::cell::UnsafeCell;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::Poll;

/// What a place holds as its turn begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Slot<S> {
    /// Nothing yet: this turn makes the future of this start.
    Started(S),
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

/// One turn of a future that lives in a static place: made there from its start by `make` at the
/// first, polled there, and dropped there when it finishes. What it held is given back by that
/// drop before `end` gets its output and its owner hears of the end.
///
/// # Safety
///
/// At [`Slot::Live`] `future` holds the future an earlier turn made. The caller
/// has the only access to it until this returns.
#[inline(always)]
pub(crate) unsafe fn turn<S, F: Future>(
    future: &'static UnsafeCell<MaybeUninit<F>>,
    slot: Slot<S>,
    make: impl FnOnce(S) -> F,
    poll: impl FnOnce(Pin<&mut F>) -> Poll<F::Output>,
    end: impl FnOnce(F::Output),
) -> Turned {
    // SAFETY: the caller's contract: the only access to the storage.
    let storage = unsafe { &mut *future.get() };
    if let Slot::Started(start) = slot {
        make_in_place(storage, start, make);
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

/// The future made in its storage. Never inlined:
/// a future the compiler assembles in this frame before it is written stays
/// out of the turn's.
#[inline(never)]
fn make_in_place<S, F>(storage: &mut MaybeUninit<F>, start: S, make: impl FnOnce(S) -> F) {
    storage.write(make(start));
}

/// A future dropped in its storage. Never inlined: a large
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

/// Let go of a future that lives in a static place and did not finish: dropped there, with what it holds.
///
/// # Safety
///
/// `future` holds the future an earlier [`turn`] made and left [`Turned::Live`], and nothing polls or reads it after
/// this. The caller has the only access to it until this returns, on the hart and in no other context than one that
/// the turns interrupt.
pub(crate) unsafe fn let_go<F>(future: &'static UnsafeCell<MaybeUninit<F>>) {
    // SAFETY: the caller's contract: the only access to the storage.
    let storage = unsafe { &mut *future.get() };
    // SAFETY: the caller's contract: it holds the future, which nobody has after this.
    unsafe { drop_in_place(storage) };
}

#[cfg(test)]
mod tests;
