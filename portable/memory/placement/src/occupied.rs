//! A place in which a value stays, and the handle that says it is there.
#![expect(
    unsafe_code,
    reason = "the handle's borrow of its place is the proof that the place holds a value"
)]

use core::{
    fmt,
    mem::MaybeUninit,
    ops::{Deref, DerefMut},
    ptr,
};

/// A place that holds a value: made by filling the place, given up by
/// [`Occupied::vacate`], which hands the value and the empty place back.
///
/// Who holds which says the state: the handle is the value in its place,
/// the bare place is empty. A handle let go drops its value where it lies, so
/// what a value's end does (a key erases itself, a buffer goes home) is done
/// whoever lets it go. [`Occupied::vacate`] drops nothing.
///
/// A vacated handle is gone (`tests/ui/occupied_vacated_is_gone.rs`), and
/// an occupied place is not filled again
/// (`tests/ui/occupied_place_fills_once.rs`).
pub struct Occupied<'p, T> {
    place: &'p mut MaybeUninit<T>,
}

impl<'p, T> Occupied<'p, T> {
    /// Write `value` into `place`; the handle is the place, now holding it.
    pub fn fill(place: &'p mut MaybeUninit<T>, value: T) -> Self {
        place.write(value);
        Self { place }
    }

    /// The value out, and its place back, empty.
    #[expect(
        clippy::disallowed_types,
        reason = "the value and its place leave to the caller, and with them all that the handle's destructor would drop: no guard is forgotten"
    )]
    pub fn vacate(self) -> (T, &'p mut MaybeUninit<T>) {
        let handle = core::mem::ManuallyDrop::new(self);
        // SAFETY: the field is read once, out of a handle that nobody reaches
        // again and whose destructor does not run: the borrow of the place
        // stays the only one.
        let place = unsafe { ptr::read(&raw const handle.place) };
        // SAFETY: a handle exists only after `fill` wrote its place, and it
        // held the place's one unique borrow for `'p`, so nothing else has
        // emptied or written it since. The handle is consumed here without its
        // destructor, and the place goes back as `MaybeUninit`, whose type says
        // it holds nothing: the value read out is neither read nor dropped again.
        let value = unsafe { place.assume_init_read() };
        (value, place)
    }
}

impl<T> Deref for Occupied<'_, T> {
    type Target = T;

    #[optimize(speed)] fn deref(&self) -> &T {
        // SAFETY: `fill` wrote the place, and the handle's unique borrow
        // keeps it so until `vacate` consumes the handle.
        unsafe { self.place.assume_init_ref() }
    }
}

impl<T> DerefMut for Occupied<'_, T> {
    #[optimize(speed)] fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as `deref`, with the handle borrowed uniquely.
        unsafe { self.place.assume_init_mut() }
    }
}

/// As its value says itself.
impl<T: fmt::Debug> fmt::Debug for Occupied<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(formatter)
    }
}

impl<T> Drop for Occupied<'_, T> {
    fn drop(&mut self) {
        // SAFETY: as `deref_mut`. A handle is dropped once, and one that
        // `vacate` emptied is not dropped: the value goes here and nowhere
        // else, and nobody reads the place as filled after it.
        unsafe { self.place.assume_init_drop() }
    }
}

#[cfg(test)]
mod tests;
