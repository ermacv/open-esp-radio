//! Statics in regions the boot zeroes.
//!
//! A board's linker script places some statics, by section name, in regions
//! the boot clears instead of loading (`NOLOAD`): their initializer never
//! reaches the device. Such a static must therefore start as all zero bytes,
//! and those bytes must be a valid value that means what the constructor
//! means. [`Zeroable`] (bytemuck's marker, the one esp-hal's
//! `#[ram(zeroed)]` requires) marks the types for which that holds;
//! `#[derive(bytemuck::Zeroable)]` accepts a struct whose fields all are, or
//! an enum with an integer `repr` and a zero discriminant. [`zeroed`] is the
//! one initializer [`zeroed_static!`](crate::zeroed_static) gives such a
//! static. The image linker checks the result: a zeroed input section that
//! carries an initializer fails the link.

use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};

pub use bytemuck::Zeroable;

/// The all-zero value of `T`, its initial state; usable in a `static`
/// initializer, where `Zeroable::zeroed` is not.
pub const fn zeroed<T: Zeroable>() -> T {
    bytemuck::zeroed()
}

/// A static, in a region the boot zeroes, that one owner claims once.
///
/// It starts as [`zeroed`]; [`Self::take`] hands out the value the first
/// time. A value set at runtime is a `ZeroedStatic<MaybeUninit<T>>` that the
/// claimant writes.
#[derive(Zeroable)]
pub struct ZeroedStatic<T> {
    taken: AtomicBool,
    value: UnsafeCell<T>,
}

#[expect(unsafe_code, reason = "the cell hands its value to one claimant")]
// SAFETY: the cell offers no access but `take`, which gives the value to one
// caller only (`taken` swaps once). Only that caller's thread ever touches
// it: the zero value was made by no thread and a runtime value is written
// by the claimant; handing the `&'static mut T` on needs `T: Send` by the
// ordinary rules. `static_cell::StaticCell` rests on the same argument.
unsafe impl<T> Sync for ZeroedStatic<T> {}

impl<T: Zeroable> ZeroedStatic<T> {
    /// The unclaimed cell with the zero value.
    pub const fn new() -> Self {
        zeroed()
    }
}

impl<T: Zeroable> Default for ZeroedStatic<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ZeroedStatic<T> {
    /// The value, the first time; panics on a second claim.
    #[expect(
        clippy::expect_used,
        reason = "documented panic: a second claim of a once-claimed static is a defect of the caller"
    )]
    pub fn take(&'static self) -> &'static mut T {
        self.try_take().expect("a zeroed static is claimed once")
    }

    /// The value, the first time; `None` once claimed.
    #[expect(unsafe_code, reason = "the first claimant receives the only reference")]
    #[expect(
        clippy::mut_from_ref,
        reason = "a take-once cell: the swap of `taken` makes this the only reference"
    )]
    pub fn try_take(&'static self) -> Option<&'static mut T> {
        // ORDERING: AcqRel, stronger than it needs: the static is claimed once
        // and never given back, so no earlier holder's writes are to be seen;
        // only one swap answers `false`.
        if self.taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        // SAFETY: the swap above returned false exactly once, so no other
        // reference to `value` exists or will be created.
        Some(unsafe { &mut *self.value.get() })
    }
}

impl<T> ZeroedStatic<MaybeUninit<T>> {
    /// Claim the storage once and move `value` into it; panics on a second
    /// claim.
    pub fn init(&'static self, value: T) -> &'static mut T {
        self.take().write(value)
    }
}

const ONCE_EMPTY: u8 = 0;
const ONCE_WRITING: u8 = 1;
const ONCE_READY: u8 = 2;

/// A shared value in a region the boot zeroes, written once at runtime.
///
/// Zero bytes are the empty cell, whatever `T`'s own layout: the value is
/// `MaybeUninit` until [`Self::publish`] writes it, so a type without a
/// zero representation (a waker, a mutex) can live in a zeroed static that an
/// interrupt reads with [`Self::get`].
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct ZeroedOnce<T> {
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
}

#[expect(unsafe_code, reason = "the value is shared only once written")]
// SAFETY: readers get `&T` only after the `ONCE_READY` publication, so the
// cell shares a `T` across threads (`T: Sync`) that one thread wrote and
// others may drop never (`T: Send` for the writer's hand-over).
unsafe impl<T: Send + Sync> Sync for ZeroedOnce<T> {}

impl<T> ZeroedOnce<T> {
    /// The empty cell: all zero bytes.
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(ONCE_EMPTY),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// The value, once written; never waits, so an interrupt may call it.
    #[inline(always)]
    #[expect(unsafe_code, reason = "the value is read only after its publication")]
    pub fn get(&self) -> Option<&T> {
        // ORDERING: Acquire: pairs with the writer's `Release` store of
        // `ONCE_READY`, so the reference below reads the written value.
        if self.state.load(Ordering::Acquire) != ONCE_READY {
            return None;
        }
        // SAFETY: the value is never written again after `ONCE_READY`, so a
        // shared reference to the place aliases no write.
        let place = unsafe { &*self.value.get() };
        // SAFETY: `ONCE_READY` is stored with Release only after the value
        // was written, and this call observed it.
        Some(unsafe { place.assume_init_ref() })
    }

