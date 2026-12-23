//! The texts of a chip's vectors ([`Vectors`]): the runtime's entry
//! instantiations and secondary entries, its vector tables and markers,
//! the linker script's handler defaults and the interrupt table's lines.

use alloc::{format, string::String};

use oer_build_chip_facts::stacks::{Stack, Symbol, symbol};
use oer_build_chip_facts::{Pma, Result, TieBreak, Vectors, sections::LinkSymbols};

/// Assembly entry instantiations and boot-stack operands. Vector data
/// is emitted separately as typed Rust; secondary entries are
/// [`secondary_assembly`]'s.
pub fn assembly(vectors: &Vectors) -> String {
    let mut text = String::from("    // Generated from the chip facts' interrupt contract.\n");
    for (kind, stack) in [
        ("TASK_BOTTOM", Symbol::Bottom(Stack::Main)),
        ("TASK_TOP", Symbol::Top(Stack::Main)),
        ("IRQ_TOP", Symbol::Top(Stack::Isr)),
    ] {
        add_line!(
            text,
            "    .macro RUNTIME_BOOT_{kind} reg\n    la \\reg, {}\n    .endm",
            symbol(vectors.boot_hart, stack)
        );
    }
    text.push_str("    .macro RUNTIME_ISR_ENTRIES\n");
    for (hart, line) in vectors.entries() {
        add_line!(text, "    ISR_ENTRY {hart}, {line}");
    }
    text.push_str("    .endm\n");
    text
}

/// The secondary entries' assembly: the PMA program `pma` and one
/// `SECONDARY_ENTRY <hart>, <entry>, <fault>` instantiation of the runtime's entry macro
/// per secondary hart, expanded after that macro's definition.
pub fn secondary_assembly(vectors: &Vectors, pma: &Pma) -> String {
    let mut text = crate::pma::assembly(pma);
    // `SECONDARY_ENTRY`'s stack: the top of its hart's task stack.
    add_line!(
        text,
        "    .macro RUNTIME_STACK_TOP reg, hart\n    la \\reg, {}\n    .endm",
        symbol("\\hart\\()", Symbol::Top(Stack::Main))
    );
    for hart in vectors.secondaries() {
        add_line!(
            text,
            "    SECONDARY_ENTRY {hart}, {}, {}",
            Vectors::secondary_entry(hart),
            Vectors::secondary_fault(hart)
        );
    }
    text
}

/// The runtime's Rust for each secondary entry: the entry's address
/// marker and minted `SecondaryEntry` (inside the runtime's entry module,
/// which owns the mint). The `runtime_secondary_main_h<N>` root the entry
/// tail-calls is the image's (`secondary_entry!`).
pub fn secondary_rust(vectors: &Vectors) -> String {
    let mut text =
        String::from("// Generated from the chip hart geometry.\nunsafe extern \"C\" {\n");
    for hart in vectors.secondaries() {
        add_line!(
            text,
            "    safe static {}: [u8; 0];",
            Vectors::secondary_entry(hart)
        );
    }
    text.push_str(
        "}\n\n/// The generated entry of secondary hart `H`; `None` for the boot hart\n/// or a hart outside the geometry.\npub(crate) fn secondary_entry<const H: u8>() -> Option<oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry> {\n    match H {\n",
    );
    for hart in vectors.secondaries() {
        add_line!(
            text,
            "        // SAFETY: `{entry}` is the generated entry of hart {hart} in this\n        // module's assembly: it implements the ROM-entry and launch handshake\n        // contract of `SecondaryEntry::new` and runs only from internal SRAM.\n        {hart} => Some(unsafe {{\n            oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry::new::<{hart}>(\n                core::ptr::addr_of!({entry}) as usize as u32,\n            )\n        }}),",
            entry = Vectors::secondary_entry(hart),
        );
    }
    text.push_str("        _ => None,\n    }\n}\n");
    text
}

/// Declarations expanded inside the runtime's one existing extern block.
/// Each entry is an opaque, immutable zero-sized address marker. Rust
/// cannot call it as an ordinary function and reading it touches no code.
pub fn vector_markers(vectors: &Vectors) -> String {
    let mut text = String::from(
        "// Generated from the chip interrupt geometry.\nmacro_rules! vector_markers { () => {\n",
    );
    for (hart, line) in vectors.entries() {
        add_line!(
            text,
            "pub(crate) safe static {}: crate::stacks::VectorEntry;",
            Vectors::entry(hart, line)
        );
    }
    text.push_str("}; }\n");
    text
}

