//! First-writer publication without waiting for an interrupted writer.

use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    mem::MaybeUninit,
    sync::atomic::{AtomicU8, Ordering},
};

use crate::Single;

const EMPTY: u8 = 0;
const WRITING: u8 = 1;
const READY: u8 = 2;

/// A cell that names no right: whoever sets it asks, and may be refused
/// ([`OnceValue::set`]).
#[derive(Debug)]
pub enum Asked {}

/// One value retained by the first writer: by whoever sets it first
/// ([`Self::set`]), or by the one right `G` the cell names ([`Self::fill`]).
///
/// A higher-priority reader never waits for a preempted writer: `get` returns
/// `None` until publication completes, while `is_requested` already reports
/// the request. The caller supplies its own wake after `set`. Reset requires
/// exclusive access, after every endpoint of the previous epoch ended.
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct OnceValue<T, G = Asked> {
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
    right: PhantomData<fn(G)>,
}

#[expect(
    unsafe_code,
    reason = "one immutable value follows Release publication"
)]
// SAFETY: only the winning EMPTY -> WRITING CAS, or the one right the cell
// names, writes the value. Readers
// borrow a Sync payload only after Acquire observes READY. An owner that is
// not Sync remains opaque until exclusive destruction or reset. No shared
// operation mutates a published payload. Exclusive reset cannot overlap any
// shared access, and T: Send permits its cross-context ownership transfer.
unsafe impl<T: Send, G> Sync for OnceValue<T, G> {}

impl<T> OnceValue<T> {
    /// Publish once. A competing or later writer gets its whole value back.
    pub fn set(&self, value: T) -> Result<(), T> {
        self.initialize(|| value).map_err(|make| make())
    }

    fn initialize<F: FnOnce() -> T>(&self, make: F) -> Result<(), F> {
        // ORDERING: AcqRel on success, stronger than it needs: the winner
        // reads nothing another context wrote, and readers wait for READY,
        // stored with `Release` below. Acquire on failure, stronger than it
        // needs: a refused writer reads nothing.
        if self
            .state
            .compare_exchange(EMPTY, WRITING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(make);
        }
        let value = make();
        #[expect(unsafe_code, reason = "the winning writer owns the unpublished cell")]
        // SAFETY: this call alone changed EMPTY to WRITING; no reader accesses
        // the payload before READY and no other writer can enter this epoch.
        unsafe {
            (*self.value.get()).write(value)
        };
        // ORDERING: Release: the value written above is seen by a reader whose
        // `Acquire` load finds READY.
        self.state.store(READY, Ordering::Release);
        Ok(())
    }
}

impl<T, G: Single> OnceValue<T, G> {
    /// Publish the value, for the right the cell names. There is one such right, so
    /// nothing refuses it.
    pub fn fill(&self, right: G, value: T) {
        self.write(right, value);
    }

    /// [`fill`](Self::fill), and the value as every reader finds it.
    #[must_use = "`fill` publishes a value for its readers alone"]
    pub fn publish(&self, right: G, value: T) -> &T {
        self.write(right, value)
    }

    fn write(&self, right: G, value: T) -> &T {
        drop(right);
        #[expect(unsafe_code, reason = "the one right writes the unpublished cell")]
        // SAFETY: a value of `G` comes to be once in the program's life (`Single`)
        // and is used up here, and nothing else writes a cell that names one; no
        // reader reaches the place before READY. Nothing writes it after, so the
        // reference it leaves is shared from here on, as `get`'s.
        let value: &T = unsafe { (*self.value.get()).write(value) };
        // ORDERING: Release: the value written above is seen by a reader whose
        // `Acquire` load finds READY.
        self.state.store(READY, Ordering::Release);
        value
    }
}

