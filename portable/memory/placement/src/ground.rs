//! Memory that names no type, on which one value after another is laid.
#![expect(
    unsafe_code,
    reason = "octets that nobody reads are the empty place of a type they hold"
)]

use core::mem::MaybeUninit;

use bytemuck::Zeroable;

/// `N` octets for a value whose type no static can name.
///
/// A static's type names no lifetime but `'static`, so it holds no value with the
/// brand of one installation, nor with a borrow of one run. The ground is a static of
/// octets alone, opened by its program's right ([`Place`](crate::Place)). Each
/// installation lays its own value on it and gives it back with the end of its borrow:
///
/// ```
/// use core::cell::Cell;
/// use oer_portable_memory_placement::{Ground, Occupied, Place, Program, Right, zeroed::zeroed};
/// static GROUND: Place<Program, Ground<16>> = Place::new(zeroed());
/// fn start(right: Right<Program>) -> &'static mut Ground<16> {
///     GROUND.take(right)
/// }
/// fn run(ground: &mut Ground<16>, seen: &Cell<u32>) {
///     let held = Occupied::fill(ground.lay(), seen);
///     held.set(held.get() + 1);
/// }
/// let mut ground = Ground::new();
/// for _ in 0..2 {
///     let seen = Cell::new(0);
///     run(&mut ground, &seen);
///     assert_eq!(seen.get(), 1);
/// }
/// ```
///
/// It has no other operation: what a value left there is read by nobody. A secret
/// erases itself as it is dropped; the ground erases nothing.
///
/// It lies at an address of 16, which every value of the chip's code is content with.
/// What does not fit is refused at build (`tests/ui/ground_holds_its_value.rs`), and
/// two values do not lie on it at once (`tests/ui/ground_is_laid_once.rs`).
#[derive(Zeroable)]
#[repr(C, align(16))]
pub struct Ground<const N: usize> {
    octets: MaybeUninit<[u8; N]>,
}

impl<const N: usize> Ground<N> {
    /// The ground, with nothing on it.
    pub const fn new() -> Self {
        Self {
            octets: MaybeUninit::uninit(),
        }
    }

    /// The empty place of a `T` on this ground.
    pub const fn lay<T>(&mut self) -> &mut MaybeUninit<T> {
        const {
            if size_of::<T>() > N {
                panic!("the ground is smaller than what is laid on it");
            }
            if align_of::<T>() > align_of::<Self>() {
                panic!("the ground is aligned to less than what is laid on it");
            }
        }
        // SAFETY: the ground has the size and the alignment, checked above. Its octets
        // are borrowed whole and uniquely for as long as the place is lent, and nobody
        // else reaches them, the field being private. `MaybeUninit<T>` asks nothing of
        // them, and nothing here ever reads them: whatever `T` leaves, its padding or an
        // old value, they stay a `MaybeUninit`.
        unsafe { &mut *(&raw mut self.octets).cast::<MaybeUninit<T>>() }
    }
}

impl<const N: usize> Default for Ground<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
