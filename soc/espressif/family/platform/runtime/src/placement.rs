//! Statics in SRAM and the common
//! exception-handler binding selected by [`entry!`](crate::entry). Data macros name their sections
//! through the layout's `section!`, which has an arm only for what the
//! runtime's script places. The image linker places strict code in SRAM
//! from its analysis; functions need no manual section attributes.

/// Statics in SRAM: `critical_data` (`.critical.data.<name>`), `isr_rodata`
/// (`.isr.rodata.<name>`) or `dma_data` (`.dma.data.<name>`).
///
/// ```ignore
/// oer_soc_espressif_family_platform_runtime::placed_static! {
///     /// Handler entries without an installed line.
///     pub static UNSERVICED: AtomicU32 = AtomicU32::new(0), in critical_data "w1";
/// }
/// ```
#[macro_export]
macro_rules! placed_static {
    () => {};
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr, in critical_data $section:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound: the caller names its tail alone, and the image
        // loads the initializer there.
        #[unsafe(link_section = $crate::section!(".critical.data", $section))]
        $vis static $name: $ty = $init;
        $crate::placed_static! { $($rest)* }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr, in isr_rodata $section:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound, as the first: it lies in SRAM too.
        #[unsafe(link_section = $crate::section!(".isr.rodata", $section))]
        $vis static $name: $ty = $init;
        $crate::placed_static! { $($rest)* }
    };
    ($(#[$attribute:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr, in dma_data $section:literal; $($rest:tt)*) => {
        $(#[$attribute])*
        // The section is sound, as the first.
        #[unsafe(link_section = $crate::section!(".dma.data", $section))]
        $vis static $name: $ty = $init;
        $crate::placed_static! { $($rest)* }
    };
}

/// Platform binding of the common exception path and of the entry of the lines without a
/// row. Used by [`crate::entry!`].
/// Inside a constant's block the handlers have no name in the image: only the
/// trap entries reach them.
#[doc(hidden)]
#[macro_export]
macro_rules! __exception_handler {
    ($platform:ty, $hook:expr) => {
        const _: () = {
            // The export is sound: the staged trap entry passes its initialized, aligned SRAM frame;
            // the handler never returns and a second binding is a link error.
            #[unsafe(export_name = "oer_exception_handler")]
            extern "C" fn __oer_exception_handler(context: &$crate::trap::TrapFrame) -> ! {
                $crate::trap::handle::<$platform>(context, $hook)
            }
            // The export is sound: `_runtime_isr_unserved` calls it with the C ABI and its
            // initialized, aligned SRAM frame; a second binding is a link error.
            #[unsafe(export_name = "oer_unserved_interrupt")]
            extern "C" fn __oer_unserved_interrupt(frame: &$crate::trap::TrapFrame) {
                // SAFETY: that entry alone calls this, and the frame holds the cause that its
                // trap left.
                unsafe {
                    $crate::__interrupt_table::__private::unserved(
                        frame.mcause as usize,
                        <$platform as $crate::__port::Platform>::close_unserved,
                    );
                }
            }
        };
    };
}
