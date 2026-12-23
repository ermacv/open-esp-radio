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
//! one initializer the platform's macro, which names the sections, gives such
//! a static. The image linker checks the result: a zeroed input section that
//! carries an initializer fails the link.

use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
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
// SAFETY: the cell offers no access but its one claim, exclusive (`take`) or
// shared (`try_share`), which gives the value to one caller only (`taken` swaps
// once). Only that caller's thread ever touches it: the zero value was made by
// no thread and a runtime value is written by the claimant; handing the
// `&'static mut T` or the `Sole<T>` on needs `T: Send`.
// `static_cell::StaticCell` rests on the same argument.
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

    /// The value, the first time, for a place that hardware writes too:
    /// shared from the claim on, since an exclusive reference would promise
    /// that nobody else writes it. `None` once claimed.
    #[expect(unsafe_code, reason = "the first claimant receives the only reference")]
    pub fn try_share(&'static self) -> Option<Sole<T>> {
        // ORDERING: as in `try_take`.
        if self.taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        // SAFETY: the swap above returned false exactly once, so no exclusive
        // reference to `value` exists or will be created.
        Some(Sole(unsafe { &*self.value.get() }))
    }
}

/// The one reference to a claimed static's value, shared though nobody else
/// has it: whoever else writes the value, a device, breaks no promise of it.
/// What the value lets a shared reference change (a volatile cell), its holder
/// changes.
///
/// It is not copied, so there stays one:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_placement::zeroed::ZeroedStatic;
/// static WORD: ZeroedStatic<u32> = ZeroedStatic::new();
/// let one = WORD.try_share().unwrap();
/// let other = one;
/// let _both = (one, other);
/// ```
pub struct Sole<T: 'static>(&'static T);

#[expect(unsafe_code, reason = "the one reference goes where its value may")]
// SAFETY: a `Sole` is made only by its static's one claim and is neither
// `Clone` nor `Copy`; `deref` lends no longer than it is borrowed, and
// `into_ref` ends it. So the value has no other reference on the thread it
// leaves, and sending it is sending the value.
unsafe impl<T: Send> Send for Sole<T> {}

impl<T> Sole<T> {
    /// The reference itself, which stays on its thread unless `T: Sync`.
    pub const fn into_ref(self) -> &'static T {
        self.0
    }
}

impl<T> core::ops::Deref for Sole<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0
    }
}

impl<T> ZeroedStatic<MaybeUninit<T>> {
    /// Claim the storage once and move `value` into it; panics on a second
    /// claim.
    pub fn init(&'static self, value: T) -> &'static mut T {
        self.take().write(value)
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicU32;
    use static_assertions::assert_not_impl_any;

    use super::*;

    #[test]
    fn a_zeroed_static_starts_unclaimed_and_hands_its_zero_value_once() {
        static CELL: ZeroedStatic<[AtomicU32; 4]> = ZeroedStatic::new();
        let value = CELL.take();
        assert!(value.iter().all(|word| word.load(Ordering::Relaxed) == 0));
        assert!(CELL.try_take().is_none());
    }

    #[test]
    fn a_shared_claim_is_the_one_claim() {
        static SHARED: ZeroedStatic<[AtomicU32; 4]> = ZeroedStatic::new();
        let value = SHARED.try_share().unwrap();
        value[1].store(7, Ordering::Relaxed);
        assert!(SHARED.try_take().is_none());
        assert!(SHARED.try_share().is_none());
        assert_eq!(value.into_ref()[1].load(Ordering::Relaxed), 7);

        static TAKEN: ZeroedStatic<u32> = ZeroedStatic::new();
        assert!(TAKEN.try_take().is_some());
        assert!(TAKEN.try_share().is_none());
    }

    #[test]
    fn a_write_from_outside_leaves_a_shared_claim_whole() {
        static WORD: ZeroedStatic<UnsafeCell<u32>> = ZeroedStatic::new();
        let value = WORD.try_share().unwrap();
        // The device's own way to the place, made of the static and not of
        // the claim.
        let device = WORD.value.get().cast::<u32>();
        // The holder writes first: an exclusive reference above it would be in
        // use from here, and the device's write would end it.
        #[expect(unsafe_code, reason = "the claimant's write of its cell")]
        // SAFETY: one thread, and no exclusive reference to the word.
        unsafe {
            value.get().write_volatile(3);
        }
        #[expect(unsafe_code, reason = "the test is the device")]
        // SAFETY: the static's own word; no reference to it is live over the
        // write but the claim's, whose word is a cell.
        unsafe {
            device.write_volatile(5);
        }
        #[expect(unsafe_code, reason = "the claimant's read of its cell")]
        // SAFETY: one thread, and no exclusive reference to the word.
        let read = unsafe { value.get().read_volatile() };
        assert_eq!(read, 5);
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

    // It is sent as the value is: a second one would stay behind on the thread the
    // value left, and a value that stays on its thread stays with it.
    assert_not_impl_any!(Sole<()>: Clone, Copy);
    assert_not_impl_any!(Sole<*mut ()>: Send);
}