/// Typed, per-hart MTVT rows. Optional references have the pointer's
/// representation with a zero niche, preserving the hardware table words.
/// One placement attribute covers the entire table, independent of hart
/// cardinality; trap assembly exports its address through a sym operand.
pub fn vector_tables(vectors: &Vectors) -> Result<String> {
    let alignment = vectors.table_alignment;
    let mut text = format!(
        "// Generated from the chip interrupt geometry.\n\
         #[repr(C)]\n\
         pub(crate) struct VectorEntry([u8; 0]);\n\
         #[repr(C, align({alignment}))]\n\
         struct VectorTable([Option<&'static VectorEntry>; VECTOR_TABLE_WORDS]);\n\
         const _: () = {{\n\
         if core::mem::size_of::<VectorEntry>() != 0 {{ panic!(\"vector entry must be zero sized\"); }}\n\
         if core::mem::size_of::<Option<&VectorEntry>>() != {pointer} {{ panic!(\"vector reference must occupy one word\"); }}\n\
         if core::mem::size_of::<VectorTable>() != VECTOR_TABLE_WORDS * {pointer} {{ panic!(\"vector table size disagrees with its geometry\"); }}\n\
         }};\n\
         #[expect(unsafe_code, reason = \"the runtime owns MTVT placement\")]\n\
         // The link section is sound: the linker reserves this immutable aligned\n\
         // table in .isr.text.\n\
         // _runtime_start copies it from __runtime_isr_text_load_start into SRAM\n\
         // before installing its vector CSRs or admitting runtime dispatch.\n\
         #[unsafe(link_section = \".trap.mtvt\")]\n\
         static MTVT: [VectorTable; {tabled}] = [\n",
        alignment = alignment,
        // A table's word is a pointer: the hart's XLEN.
        pointer = vectors.pointer_bytes,
        tabled = vectors.tabled(),
    );
    for hart in 0..vectors.tabled() {
        text.push_str("VectorTable([None,\n");
        for line in 1..vectors.slots {
            if line < vectors.lines && vectors.runs(hart) {
                add_line!(
                    text,
                    "Some(&crate::layout::{}),",
                    Vectors::entry(hart, line)
                );
            } else {
                text.push_str("None,\n");
            }
        }
        text.push_str("]),\n");
    }
    text.push_str("];\n");
    Ok(text)
}

/// The runtime linker script's defaults: every line's handler is the
/// runtime's unhandled-interrupt stop unless the image's interrupt table
/// defines it.
pub fn linker_defaults(vectors: &Vectors, symbols: &LinkSymbols) -> String {
    let mut text = String::from(
        "/* Generated by `oer_build_chip_render::vectors` from the chip\n   \
         facts' interrupt contract; edit those, not this. */\n",
    );
    for (hart, line) in vectors.entries() {
        add_line!(
            text,
            "PROVIDE({} = {});",
            Vectors::handler(hart, line),
            symbols.unhandled_interrupt
        );
    }
    text
}

/// The CLIC's control and level bits, which the HAL's interrupt
/// controller writes and checks.
pub fn clic_bits(vectors: &Vectors) -> String {
    format!(
        "/// Implemented high bits of CLICINTCTL (CLICINTCTLBITS).\n\
         pub const CONTROL_BITS: u8 = {};\n\
         /// MNLBITS written by HAL.\n\
         pub const LEVEL_BITS: u8 = {};\n",
        vectors.control_bits, vectors.level_bits
    )
}

