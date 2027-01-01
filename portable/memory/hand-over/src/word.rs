//! What a cursor lies in: the one thing that differs between a queue whose ends
//! are in one context and one whose ends preempt each other.
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::sync::atomic::Ordering;

use oer_portable_memory_waker::cell::{AtomicUsize, fence};

/// A cursor's word. Each has one writer, the side whose cursor it is.
///
/// - [`AtomicUsize`]: the ends may preempt each other, or stand on two harts.
///   The queue is `Sync` for `T: Send`, so its ends are `Send`.
/// - [`Cell<usize>`]: both ends are in one context. The queue is never `Sync`,
///   so its ends, which borrow it, are never `Send`: one that is carried to
///   another context does not build. The queue itself is `Send` for `T: Send`,
///   as it is before its split.
///
/// ```compile_fail,E0277
/// use core::cell::Cell;
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// fn shared(_: impl Sync) {}
/// shared(AffineSpscQueue::<u8, 1, Cell<usize>>::of_words());
/// ```
///
/// ```
/// use core::sync::atomic::AtomicUsize;
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// fn shared(_: impl Sync) {}
/// shared(AffineSpscQueue::<u8, 1, AtomicUsize>::of_words());
/// ```
///
/// The queue's one `unsafe` trusts these orders, so nobody else writes a word.
pub trait Word: sealed::Sealed {
    /// A cursor at its beginning.
    const ZERO: Self;
    /// Its writer reads it.
    fn own(&self) -> usize;
    /// The other side reads it, and with it all that was written before it was
    /// [published](Self::publish).
    fn theirs(&self) -> usize;
    /// Its writer moves it, behind all it wrote and read before.
    fn publish(&self, value: usize);
    /// Say that this side waits. What the other did before is seen by the
    /// caller's next look, or it sees this ([`Self::was_raised`]).
    fn raise(&self);
    /// Whether the other side waits; it does no more.
    fn was_raised(&self) -> bool;
}

impl Word for AtomicUsize {
    const ZERO: Self = Self::new(0);

    #[inline]
    #[optimize(speed)] fn own(&self) -> usize {
        // ORDERING: Relaxed: a side reads its own cursor, which only it writes. The one cursor that
        // changes its side, that of an exchange's questions, does so behind a word of the exchange,
        // which orders the two.
        self.load(Ordering::Relaxed)
    }
    #[inline]
    #[optimize(speed)] fn theirs(&self) -> usize {
        // ORDERING: Acquire: pairs with the other side's `Release` in `publish`,
        // so the slot its cursor passed is written, or read, before this side
        // reaches it.
        self.load(Ordering::Acquire)
    }
    #[inline]
    #[optimize(speed)] fn publish(&self, value: usize) {
        // ORDERING: Release: the write or the read of the slot comes before the
        // cursor that tells of it.
        self.store(value, Ordering::Release);
    }
    #[inline]
    fn raise(&self) {
        self.store(1, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }
    #[inline]
    #[optimize(speed)] fn was_raised(&self) -> bool {
        fence(Ordering::SeqCst);
        // Read before it is cleared: a word that nobody raised is not written, so what the raiser
        // orders behind its word is never a zero of this side.
        self.load(Ordering::SeqCst) != 0 && self.swap(0, Ordering::SeqCst) != 0
    }
}

impl Word for Cell<usize> {
    const ZERO: Self = Self::new(0);

    #[inline]
    #[optimize(speed)] fn own(&self) -> usize {
        self.get()
    }
    #[inline]
    #[optimize(speed)] fn theirs(&self) -> usize {
        self.get()
    }
    #[inline]
    #[optimize(speed)] fn publish(&self, value: usize) {
        self.set(value);
    }
    #[inline]
    fn raise(&self) {
        self.set(1);
    }
    #[inline]
    #[optimize(speed)] fn was_raised(&self) -> bool {
        self.replace(0) != 0
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for oer_portable_memory_waker::cell::AtomicUsize {}
    impl Sealed for core::cell::Cell<usize> {}
}
