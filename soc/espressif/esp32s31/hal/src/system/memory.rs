//! The memory map's windows the HAL maps ([`map`]), and the statics of the DMA
//! window ([`dma_static!`](crate::dma_static!)).

/// The flash and PSRAM windows: the chip knowledge's rendered facts, each
/// as the layout's region.
pub mod map {
    use oer_soc_espressif_esp32s31_knowledge::memory;
    use oer_soc_espressif_family_contracts_layout::Region;

    /// `[memory] flash-xip`: the flash MMU's window.
    pub const FLASH_XIP: Region = const {
        match memory::FLASH_XIP.end.checked_sub(memory::FLASH_XIP.start) {
            Some(length) => match Region::new(memory::FLASH_XIP.start, length) {
                Some(region) => region,
                None => panic!("a rendered window ends within 32 bits"),
            },
            None => panic!("a rendered window ends after its start"),
        }
    };
    /// `[memory] psram-window`: the PSRAM MMU's window.
    pub const PSRAM_WINDOW: Region = const {
        match memory::PSRAM_WINDOW
            .end
            .checked_sub(memory::PSRAM_WINDOW.start)
        {
            Some(length) => match Region::new(memory::PSRAM_WINDOW.start, length) {
                Some(region) => region,
                None => panic!("a rendered window ends within 32 bits"),
            },
            None => panic!("a rendered window ends after its start"),
        }
    };
}

/// That `T` lies in the chip's DMA window, by its type: what
/// [`dma_static!`](crate::dma_static!) asks of the value it places.
#[doc(hidden)]
pub const fn lies_in_the_dma_window<
    T: crate::layouts::DmaLayout<Window = crate::layouts::DmaWindow>,
>() {
}

/// Zero-initialised statics in the chip's DMA window: each a
/// [`DmaStatic`](oer_portable_memory_dma::placed::DmaStatic) in the
/// `.dma.bss.<block>` section of the block it names, a name it takes from the
/// layout's `section!`. It names the right of its program that opens it.
///
/// The section lies in the window by the facts: the links' render gives a DMA
/// output only a region with the DMA property and refuses it elsewhere. The
/// script itself compares no address with the window; it asserts that no such
/// output begins at its region's origin, where a pointer that keeps the low
/// bits of an address would read zero.
///
/// ```ignore
/// oer_soc_espressif_esp32s31_hal::dma_static! {
///     /// The receive ring's descriptors.
///     static RX_TABLE: RxDescriptors<DmaWindow, 32> = zeroed in block "wifi_rx", for OfRxTable;
/// }
/// ```
///
/// A value of another memory is not placed here:
///
/// ```compile_fail,E0271
/// use oer_portable_memory_dma::{DmaLayout, DmaWindow};
/// pub enum Elsewhere {}
/// impl DmaWindow for Elsewhere {
///     const RANGE: core::ops::Range<u32> = 0x1000_0000..0x1000_1000;
/// }
/// #[derive(bytemuck::Zeroable)]
/// pub struct Mine(u32);
/// impl DmaLayout for Mine {
///     type Window = Elsewhere;
/// }
/// oer_soc_espressif_esp32s31_hal::dma_static! {
///     static MINE: Mine = zeroed in block "mine", for oer_portable_memory_placement::Program;
/// }
/// ```
#[macro_export]
macro_rules! dma_static {
    () => {};
    (
        $(#[$meta:meta])*
        $vis:vis static $name:ident: $ty:ty = zeroed in block $block:literal, for $right:ty;
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        // The section is sound: the caller names its tail alone, and the
        // static's one initializer is zero bytes, as the boot leaves them.
        #[unsafe(link_section = $crate::section!(".dma.bss", $block))]
        $vis static $name: $crate::system::memory::__dma::DmaStatic<$right, $ty> = {
            $crate::system::memory::lies_in_the_dma_window::<$ty>();
            // SAFETY: the static is in a `.dma.bss.<block>` section, which the
            // runtime's script gathers into a DMA output; the render gives that
            // output only a region the facts give the DMA property, which is
            // the window the value's type names (the line above).
            unsafe { $crate::system::memory::__dma::DmaStatic::placed() }
        };
        $crate::dma_static! { $($rest)* }
    };
}

/// What the macro's expansion names.
#[doc(hidden)]
pub mod __dma {
    pub use oer_portable_memory_dma::placed::DmaStatic;
}