/// The HAL's pending owners, `PendingBanks`: a read-only owner of the pending
/// sources a hart of the chip's, the choice of a hart's, and the two macros
/// that make them, of the chip's parts and of a host test's words. `pac` is the
/// name of the chip's PAC, whose recipe asks.
pub fn pending_banks(vectors: &Vectors, pac: &str) -> String {
    let harts = 0..vectors.harts;
    let of = |row: &dyn Fn(u32) -> String| harts.clone().map(row).collect::<String>();
    let placements =
        of(&|hart| format!("P{hart}: Placement = At<instances::InterruptCore{hart}>,\n"));
    let owners = of(&|hart| {
        format!("hart{hart}: {pac}::interrupt_core::InterruptCore{hart}Status<P{hart}>,\n")
    });
    let bounds = of(&|hart| format!("P{hart}: Placement,"));
    let names = of(&|hart| format!("P{hart},"));
    let choices = of(&|hart| {
        format!("crate::system::platform::Hart::H{hart} => pending_in(&self.hart{hart}, source),\n")
    });
    let statuses = of(&|hart| format!("pending_status!(InterruptCore{hart}Status);\n"));
    let taken = of(&|hart| format!("hart{hart}: $parts.interrupt_core{hart}_status,\n"));
    let words = of(&|hart| format!("hart{hart},"));
    let hosts = of(&|hart| {
        format!(
            "hart{hart}: {pac}::interrupt_core::InterruptCore{hart}Status::host(hart{hart}).expect(\"host pending bank\"),\n"
        )
    });
    format!(
        "struct PendingBanks<\n{placements}> {{\n{owners}}}\n\
         impl<{bounds}> PendingBanks<{names}> {{\n\
         fn is_pending(&self, hart: crate::system::platform::Hart, source: SourceNumber) -> bool {{\n\
         match hart {{\n{choices}}}\n}}\n}}\n\
         {statuses}\
         macro_rules! take_pending {{ ($parts:ident) => {{ PendingBanks {{\n{taken}}} }}; }}\n\
         #[cfg(test)]\nmacro_rules! host_pending {{ ($words:expr) => {{{{\n\
         let [{words}] = $words;\n\
         $crate::system::platform::interrupt_controller::PendingBanks {{\n{hosts}}}\n}}}}; }}\n"
    )
}

/// The runtime's Rust constants: the interrupt table's `LINES` and the
/// words of one hart's table; the hart geometry is [`crate::hart_geometry`]'s.
pub fn rust(vectors: &Vectors) -> Result<String> {
    let byte = |value: u32, what: &str| {
        u8::try_from(value).map_err(|_| format!("the {what} do not fit a byte"))
    };
    let rust = format!(
        "// Generated by `oer_build_chip_render::vectors` from the chip\n\
         // facts' interrupt contract; edit those, not this.\n\n\
         /// The CPU lines of the chip's CLIC: peripheral sources route to\n\
         /// lines {first} to {last}, a line holds levels 1 to {levels}, on harts 0 to {last_hart}.\n\
         pub const LINES: oer_soc_espressif_family_interrupt_table::Lines = oer_soc_espressif_family_interrupt_table::Lines {{\n\
         \x20   first: {first},\n\
         \x20   count: {lines},\n\
         \x20   levels: {levels},\n\
         \x20   harts: {harts},\n\
         \x20   tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::{tie_break},\n\
         }};\n\n\
         /// The words of one hart's vector table in `_runtime_mtvt`; lines 0 to\n\
         /// {last} have their word.\n\
         pub const VECTOR_TABLE_WORDS: usize = {slots};\n\n\
         /// The bytes of one word of a vector table: a pointer, the hart's\n\
         /// XLEN.\n\
         pub const VECTOR_TABLE_WORD_BYTES: usize = {pointer};\n\n\
         /// The alignment of the exception entry `mtvec` names in CLIC mode\n\
         /// (`[interrupts] mtvec-alignment-bytes`).\n\
         pub const MTVEC_ALIGNMENT_BYTES: usize = {mtvec};\n\n\
         /// The alignment of a table `mtvt` names\n\
         /// (`[interrupts] vector-table-alignment-bytes`).\n\
         pub const VECTOR_TABLE_ALIGNMENT_BYTES: usize = {table_alignment};\n\n\
         /// The harts the image runs, one bit a hart: only these have their\n\
         /// line entries, their table and, for a secondary, its entry.\n\
         pub const USED_HARTS: u32 = {used:#x};\n",
        tie_break = match vectors.tie_break {
            TieBreak::HighestLine => "HighestLine",
        },
        pointer = vectors.pointer_bytes,
        first = byte(vectors.first_source_line, "first line")?,
        last = vectors
            .lines
            .checked_sub(1)
            .ok_or("vector line count is zero")?,
        lines = byte(vectors.lines, "lines")?,
        levels = byte(vectors.levels, "levels")?,
        harts = byte(vectors.harts, "harts")?,
        last_hart = vectors
            .harts
            .checked_sub(1)
            .ok_or("vector hart count is zero")?,
        slots = vectors.slots,
        mtvec = vectors.mtvec_alignment,
        table_alignment = vectors.table_alignment,
        used = vectors.used,
    );
    Ok(rust)
}
