//! Statics in the sections whose first content the boot decides: zeroed at
//! every boot, in the DMA window or outside it, or kept over a reset. A static's initializer says nothing of
//! what such a section holds, so the macros write the section's name
//! themselves: a caller names a place of a closed set, and no code that forbids
//! `unsafe` puts a value where the last boot's bytes lie.

/// Statics of the critical BSS, which every boot zeroes
/// ([`zeroed`](crate::zeroed)): each starts as all zero bytes, so its type is
/// [`Zeroable`](oer_portable_memory_placement::zeroed::Zeroable) and no other
/// initializer can be written.
///
/// ```
/// # use core::sync::atomic::AtomicU32;
/// oer_soc_espressif_family_contracts_layout::zeroed_static! {
///     /// How often a line without a handler was entered.
///     static ENTRIES: AtomicU32 = zeroed in critical_bss "entries";
/// }
/// ```
///
/// The place is a name of the macro's, never a section of the caller's:
///
/// ```compile_fail
/// # use core::sync::atomic::AtomicBool;
/// oer_soc_espressif_family_contracts_layout::zeroed_static! {
///     static KEPT: AtomicBool = zeroed in ".retained.records";
/// }
/// ```
#[macro_export]
macro_rules! zeroed_static {
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = zeroed in critical_bss $tail:literal;) => {
        $(#[$attribute])*
        // The section is sound: the caller names its tail alone, and the
        // static's one initializer is zero bytes, as the boot leaves them.
        #[unsafe(link_section = $crate::section!(".critical.bss", $tail))]
        $vis static $name: $ty = $crate::statics::__placement::zeroed::zeroed();
    };
}

/// One record in reset-retained RTC fast memory, behind a
/// [`RetainedCell`](oer_portable_memory_placement::retained::RetainedCell) whose
/// claim is in the critical BSS, which every boot zeroes: a fatal path reaches
/// both without a cache. The record is of any type whose every bit pattern is a
/// value (`bytemuck::AnyBitPattern`), or the boot's stage word
/// ([`boot_stage`](crate::boot_stage)), which the links place at the chip's
/// fixed address.
///
/// ```
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static FAULT: [u32; 4];
/// }
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static WORD: boot stage;
/// }
/// ```
///
/// ```compile_fail,E0277
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     // The last boot's byte may be no `bool`.
///     static KEPT: bool;
/// }
/// ```
#[macro_export]
macro_rules! retained_static {
    ($(#[$attribute:meta])* $vis:vis static $name:ident: boot stage;) => {
        $crate::retained_static! {
            @cell $(#[$attribute])* $vis static $name: u32, ".retained.boot_stage", "boot_stage"
        }
    };
    (@cell $(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty, $section:tt, $held:tt) => {
        $(#[$attribute])*
        $vis static $name: $crate::statics::__placement::retained::RetainedCell<$ty> = {
            // The section is sound: this macro names it, and what a boot finds
            // there is any bytes, which are a value of the storage's type.
            #[unsafe(link_section = $crate::section!($section))]
            static STORAGE: $crate::statics::__placement::retained::RetainedStorage<$ty> =
                $crate::statics::__placement::retained::RetainedStorage::new();
            // The section is sound: this macro names it, every boot zeroes
            // it, and `false` is a zero byte.
            #[unsafe(link_section = $crate::section!(".critical.bss", $held))]
            static HELD: ::core::sync::atomic::AtomicBool =
                ::core::sync::atomic::AtomicBool::new(false);
            // SAFETY: `STORAGE` and `HELD` are this block's own statics, and
            // `HELD`, false at zero, is in the critical BSS, which every boot
            // zeroes.
            unsafe { $crate::statics::__placement::retained::RetainedCell::__new(&STORAGE, &HELD) }
        };
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty;) => {
        $crate::retained_static! {
            @cell $(#[$attribute])* $vis static $name: $ty, ".retained.records", "retained"
        }
    };
}

/// Statics in the DMA window: each a [`DmaStatic`](oer_portable_memory_dma::placed::DmaStatic)
/// in the `.dma.bss.<block>` section of the block it names, which starts as
/// all zero bytes. The runtime's script gathers every such section into its
/// `.dma.bss` output, which lies in the region whose facts give it the DMA
/// property (the render refuses it elsewhere), and asserts that it holds no
/// address whose low DMA address bits are zero.
///
/// The window is the value's: its layout names it
/// ([`DmaLayout::Window`](oer_portable_memory_dma::DmaLayout::Window)), and a
/// chip has one, which its register model gives a type.
///
/// ```ignore
/// oer_soc_espressif_family_contracts_layout::dma_static! {
///     /// The receive ring's descriptors.
///     static RX_TABLE: RxDescriptors<32> = zeroed in block "wifi_rx";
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
        // The section is sound: the caller names its tail alone, and the
        // static's one initializer is zero bytes, as the boot leaves them.
        #[unsafe(link_section = $crate::section!(".dma.bss", $block))]
        $vis static $name: $crate::statics::__dma::placed::DmaStatic<$ty> =
            // SAFETY: the static is in a `.dma.bss.<block>` section, which
            // the runtime's script places in `.dma.bss` and asserts inside
            // the chip's DMA window, the one its register model gives a type.
            unsafe { $crate::statics::__dma::placed::DmaStatic::placed() };
        $crate::dma_static! { $($rest)* }
    };
}

/// What the macros' expansions name.
#[doc(hidden)]
pub use oer_portable_memory_dma as __dma;
#[doc(hidden)]
pub use oer_portable_memory_placement as __placement;