impl<T, G> OnceValue<T, G> {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            right: PhantomData,
        }
    }

    /// Whether a writer claimed publication, including while preempted.
    pub fn is_requested(&self) -> bool {
        // ORDERING: Acquire, stronger than it needs: the answer reads no
        // payload; `get` takes its own `Acquire` before it reads.
        self.state.load(Ordering::Acquire) != EMPTY
    }

    /// The published value, or `None` at once before it is ready; never
    /// waits, so an interrupt may call it.
    #[inline(always)]
    pub fn get(&self) -> Option<&T>
    where
        T: Sync,
    {
        // ORDERING: Acquire: pairs with the writer's `Release` store of READY,
        // so the reference below reads the written value.
        if self.state.load(Ordering::Acquire) != READY {
            return None;
        }
        #[expect(unsafe_code, reason = "READY ends every write of the cell")]
        // SAFETY: no shared operation writes this cell after READY, so a
        // shared reference to the place aliases no write.
        let place = unsafe { &*self.value.get() };
        #[expect(
            unsafe_code,
            reason = "Acquire observed the immutable initialized payload"
        )]
        // SAFETY: READY follows initialization by the unique writer's Release
        // store, observed here.
        Some(unsafe { place.assume_init_ref() })
    }

    /// Begin a new epoch only after every old endpoint stopped borrowing it.
    pub fn reset(&mut self) {
        let ready = core::mem::replace(self.state.get_mut(), EMPTY) == READY;
        if ready {
            #[expect(
                unsafe_code,
                reason = "exclusive reset owns the initialized retained value"
            )]
            // SAFETY: READY contains the one initialized value, and exclusive
            // access ends all shared readers/writers. Clear state before Drop,
            // including if T's destructor unwinds.
            unsafe {
                self.value.get_mut().assume_init_drop()
            };
        }
    }
}

impl<T, G> Default for OnceValue<T, G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, G> Drop for OnceValue<T, G> {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use static_assertions::assert_not_impl_any;

    #[test]
    fn zeroed_storage_publishes_a_nonzeroable_payload_once() {
        let cell: OnceValue<&'static str> = crate::zeroed::zeroed();
        assert_eq!(cell.get(), None);
        assert!(!cell.is_requested());
        assert_eq!(cell.set("urgent"), Ok(()));
        assert_eq!(cell.get(), Some(&"urgent"));
        assert_eq!(cell.set("other"), Err("other"));
    }

    #[test]
    fn an_interrupted_writer_blocks_neither_the_reader_nor_a_competing_writer() {
        let value = OnceValue::new();
        assert!(!value.is_requested());
        assert_eq!(value.get(), None);
        assert!(
            value
                .initialize(|| {
                    assert!(value.is_requested());
                    assert_eq!(value.get(), None);
                    assert_eq!(value.set(9), Err(9));
                    7
                })
                .is_ok()
        );
        assert_eq!(value.get(), Some(&7));
        assert_eq!(value.set(8), Err(8));
        assert_eq!(value.get(), Some(&7));
    }

    #[test]
    fn only_an_exclusive_reset_starts_another_epoch() {
        let mut value = OnceValue::new();
        assert_eq!(value.set(7), Ok(()));
        value.reset();
        assert!(!value.is_requested());
        assert_eq!(value.get(), None);
        assert_eq!(value.set(8), Ok(()));
        assert_eq!(value.get(), Some(&8));
    }

    #[test]
    fn a_non_copy_owner_stays_retained_until_exclusive_destruction() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering as AtomicOrdering},
        };
        struct Counted(Arc<AtomicUsize>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.fetch_add(1, AtomicOrdering::SeqCst);
            }
        }
        let count = Arc::new(AtomicUsize::new(0));
        let mut retained = OnceValue::new();
        assert!(retained.set(Counted(count.clone())).is_ok());
        assert!(retained.is_requested());
        assert_eq!(count.load(AtomicOrdering::SeqCst), 0);
        retained.reset();
        assert_eq!(count.load(AtomicOrdering::SeqCst), 1);
        assert!(retained.set(Counted(count.clone())).is_ok());
        drop(retained);
        assert_eq!(count.load(AtomicOrdering::SeqCst), 2);
    }

    // A value that stays on its thread is not published to another.
    assert_not_impl_any!(OnceValue<*mut ()>: Sync);
}
