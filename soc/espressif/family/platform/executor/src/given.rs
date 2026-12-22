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
use core::mem::MaybeUninit;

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

#[cfg(test)]
mod tests;
