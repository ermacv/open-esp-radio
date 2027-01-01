//! Typed addresses of storage retained for DMA.

use core::marker::PhantomData;

use oer_portable_values_bounded::bits::U32;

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
    /// A model address no hardware follows, for the tests of a host model.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn model(address: u32) -> Self {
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
    /// The referenced address.
    pub const fn address(self) -> DmaWindowAddress<L::Window> {
        self.address
    }

    /// The reference to the `L` at `address`: a whole value this crate's
    /// [`placed`](crate::placed) holds there, or a part of one, whose storage
    /// stays reserved for as long as the hardware may follow the reference.
    pub(crate) const fn within_placed(address: u32) -> Self {
        Self {
            address: DmaWindowAddress {
                address,
                window: PhantomData,
            },
            layout: PhantomData,
        }
    }

    /// A model reference no hardware follows, for the tests of a host model.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn model(address: u32) -> Self {
        Self {
            address: DmaWindowAddress {
                address,
                window: PhantomData,
            },
            layout: PhantomData,
        }
    }

    /// The address of the byte `offset` bytes into the referenced `L`.
    ///
    /// The caller, in this crate, gives an `offset` below `size_of::<L>()`:
    /// the byte lies inside the `L` this reference names, so inside its
    /// window, and the sum does not wrap.
    #[optimize(speed)] pub(crate) const fn byte_within(self, offset: u32) -> DmaWindowAddress<L::Window> {
        DmaWindowAddress {
            address: self.address.address.wrapping_add(offset),
            window: PhantomData,
        }
    }
}

/// A run of `N` items of a layout lies in the layout's window.
impl<L: DmaLayout, const N: usize> DmaLayout for [L; N] {
    type Window = L::Window;
}

/// Two layouts of one window placed together lie in it.
impl<A: DmaLayout, B: DmaLayout<Window = A::Window>> DmaLayout for (A, B) {
    type Window = A::Window;
}

/// `bytes` in 32 bits, where a check of the build has said that they hold it.
const fn word(bytes: usize) -> u32 {
    U32::<32>::field_usize::<0>(bytes).get()
}

impl<L: DmaLayout, const N: usize> DmaRef<[L; N]> {
    /// The bytes between two items: the layout's size. The whole run is
    /// within the address width.
    const STRIDE: u32 = match N.checked_mul(size_of::<L>()) {
        Some(run) if run <= u32::MAX as usize => word(size_of::<L>()),
        _ => panic!("a placed run fits the address width"),
    };

    /// The reference to item `at` of the run, which lies `at` strides into
    /// it: the items of an array lie back to back.
    #[optimize(speed)] pub fn element(self, at: oer_portable_values_bounded::Index<N>) -> DmaRef<L> {
        // `at < N`: below the run's size, which `STRIDE` checked.
        DmaRef::within_placed(
            self.byte_within(at.to_u32().wrapping_mul(Self::STRIDE))
                .get(),
        )
    }
}

impl<A: DmaLayout, B: DmaLayout<Window = A::Window>> DmaRef<(A, B)> {
    /// The references to the pair's two values, where the compiler laid them.
    pub(crate) const fn pair(self) -> (DmaRef<A>, DmaRef<B>) {
        const {
            if size_of::<(A, B)>() > u32::MAX as usize {
                panic!("a placed pair fits the address width");
            }
        }
        (
            DmaRef::within_placed(
                self.byte_within(word(core::mem::offset_of!((A, B), 0)))
                    .get(),
            ),
            DmaRef::within_placed(
                self.byte_within(word(core::mem::offset_of!((A, B), 1)))
                    .get(),
            ),
        )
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
