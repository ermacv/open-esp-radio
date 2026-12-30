//! A place for one that waits now and then for what many give back.

use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use core::task::Waker;

use crate::AtomicWaker;
use crate::cell::{AtomicU32, fence};

/// Nobody waits. The cell of the waker is the waiter's to write.
const NOBODY: u32 = 0;
/// Somebody waits, whose waker lies in the cell.
const WAITS: u32 = 1;
/// One that gave something back takes the waker out, and wakes by it behind that.
const TELLS: u32 = 2;

/// Whether somebody waits, and who.
///
/// Many give back, wherever they run, and mostly nobody waits: then each reads one word. One task waits: it
/// writes itself here by [`wait`](Self::wait), looks again, and is woken once by who gives back next.
///
/// It may interrupt who tells it, which an [`AtomicWaker`] alone does not allow: it finds that one about to
/// wake, and does nothing, for the wake is behind. It does not wake itself, so the other goes on.
pub struct Waiter {
    waits: AtomicU32,
    waker: AtomicWaker,
}

impl Waiter {
    /// Nobody waits.
    pub const fn new() -> Self {
        Self {
            waits: AtomicU32::new(NOBODY),
            waker: AtomicWaker::new(),
        }
    }

    /// The one task waits from now on, until it is told, and `waker` wakes it. It looks behind this for what
    /// it waits for: what was given back before is not told.
    ///
    /// One that found it meanwhile some other way is told all the same, once.
    ///
    /// One that waits already is told by the waker that it gave first, so all that are given here wake one
    /// task.
    pub fn wait(&self, waker: &Waker) {
        // ORDERING: Acquire: pairs with the Release by which a teller says that it is done with the cell, so
        // the registration below finds that free.
        // Where it waits already its waker lies there, and may be taken out now: a registration beside that would
        // leave the one who tells without a waker. Where it is told now, the wake is behind.
        if self.waits.load(Acquire) == NOBODY {
            self.waker.register(waker);
            // ORDERING: Release: who finds the word takes the waker that was stored.
            self.waits.store(WAITS, Release);
        }
        // ORDERING: the caller looks behind this; who gives back says so before its own fence in `tell`. So
        // either this look finds it, or that one finds the word.
        fence(core::sync::atomic::Ordering::SeqCst);
    }

    /// Something was given back, which `tell`'s caller did before: who waits is woken.
    pub fn tell(&self) {
        // ORDERING: as in `wait`.
        fence(core::sync::atomic::Ordering::SeqCst);
        // ORDERING: Relaxed: the exchange below has the order, where somebody waits.
        if self.waits.load(Relaxed) != WAITS {
            return;
        }
        // ORDERING: Acquire: the waker that was stored before the word. Relaxed on failure: another tells.
        if self
            .waits
            .compare_exchange(WAITS, TELLS, Acquire, Relaxed)
            .is_err()
        {
            return;
        }
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::mark(2);
        let waker = self.waker.take();
        // ORDERING: Release: the cell is free before the next registration.
        self.waits.store(NOBODY, Release);
        // Behind that word: one that interrupts here and waits again is written there anew.
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Default for Waiter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(test, feature = "loom"))]
mod model;
#[cfg(all(test, not(feature = "loom")))]
mod tests;
