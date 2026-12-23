//! Statics placed in the DMA window (`docs/hardware-memory.md`).
//!
//! [`dma_static!`](crate::dma_static!) declares a zero-initialised static in
//! the `.dma.bss.<block>` section of the block it names, a name it takes
//! from the layout's `section!`. The runtime's linker script (`runtime.x`,
//! rendered from the facts) gathers every such section into its `.dma.bss`
//! output, which lies in the region with the DMA property (the render
//! refuses it elsewhere), and asserts that it holds no address whose low DMA
//! address bits are zero (the register model's low-bits pointers).
//! A placed static is claimed once as a [`Placed`]: the proof a storage needs
//! before it publishes its own addresses to DMA hardware.

use oer_portable_memory_placement::zeroed::{Zeroable, ZeroedStatic};

/// A zero-initialised static placed in the DMA window, claimed once.
pub struct DmaStatic<T>(ZeroedStatic<T>);

impl<T: Zeroable> DmaStatic<T> {
    /// The unclaimed static.
    ///
    /// # Safety
    ///
    /// The value is a `static` in a `.dma.bss.<block>` section of a runtime
    /// image linked with the runtime's linker script: only
    /// [`dma_static!`](crate::dma_static!) calls this.
    #[doc(hidden)]
    #[expect(unsafe_code, reason = "the caller promises the placement")]
    pub const unsafe fn placed() -> Self {
        Self(ZeroedStatic::new())
    }
}

impl<T> DmaStatic<T> {
    /// The placed value, the first time; `None` once claimed.
    pub fn take(&'static self) -> Option<Placed<T>> {
        self.0.try_take().map(|value| Placed { value })
    }
}

/// The DMA address space of a claim: the field's own address on the chip,
/// the host model's synthetic one on a host.
#[cfg(target_arch = "riscv32")]
type ClaimSpace = crate::radio::ieee80211::dma::space::ChipDma;
#[cfg(not(target_arch = "riscv32"))]
type ClaimSpace = crate::radio::ieee80211::dma::space::HostDma;

#[expect(
    unsafe_code,
    reason = "the placement constructor's claim: a DMA static gives its value once, with its address"
)]
// SAFETY: `PlacedStatic` asks that `claim` give this static's value and no
// other, at most once, with that value's address in its window for as long
// as the value lives. The value is `take()`'s, which hands it out once
// (`ZeroedStatic::try_take`); a second claim is `None`. A `DmaStatic` is made
// only by `dma_static!` (`DmaStatic::placed` is `unsafe`), which puts it in a
// `.dma.bss.<block>` section; the runtime linker script places that section
// in `.dma.bss`, in the region the facts give the DMA property (the
// rendered `runtime.x`, whose render refuses it elsewhere), which proves
// that every address in it lies in the window. A
// static lives for the whole image, so the address stays the value's.
unsafe impl<T> oer_portable_memory_dma::arena::PlacedStatic<T> for DmaStatic<T>
where
    T: crate::layouts::DmaLayout<Window = crate::layouts::DmaWindow>,
{
    fn claim(&'static self) -> Option<(&'static mut T, crate::layouts::DmaRef<T>)> {
        use crate::radio::ieee80211::dma::space::DmaSpace as _;
        let value = self.take()?.into_inner();
        let address = ClaimSpace::address(&*value, core::ptr::from_ref(&*value))?;
        #[expect(
            unsafe_code,
            reason = "the placed source of the claimed value's address"
        )]
        // SAFETY: `address` is the claimed value's own, in the window by the
        // placement above, aligned as its type; it stays reserved for the
        // static's whole life.
        let at = unsafe { crate::system::memory::dma_address::placed_link::<T>(address) }?;
        Some((value, at))
    }
}

/// A value placed in the DMA window, claimed once from its [`DmaStatic`]:
/// every address inside it lies in the window, off an address with zero low
/// DMA address bits.
pub struct Placed<T: 'static> {
    value: &'static mut T,
}

impl<T: 'static> core::fmt::Debug for Placed<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Placed")
    }
}

