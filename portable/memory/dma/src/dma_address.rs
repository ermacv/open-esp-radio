//! Typed addresses of storage retained for DMA.

use core::marker::PhantomData;

/// The RAM region a chip's DMA engines reach, as the generated `layouts`
/// module of its PAC names it.
pub trait DmaWindow {
    /// The region's addresses.
    const RANGE: core::ops::Range<u32>;
}

/// An address inside the DMA window `W` whose memory stays reserved for
/// the hardware while it may read the address, as the hardware reads it.
pub struct DmaWindowAddress<W: DmaWindow> {
    address: u32,
    window: PhantomData<fn() -> W>,
}

impl<W: DmaWindow> DmaWindowAddress<W> {
    /// The address `address`.
    ///
    /// # Safety
    ///
    /// `address` lies inside `W::RANGE`, in a static placed there or a
    /// buffer lent to the hardware, which stays reserved for as long as the
    /// hardware may read the address.
    #[expect(unsafe_code, reason = "the caller promises a placed address")]
    pub const unsafe fn new_unchecked(address: u32) -> Self {
        Self {
            address,
            window: PhantomData,
        }
    }

    /// The address as the hardware reads it.
    pub const fn get(self) -> u32 {
        self.address
    }
}

impl<W: DmaWindow> Clone for DmaWindowAddress<W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W: DmaWindow> Copy for DmaWindowAddress<W> {}

impl<W: DmaWindow> PartialEq for DmaWindowAddress<W> {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address
    }
}

impl<W: DmaWindow> Eq for DmaWindowAddress<W> {}

impl<W: DmaWindow> core::hash::Hash for DmaWindowAddress<W> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.address.hash(state);
    }
}

impl<W: DmaWindow> core::fmt::Debug for DmaWindowAddress<W> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("DmaWindowAddress")
            .field(&self.address)
            .finish()
    }
}

/// A memory layout placed only in its DMA window, which a [`DmaRef`] may
/// point at.
pub trait DmaLayout {
    /// The window the layout lies in.
    type Window: DmaWindow;
}

/// The address of an `L` inside its DMA window.
pub struct DmaRef<L: DmaLayout> {
    address: DmaWindowAddress<L::Window>,
    layout: PhantomData<fn() -> L>,
}

impl<L: DmaLayout> DmaRef<L> {
    /// The reference to the `L` at `address`.
    ///
    /// # Safety
    ///
    /// An `L`, aligned as `L` requires, lies at `address`, which is an
    /// address as [`DmaWindowAddress::new_unchecked`] asks, for as long as
    /// the hardware may follow the reference.
    #[expect(unsafe_code, reason = "the caller promises a placed layout")]
    pub const unsafe fn new_unchecked(address: u32) -> Self {
        Self {
            address: DmaWindowAddress {
                address,
                window: PhantomData,
            },
            layout: PhantomData,
        }
    }

    /// The referenced address.
    pub const fn address(self) -> DmaWindowAddress<L::Window> {
        self.address
    }

    /// A model reference no hardware follows, for this crate's tests.
    #[cfg(test)]
    pub(crate) const fn model(address: u32) -> Self {
        Self {
            address: DmaWindowAddress {
                address,
                window: PhantomData,
            },
            layout: PhantomData,
        }
    }

    /// The address of item `at` of the referenced `L`, a run of `N`
    /// items `E` from its first byte: `at * size_of::<E>()` bytes into it.
    /// That the run fits the `L` is checked when the types are chosen, so
    /// the address lies inside the `L`, inside its window; that the items
    /// lie there is the `L`'s layout, its owner's.
    pub fn item<E, const N: usize>(
        self,
        at: oer_portable_values_bounded::Index<N>,
    ) -> DmaWindowAddress<L::Window> {
        let stride: u32 = const {
            match N.checked_mul(size_of::<E>()) {
                Some(run) if run <= size_of::<L>() && run <= u32::MAX as usize => {}
                _ => panic!("the run of items lies inside the layout"),
            }
            // The run fits a word, so the item's size does.
            size_of::<E>() as u32
        };
        // `at < N` and `N * stride` fits the layout and a word: the product
        // does not saturate.
        self.byte_within(at.to_u32().saturating_mul(stride))
    }

    /// The address of the byte `offset` bytes into the referenced `L`.
    ///
    /// The caller, in this crate, gives an `offset` below `size_of::<L>()`:
    /// the byte lies inside the `L` this reference names, so inside its
    /// window, and the sum does not wrap.
    pub(crate) const fn byte_within(self, offset: u32) -> DmaWindowAddress<L::Window> {
        DmaWindowAddress {
            address: self.address.address.wrapping_add(offset),
            window: PhantomData,
        }
    }
}

impl<L: DmaLayout> Clone for DmaRef<L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L: DmaLayout> Copy for DmaRef<L> {}

impl<L: DmaLayout> PartialEq for DmaRef<L> {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address
    }
}

impl<L: DmaLayout> Eq for DmaRef<L> {}

impl<L: DmaLayout> core::fmt::Debug for DmaRef<L> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("DmaRef")
            .field(&self.address)
            .finish()
    }
}

#[cfg(test)]
mod item_tests {
    use super::{DmaLayout, DmaRef, DmaWindow};
    use oer_portable_values_bounded::Index;

    struct Window;

    impl DmaWindow for Window {
        const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
    }

    /// Three items of twelve bytes.
    struct Items(#[expect(dead_code, reason = "the layout's bytes")] [[u8; 12]; 3]);

    impl DmaLayout for Items {
        type Window = Window;
    }

    #[test]
    fn an_item_lies_its_index_times_the_stride_into_the_layout() {
        let place = DmaRef::<Items>::model(0x4000_1000);
        let addresses = Index::<3>::every().map(|at| place.item::<[u8; 12], 3>(at).get());
        assert_eq!(addresses, [0x4000_1000, 0x4000_100c, 0x4000_1018]);
    }
}
