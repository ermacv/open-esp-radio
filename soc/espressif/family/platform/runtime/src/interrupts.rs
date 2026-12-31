//! The image's interrupt table: [`interrupt_table!`](crate::interrupt_table)
//! declares it; the hart's [`Router`](oer_soc_espressif_family_interrupt_table::Router) binds its
//! entries, and the runtime's vectors call each entry's handler directly.

/// The CPU lines of the chip's CLIC and its harts, generated from the chip
/// facts' interrupt contract (`[interrupts] lines`, `first-source-line`,
/// `control-bits`, `level-bits` and `harts`).
#[cfg(chip_vectors)]
pub const LINES: oer_soc_espressif_family_interrupt_table::Lines = crate::vectors::LINES;

#[doc(hidden)]
#[cfg(target_arch = "riscv32")]
pub use crate::stacks::{VectorTable, VectorTables, vector_tables};

/// Declare the image's interrupt table, once per image, and hand its
/// `INTERRUPT_TABLE` to [`Entered::adopt`](crate::Entered::adopt):
///
/// ```ignore
/// oer_soc_espressif_family_platform_runtime::interrupt_table! {
///     byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
///     contexts { radio: 3; }
///     /// The IEEE 802.15.4 MAC's events.
///     ieee802154: Ieee802154Token = Ieee802154MacIrq => crate::radio::on_event,
///         line 20, context radio, hart 0, Hardware;
/// }
/// ```
///
/// Each entry names the token field, the token type, the interrupt part its
/// handler holds (its type names the source:
/// [`oer_portable_machine_mmio::InterruptSource`]), the handler (`fn(&mut Part) -> Leaves`), the CPU
/// line ([`LINES`]: 16 to 47), a named context, the hart and the handler's class
/// (`oer_soc_espressif_family_interrupt_table::Class`: `Hardware` or
/// `Task`), which the image gate checks. The macro
/// checks the declared low-to-high line order at each level against the
/// facts' tie-break rule and defines the line's handler symbol, which the line's vector calls, the
/// token type, and the table's `tokens`, which gives each token once. It places the harts'
/// vector tables, whose words name the entries of the rows and one entry for every other
/// line, which closes the line and marks it.
///
/// A level's task is an entry of class `LevelTask` whose part lists no
/// source: the one task of its level, on a software line of its own.
#[macro_export]
macro_rules! interrupt_table {
    ($($entries:tt)*) => {
        $crate::__interrupt_table::interrupt_table! {
            lines: $crate::interrupts::LINES,
            handler_attributes: [];
            $($entries)*
        }
        #[cfg(target_arch = "riscv32")]
        const _: () = {
            // The export and the section are sound: the name is the runtime's own, for the
            // one immutable table of the constructor's type, on its alignment; a second
            // definition fails the link. `_runtime_start` copies the section into SRAM
            // before it writes `mtvt`.
            #[unsafe(export_name = "_runtime_mtvt")]
            #[unsafe(link_section = $crate::section!(".trap", "mtvt"))]
            static VECTORS: $crate::interrupts::VectorTables = $crate::interrupts::vector_tables(
                <InterruptTable as $crate::__interrupt_table::Table>::DECLARED,
            );
        };
    };
}
