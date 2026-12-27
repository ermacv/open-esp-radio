//! Statics placed in a DMA window.
//!
//! A [`DmaStatic`] is a zero-initialised static the link places in the window
//! of its value's layout ([`DmaLayout::Window`]). It is declared by the
//! macro of the package that names the section, never by hand, and names the
//! right of its program that opens it, once, the value with its address: as a [`Placed`] where the hardware only
//! reads it, as a [`SharedPlaced`] where it writes it too. A part of a
//! placed value is placed too: [`Placed::split`] gives the two of a pair, and
//! [`DmaRef::element`] the items of a run. No address is compared with a
//! window or with a storage when the program runs: what a value's type says of
//! its parts is what its addresses are made of.

use oer_portable_memory_placement::{Place, Placed as OfSeries, Right, Sole, zeroed};

use crate::{DmaLayout, DmaRef};

/// A zero-initialised static placed in the DMA window of `T`, opened by the right `N`.
pub struct DmaStatic<N, T: DmaLayout>(Place<N, T>);

impl<N, T: DmaLayout + zeroed::Zeroable> DmaStatic<N, T> {
    /// The static, its value all zero.
    ///
    /// # Safety
    ///
    /// The value is a `static` in a section the link places inside
    /// `T::Window`: only the macro that names that section calls this. So the
    /// value's address is its address in the window for the image's life.
    #[doc(hidden)]
    #[expect(unsafe_code, reason = "the caller promises the placement")]
    pub const unsafe fn placed() -> Self {
        Self(Place::new(zeroed::zeroed()))
    }
}

impl<N: OfSeries, T: DmaLayout> DmaStatic<N, T> {
    /// The placed value, for the right this static names: for a value the hardware
    /// only reads.
    pub fn take(&'static self, right: Right<N>) -> Placed<T> {
        let value = self.0.take(right);
        Placed {
            at: DmaRef::within_placed(address(value)),
            value,
        }
    }

    /// The placed value, for the right this static names: for a value the hardware
    /// writes too.
    pub fn share(&'static self, right: Right<N>) -> SharedPlaced<T> {
        let value = self.0.share(right);
        SharedPlaced {
            at: DmaRef::within_placed(address(&*value)),
            value,
        }
    }
}

/// The address the hardware reads `value` at: its own, a pointer being as
/// wide as the hardware's address. The hardware reads and writes the memory
/// behind it, which the compiler does not see, so the pointer's provenance is
/// exposed with it: a write the hardware alone reads is kept.
#[cfg(target_pointer_width = "32")]
fn address<T: DmaLayout>(value: &T) -> u32 {
    u32::from_le_bytes(core::ptr::from_ref(value).expose_provenance().to_le_bytes())
}

/// A host's pointer is wider and a host has no window: its hardware is a
/// model, which reads a storage at a synthetic address ([`host_base`]).
#[cfg(not(target_pointer_width = "32"))]
const fn address<T: DmaLayout>(_value: &T) -> u32 {
    host_base::<T::Window>()
}

/// Where a host model's storage starts in the window `W`. Its low 20 bits
/// are not zero: a pointer that keeps only the low bits of an address reads
/// zero there as none.
#[cfg(any(not(target_pointer_width = "32"), test, feature = "test-support"))]
#[must_use]
pub const fn host_base<W: crate::DmaWindow>() -> u32 {
    W::RANGE.start.wrapping_add(0x1000)
}

/// A value placed in the DMA window of its layout, held alone, and its
/// address there: the hardware only reads it.
pub struct Placed<T: DmaLayout + 'static> {
    value: &'static mut T,
    at: DmaRef<T>,
}

impl<T: DmaLayout> core::fmt::Debug for Placed<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Placed").field(&self.at).finish()
    }
}

impl<T: DmaLayout> Placed<T> {
    /// Its address, which is no right to the value.
    pub const fn at(&self) -> DmaRef<T> {
        self.at
    }

    /// The value and its address.
    pub fn into_parts(self) -> (&'static mut T, DmaRef<T>) {
        (self.value, self.at)
    }

    /// A host model's value, as if placed at [`host_base`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn host(value: &'static mut T) -> Self {
        Self {
            value,
            at: DmaRef::within_placed(host_base::<T::Window>()),
        }
    }
}

impl<A: DmaLayout, B: DmaLayout<Window = A::Window>> Placed<(A, B)> {
    /// The two values of a pair placed together, each placed where the pair
    /// holds it.
    pub fn split(self) -> (Placed<A>, Placed<B>) {
        let Self { value, at } = self;
        let (first, second) = at.pair();
        let (a, b) = value;
        (
            Placed {
                value: a,
                at: first,
            },
            Placed {
                value: b,
                at: second,
            },
        )
    }
}

/// A value placed as a [`Placed`] is, which the hardware writes too: one
/// holder on the CPU, and a shared reference from the first on, since an
/// exclusive one would promise that nobody else writes the value.
pub struct SharedPlaced<T: DmaLayout + 'static> {
    value: Sole<T>,
    at: DmaRef<T>,
}

impl<T: DmaLayout> core::fmt::Debug for SharedPlaced<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("SharedPlaced").field(&self.at).finish()
    }
}

impl<T: DmaLayout> SharedPlaced<T> {
    /// The value and its address.
    pub fn into_parts(self) -> (Sole<T>, DmaRef<T>) {
        (self.value, self.at)
    }

    /// [`Self::host`], and the same value for the model of the hardware, which writes it too.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn host_beside(value: &'static T, at: u32) -> (Self, &'static T)
    where
        T: Sync,
    {
        let here = Self {
            value: Sole::beside(value),
            at: DmaRef::within_placed(at),
        };
        (here, value)
    }

    /// A host model's value, as if placed at `at`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn host(value: &'static mut T, at: u32) -> Self {
        Self {
            value: Sole::host(value),
            at: DmaRef::within_placed(at),
        }
    }
}

#[cfg(test)]
mod tests;
