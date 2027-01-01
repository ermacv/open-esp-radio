#![cfg_attr(not(feature = "loom"), no_std)]

//! A cell holding one task's waker, shared with the producers that wake it.
//!
//! [`AtomicWaker`] carries the state machine of the `atomic-waker` crate, 1.1.2
//! (derived from `futures` and Tokio; the root's `NOTICE`), without its `unwrap`
//! and debug assertions. The wake a registration owes after a concurrent wake
//! goes through the waker the registration holds as its argument, so no path
//! depends on finding one in the cell.
//!
//! A call makes a fixed number of atomic operations and at most one waker call
//! and has no retry loop of its own. That bound is algorithmic: an atomic
//! operation may be a retried reservation in machine code.
//!
//! Registration wakes its own task when it finds a wake in progress. A consumer that
//! interrupted its producer in the middle of that wake would wake itself without end,
//! and the producer would never go on. So a consumer that may interrupt the one that
//! tells it stores no waker here: a level's task is told by a pend of its line, or, where it
//! waits only now and then and many give back, by a [`Waiter`].

#[doc(hidden)]
pub mod cell;
mod waiter;

pub use waiter::Waiter;

use core::fmt;
use core::sync::atomic::Ordering::{AcqRel, Acquire, Release};
use core::task::Waker;

use cell::{AtomicUsize, UnsafeCell};

/// No registration or wake in progress.
const WAITING: usize = 0;
/// A registration holds the cell.
const REGISTERING: usize = 0b01;
/// A wake holds the cell, or came during a registration.
const WAKING: usize = 0b10;

/// One task's waker.
///
/// The cell holds one waker. A registration by another waker takes the place of the
/// one before it, which is dropped and not woken. So two waits share a cell only
/// where a waker of either wakes both. That they are of one task does not give this:
/// a combinator may hand each of its futures a waker of its own. An exclusive borrow
/// keeps a cell to one wait; who registers through a shared one keeps to it himself.
///
/// Registrations do not run concurrently with each other: a registration that finds
/// another in progress does nothing.
/// Producers publish their input before [`wake`](Self::wake); the consumer
/// registers before it checks that input. A waker's clone and drop run with
/// the cell held, so they must not call into it.
///
/// A cell that goes drops the waker it holds, by its field's drop glue.
pub struct AtomicWaker {
    state: AtomicUsize,
    waker: UnsafeCell<Option<Waker>>,
}

#[expect(unsafe_code, reason = "the waker is reached only under the state word")]
// SAFETY: a `Waker` is `Send + Sync`, and every access to `waker` holds
// `REGISTERING` or `WAKING` won from `WAITING`, which exclude each other.
unsafe impl Sync for AtomicWaker {}

impl AtomicWaker {
    /// The empty cell.
    pub const fn new() -> Self {
        Self {
            state: AtomicUsize::new(WAITING),
            waker: UnsafeCell::new(None),
        }
    }

    /// Make `waker` the one the next [`wake`](Self::wake) calls.
    ///
    /// A wake in progress, or one that comes during this call, wakes `waker`
    /// at once: the caller then checks its input and may look again.
    #[expect(unsafe_code, reason = "the winning exchange holds the waker")]
    #[optimize(speed)] pub fn register(&self, waker: &Waker) {
        // ORDERING: Acquire on success: the last holder of the cell gave it back with a Release
        // store of `WAITING`, so its use of the waker is over before this one. Acquire on
        // failure: `WAKING` was set by an AcqRel operation, so the caller, who is woken at once,
        // sees what the waking side did before it.
        match self
            .state
            .compare_exchange(WAITING, REGISTERING, Acquire, Acquire)
            .unwrap_or_else(|state| state)
        {
            WAITING => {
                // SAFETY: the exchange from `WAITING` holds the cell until the
                // state returns to `WAITING`: a wake only sets `WAKING` and
                // leaves the waker alone while `REGISTERING` is set.
                unsafe { self.store(waker) };
                // ORDERING: Release: the stored waker is seen by the `take` that finds `WAITING`.
                // Acquire, needed where it fails: as above, what the waking side did before.
                if self
                    .state
                    .compare_exchange(REGISTERING, WAITING, AcqRel, Acquire)
                    .is_err()
                {
                    // A wake came during the registration and did nothing. It
                    // owes a wake to the task `waker` names, which the stored
                    // waker names too: the cell is emptied as that wake would
                    // have emptied it, and `waker` carries it.
                    // SAFETY: `REGISTERING` is still set, as above.
                    let stored = unsafe { self.take_stored() };
                    // ORDERING: AcqRel: Release: the cell was emptied before the next holder
                    // has it. Acquire: with a wake that came since the failure above.
                    self.state.swap(WAITING, AcqRel);
                    waker.wake_by_ref();
                    drop(stored);
                }
            }
            WAKING => waker.wake_by_ref(),
            // Another registration holds the cell; the two do not run
            // concurrently by this type's contract. Memory stays safe.
            _ => {}
        }
    }

    /// Wake the registered task and empty the cell, if a task is registered.
    #[optimize(speed)] pub fn wake(&self) {
        if let Some(waker) = self.take() {
            waker.wake();
        }
    }

    /// Empty the cell and return its waker. While a registration is in
    /// progress this takes nothing and that registration wakes its task.
    #[expect(unsafe_code, reason = "the winning fetch holds the waker")]
    #[optimize(speed)] pub fn take(&self) -> Option<Waker> {
        // ORDERING: AcqRel: Acquire: the waker that a registration stored before its Release of
        // `WAITING`. Release: a registration that finds `WAKING` sees what the caller did before.
        match self.state.fetch_or(WAKING, AcqRel) {
            WAITING => {
                // SAFETY: the fetch moved the state from `WAITING` to `WAKING`,
                // so this context holds the cell until it clears `WAKING`.
                let waker = unsafe { self.take_stored() };
                // ORDERING: Release: the cell was emptied before the next holder has it.
                self.state.fetch_and(!WAKING, Release);
                waker
            }
            _ => None,
        }
    }

    /// Store `waker`, unless the cell holds one of the same task.
    ///
    /// # Safety
    /// The caller holds the cell.
    #[expect(unsafe_code, reason = "the caller holds the cell")]
    #[optimize(speed)] unsafe fn store(&self, waker: &Waker) {
        self.waker.with_mut(|stored| {
            // SAFETY: the caller holds the cell, by this function's contract.
            let stored: &mut Option<Waker> = unsafe { &mut *stored };
            match stored {
                Some(old) if old.will_wake(waker) => {}
                _ => *stored = Some(waker.clone()),
            }
        });
    }

    /// Empty the cell.
    ///
    /// # Safety
    /// The caller holds the cell.
    #[expect(unsafe_code, reason = "the caller holds the cell")]
    #[expect(
        clippy::disallowed_methods,
        reason = "the cell is a store of one waker, and this empties it"
    )]
    #[optimize(speed)] unsafe fn take_stored(&self) -> Option<Waker> {
        self.waker.with_mut(|stored| {
            // SAFETY: the caller holds the cell, by this function's contract.
            let stored: &mut Option<Waker> = unsafe { &mut *stored };
            stored.take()
        })
    }
}

impl Default for AtomicWaker {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for AtomicWaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AtomicWaker")
    }
}

#[cfg(all(test, feature = "loom"))]
mod model;
#[cfg(all(test, not(feature = "loom")))]
mod tests;