impl<T: 'static> Placed<T> {
    pub(crate) fn as_ref(&self) -> &T {
        self.value
    }

    /// The placed value.
    pub fn into_inner(self) -> &'static mut T {
        self.value
    }

    /// A host model's value, as if placed: host builds have no DMA window,
    /// and their storages address DMA through their synthetic space.
    #[cfg(any(test, feature = "test-support"))]
    pub fn host(value: &'static mut T) -> Self {
        Self { value }
    }
}

impl<A: 'static, B: 'static> Placed<(A, B)> {
    /// The two values of a pair placed together: each lies inside the
    /// placed static, so each is placed.
    pub fn split(self) -> (Placed<A>, Placed<B>) {
        let (first, second) = self.value;
        (Placed { value: first }, Placed { value: second })
    }
}

/// Declare a zero-initialised static in the DMA window: a
/// [`DmaStatic`](crate::system::memory::dma_static::DmaStatic) in the
/// `.dma.bss.<block>` section of the block named.
///
/// ```ignore
/// oer_soc_espressif_esp32s31_hal::dma_static! {
///     /// The receive epoch's arena.
///     static RX_ARENA: Arena = zeroed in block "wifi_rx";
/// }
/// ```
#[macro_export]
macro_rules! dma_static {
    () => {};
    (
        $(#[$meta:meta])*
        $vis:vis static $name:ident: $ty:ty = zeroed in block $block:literal;
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        #[unsafe(link_section = $crate::section!(".dma.bss", $block))]
        $vis static $name: $crate::system::memory::dma_static::DmaStatic<$ty> =
            // SAFETY: the static is in a `.dma.bss.<block>` section, which
            // the runtime linker script places in `.dma.bss` and asserts
            // inside the DMA window.
            unsafe { $crate::system::memory::dma_static::DmaStatic::placed() };
        $crate::dma_static! { $($rest)* }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // As above: the macros' placement is unsafe code in this crate only.
    #[expect(unsafe_code, reason = "an arena's place over a DMA static")]
    fn an_arena_over_a_dma_static_is_claimed_once() {
        oer_portable_memory_dma::arena! {
            PlacementCheck: window crate::layouts::DmaWindow, count 1, size 64, floor 0,
                placed by crate::dma_static as crate::system::memory::dma_static::DmaStatic
                in block "placement_check";
        }
        type Check = oer_portable_memory_dma::arena::Arena<PlacementCheck, 64>;
        let (_arena, mut fresh) = Check::claim().expect("the first claim");
        assert!(fresh.next().is_some(), "its one buffer, fresh");
        assert!(fresh.next().is_none());
        assert!(
            Check::claim().is_none(),
            "a second claim of the place is refused"
        );
    }

    #[test]
    fn a_placed_pair_splits_into_its_own_two_values() {
        let pair: &'static mut (u32, [u8; 4]) =
            std::boxed::Box::leak(std::boxed::Box::new((7, [1; 4])));
        let (first_address, second_address) = (
            core::ptr::addr_of!(pair.0).addr(),
            core::ptr::addr_of!(pair.1).addr(),
        );
        let (first, second) = Placed::host(pair).split();
        let (first, second) = (first.into_inner(), second.into_inner());
        assert_eq!((*first, *second), (7, [1; 4]));
        assert_eq!(
            (
                core::ptr::from_mut(first).addr(),
                core::ptr::from_mut(second).addr()
            ),
            (first_address, second_address)
        );
    }

    #[test]
    // The macro's placement is unsafe code here, in its own crate; a foreign
    // crate's expansion of it is not linted.
    #[expect(unsafe_code, reason = "a DMA static's section placement")]
    fn a_placed_static_is_claimed_once() {
        crate::dma_static! {
            static CELL: [u32; 4] = zeroed in block "test";
        }
        let placed = CELL.take().unwrap();
        assert_eq!(*placed.into_inner(), [0; 4]);
        assert!(CELL.take().is_none());
    }
}
