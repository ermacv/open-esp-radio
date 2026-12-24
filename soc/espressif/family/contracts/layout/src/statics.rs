//! Statics in the sections whose first content the boot decides: zeroed at
//! every boot, or kept over a reset. A static's initializer says nothing of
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
/// ([`boot_stage`](crate::boot_stage)) or its count of the starts
/// ([`starts`](crate::starts)), which the links place at the chip's
/// fixed addresses, or the words the mask ROM keeps for the bootstrap.
///
/// ```
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static FAULT: [u32; 4];
/// }
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static WORD: boot stage;
/// }
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static STARTS: start words;
/// }
/// // The bootstrap's alone: the mask ROM's words of where each hart stood.
/// oer_soc_espressif_family_contracts_layout::retained_static! {
///     static STOOD: rom stood;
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
    ($(#[$attribute:meta])* $vis:vis static $name:ident: start words;) => {
        $crate::retained_static! {
            @cell $(#[$attribute])* $vis static $name: $crate::starts::StartWords, ".retained.start_words", "start_words"
        }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: rom stood;) => {
        $crate::retained_static! {
            @cell $(#[$attribute])* $vis static $name: $crate::starts::Stood, ".rom.stood", "rom_stood"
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

/// What the macros' expansions name.
#[doc(hidden)]
pub use oer_portable_memory_placement as __placement;