    /// Write `value` if no one has, and answer it back otherwise: a value
    /// published already, or another write in progress. It never waits, and
    /// the value written stays.
    ///
    /// # Errors
    /// The cell is taken: `value` comes back.
    #[expect(unsafe_code, reason = "the winning exchange is the only writer")]
    pub fn publish(&self, value: T) -> Result<(), T> {
        // ORDERING: Acquire on success, stronger than it needs: nothing is
        // published before the write, and readers wait for `ONCE_READY`,
        // stored with `Release` below. Relaxed on failure: a refused writer
        // reads nothing.
        if self
            .state
            .compare_exchange(
                ONCE_EMPTY,
                ONCE_WRITING,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return Err(value);
        }
        // SAFETY: the exchange to `ONCE_WRITING` succeeded once; no reader
        // sees the value before `ONCE_READY`.
        unsafe { (*self.value.get()).write(value) };
        // ORDERING: Release: the value written above is seen by a reader whose
        // `Acquire` load finds `ONCE_READY`.
        self.state.store(ONCE_READY, Ordering::Release);
        Ok(())
    }
}

impl<T> Default for ZeroedOnce<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for ZeroedOnce<T> {
    #[expect(unsafe_code, reason = "a ready cell owns its value")]
    fn drop(&mut self) {
        if *self.state.get_mut() == ONCE_READY {
            // SAFETY: `ONCE_READY` means the value was written; `&mut self`
            // excludes every reader.
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

/// Declare statics in a region the boot zeroes: each starts as
/// [`zeroed`](crate::zeroed::zeroed), so its type must be
/// [`Zeroable`](crate::zeroed::Zeroable) and no non-zero initializer can be
/// written. The macro names the section, so the caller writes no `unsafe`
/// attribute; `static mut` is accepted for storage handed to hardware or
/// assembly by address.
///
/// ```ignore
/// oer_portable_memory::zeroed_static! {
///     /// Placement: packet payloads live in the PSRAM tier.
///     static POOL: ZeroedStatic<Storage> = zeroed in ".psram.bss.pool";
/// }
/// ```
#[macro_export]
macro_rules! zeroed_static {
    () => {};
    (
        $(#[$meta:meta])*
        $vis:vis static mut $name:ident: $ty:ty = zeroed in $section:literal;
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        #[unsafe(link_section = $section)]
        $vis static mut $name: $ty = $crate::zeroed::zeroed();
        $crate::zeroed_static! { $($rest)* }
    };
    (
        $(#[$meta:meta])*
        $vis:vis static $name:ident: $ty:ty = zeroed in $section:literal;
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        #[unsafe(link_section = $section)]
        $vis static $name: $ty = $crate::zeroed::zeroed();
        $crate::zeroed_static! { $($rest)* }
    };
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicU32;

    use super::*;

    #[test]
    fn a_write_in_progress_refuses_a_second_and_gives_it_back() {
        let cell = ZeroedOnce::<u8>::new();
        cell.state.store(ONCE_WRITING, Ordering::Release);
        assert_eq!(cell.publish(2), Err(2));
        assert_eq!(cell.state.load(Ordering::Acquire), ONCE_WRITING);
        assert!(cell.get().is_none());
    }

    #[test]
    fn a_zeroed_once_cell_is_empty_until_written_once() {
        static CELL: ZeroedOnce<[u8; 4]> = zeroed();
        assert!(CELL.get().is_none());
        assert_eq!(CELL.publish([1, 2, 3, 4]), Ok(()));
        assert_eq!(CELL.publish([5, 6, 7, 8]), Err([5, 6, 7, 8]));
        assert_eq!(CELL.get(), Some(&[1, 2, 3, 4]));
    }

    #[test]
    fn dropping_a_written_once_cell_drops_its_value() {
        extern crate std;
        use std::rc::Rc;
        let shared = Rc::new(());
        {
            let cell = ZeroedOnce::new();
            assert!(cell.publish(Rc::clone(&shared)).is_ok());
            assert_eq!(Rc::strong_count(&shared), 2);
        }
        assert_eq!(Rc::strong_count(&shared), 1);
    }

    #[test]
    fn dropping_a_zeroed_written_once_cell_drops_its_value() {
        extern crate std;
        use std::rc::Rc;
        let shared = Rc::new(());
        {
            let cell: ZeroedOnce<Rc<()>> = zeroed();
            assert!(cell.publish(Rc::clone(&shared)).is_ok());
            assert_eq!(Rc::strong_count(&shared), 2);
        }
        assert_eq!(Rc::strong_count(&shared), 1);
    }

    #[test]
    fn a_zeroed_static_starts_unclaimed_and_hands_its_zero_value_once() {
        static CELL: ZeroedStatic<[AtomicU32; 4]> = ZeroedStatic::new();
        let value = CELL.take();
        assert!(value.iter().all(|word| word.load(Ordering::Relaxed) == 0));
        assert!(CELL.try_take().is_none());
    }

    #[test]
    fn a_runtime_value_is_written_into_uninitialized_zeroed_storage() {
        static CELL: ZeroedStatic<MaybeUninit<[u8; 3]>> = ZeroedStatic::new();
        let value = CELL.take().write([1, 2, 3]);
        assert_eq!(*value, [1, 2, 3]);
    }

    #[test]
    fn the_zero_initializer_is_all_zero_bytes() {
        let cell: ZeroedStatic<[u8; 16]> = ZeroedStatic::new();
        assert!(!cell.taken.load(Ordering::Relaxed));
        assert_eq!(cell.value.into_inner(), [0; 16]);
    }
}
