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

/// Statics in SRAM, which no cache stands before, whose borrow says so by its type
/// ([`Uncached`](oer_portable_memory_placement::Uncached)): the state of code that
/// runs without the cache. One names the right that opens it, or is `shared`.
/// `zeroed` costs the image nothing; another value lies in it.
///
/// ```
/// # use core::sync::atomic::AtomicU32;
/// # use oer_portable_memory_placement::{Program, Right, Uncached};
/// oer_soc_espressif_family_contracts_layout::uncached_static! {
///     /// What a walk reads and writes.
///     static STATE: [u32; 4] = [1; 4], for Program, in "state";
///     static ROOM: [u32; 4] = zeroed, for Program, in "room";
///     static COUNT: AtomicU32 = AtomicU32::new(0), shared, in "count";
/// }
/// fn walk(right: Right<Program>) {
///     let state: Uncached<'static, [u32; 4]> = STATE.take(right);
///     COUNT.shared().store(state[0], core::sync::atomic::Ordering::Relaxed);
/// }
/// ```
///
/// Another static's borrow is none:
///
/// ```compile_fail,E0308
/// use oer_portable_memory_placement::{Place, Program, Right, Uncached};
/// static ANYWHERE: Place<Program, u32> = Place::new(0);
/// fn walk(right: Right<Program>) -> Uncached<'static, u32> {
///     ANYWHERE.take(right)
/// }
/// ```
#[macro_export]
macro_rules! uncached_static {
    () => {};
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = zeroed, for $right:ty, in $tail:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound: the caller names its tail alone, and the
        // static's one initializer is zero bytes, as the boot leaves them.
        #[unsafe(link_section = $crate::section!(".critical.bss", $tail))]
        $vis static $name: $crate::statics::__placement::UncachedStatic<$right, $ty> =
            $crate::statics::__placement::UncachedStatic::placed(
                $crate::statics::__placement::zeroed::zeroed(),
            );
        $crate::uncached_static! { $($rest)* }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr, for $right:ty, in $tail:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound: the caller names its tail alone, and the
        // image loads the initializer there.
        #[unsafe(link_section = $crate::section!(".critical.data", $tail))]
        $vis static $name: $crate::statics::__placement::UncachedStatic<$right, $ty> =
            $crate::statics::__placement::UncachedStatic::placed($init);
        $crate::uncached_static! { $($rest)* }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr, shared, in $tail:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound: the caller names its tail alone, and the
        // image loads the initializer there.
        #[unsafe(link_section = $crate::section!(".critical.data", $tail))]
        $vis static $name: $crate::statics::__placement::UncachedShared<$ty> =
            $crate::statics::__placement::UncachedShared::placed($init);
        $crate::uncached_static! { $($rest)* }
    };
}

/// One record in reset-retained RTC fast memory, behind a
/// [`RetainedCell`](oer_portable_memory_placement::retained::RetainedCell) whose
/// claim is in the critical BSS, which every boot zeroes: a fatal path reaches
/// both without a cache. The record is of any type whose every bit pattern is a
/// value (`bytemuck::AnyBitPattern`), or the boot's stage word
/// or its count of the starts, which the links place at the chip's
/// fixed addresses, or the words the mask ROM keeps for the bootstrap: the
/// last two are `oer-soc-espressif-family-starts`'s, which who writes them names.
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
            @cell $(#[$attribute])* $vis static $name: ::oer_soc_espressif_family_starts::words::StartWords, ".retained.start_words", "start_words"
        }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: rom stood;) => {
        $crate::retained_static! {
            @cell $(#[$attribute])* $vis static $name: ::oer_soc_espressif_family_starts::words::Stood, ".rom.stood", "rom_stood"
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
