//! The texts of a chip's vectors ([`Vectors`]): the runtime's entry
//! instantiations and secondary entries, its vector tables' constructor and markers,
//! and the interrupt table's lines.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::stacks::{Stack, Symbol, symbol};
use oer_build_chip_facts::{FlashWindow, Pma, Result, TieBreak, Vectors};

/// Assembly entry instantiations and boot-stack operands. Vector data
/// is emitted separately as typed Rust; secondary entries are
/// [`secondary_assembly`]'s.
pub fn assembly(vectors: &Vectors) -> String {
    let mut text = String::from("    // Generated from the chip facts' interrupt contract.\n");
    for (kind, stack) in [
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

/// `RUNTIME_STACKS_PAINT`: each word of every hart's two stacks, `{paint}` in it, which the runtime's
/// start expands in an image that paints them, before anything runs on one of them. An unused
/// hart's are empty. It uses `t0` to `t2`.
pub fn stack_paint(vectors: &Vectors) -> String {
    let mut text = String::from(
        "    // Generated from the chip hart geometry.\n    .macro RUNTIME_STACKS_PAINT\n    li t2, {paint}\n",
    );
    for hart in 0..vectors.harts {
        for stack in Stack::ALL {
            add_line!(
                text,
                "    la t0, {}\n    la t1, {}\n1:\n    bgeu t0, t1, 2f\n    sw t2, 0(t0)\n    addi t0, t0, 4\n    j 1b\n2:",
                symbol(hart, Symbol::Bottom(stack)),
                symbol(hart, Symbol::Top(stack))
            );
        }
    }
    text.push_str("    .endm\n");
    text
}

/// The secondary entries' assembly: the PMA program of a hart that runs the program alone, by
/// what the image has of the flash's window, and one
/// `SECONDARY_ENTRY <hart>, <entry>, <fault>` instantiation of the runtime's entry macro
/// per secondary hart, expanded after that macro's definition.
///
/// # Errors
///
/// The family's link rows do not load.
pub fn secondary_assembly(vectors: &Vectors, pma: &Pma, window: FlashWindow) -> Result<String> {
    let mut text = crate::pma::assembly(pma, &pma.secondary(window))?;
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
    Ok(text)
}

/// The runtime's Rust for each secondary entry: the entry's address
/// marker and its `Entry`, the minted `SecondaryEntry` (inside the runtime's entry module,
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
    text.push_str("}\n");
    for hart in vectors.secondaries() {
        add_line!(
            text,
            "impl crate::secondary::Entry for crate::secondary::SecondaryHart<{hart}> {{\n    const HART: oer_portable_machine_riscv::HartId = oer_portable_machine_riscv::OnHart::<{hart}>::HART;\n}}\nimpl crate::secondary::entered::Entered for crate::secondary::SecondaryHart<{hart}> {{\n    fn entry() -> oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry {{\n        // SAFETY: `{entry}` is the generated entry of hart {hart} in this\n        // module's assembly: it implements the ROM-entry and launch handshake\n        // contract of `SecondaryEntry::new` and runs only from internal SRAM.\n        unsafe {{\n            oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry::new::<{hart}>(\n                core::ptr::addr_of!({entry}) as usize as u32,\n            )\n        }}\n    }}\n}}",
            entry = Vectors::secondary_entry(hart),
        );
    }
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
    add_line!(
        text,
        "pub(crate) safe static {}: crate::stacks::VectorEntry;",
        Vectors::UNSERVED
    );
    text.push_str("}; }\n");
    text
}

/// The constructor of an image's typed, per-hart MTVT rows: a line's word is its own entry
/// where the image's interrupt table has a row for it, else the one entry of every such line. Optional references have the pointer's
/// representation with a zero niche, preserving the hardware table words.
/// The image places the one static it makes ([`interrupt_table!`] of the runtime).
pub fn vector_tables(vectors: &Vectors) -> Result<String> {
    let alignment = vectors.table_alignment;
    let mut text = format!(
        "// Generated from the chip interrupt geometry.\n\
         #[repr(C)]\n\
         pub struct VectorEntry([u8; 0]);\n\
         /// One hart's vector table.\n\
         #[repr(C, align({alignment}))]\n\
         pub struct VectorTable([Option<&'static VectorEntry>; VECTOR_TABLE_WORDS]);\n\
         const _: () = {{\n\
         if core::mem::size_of::<VectorEntry>() != 0 {{ panic!(\"vector entry must be zero sized\"); }}\n\
         if core::mem::size_of::<Option<&VectorEntry>>() != {pointer} {{ panic!(\"vector reference must occupy one word\"); }}\n\
         if core::mem::size_of::<VectorTable>() != VECTOR_TABLE_WORDS * {pointer} {{ panic!(\"vector table size disagrees with its geometry\"); }}\n\
         }};\n\
         /// The harts' vector tables, each at its hart's number.\n\
         pub type VectorTables = [VectorTable; {tabled}];\n\
         type Rows<'a> = &'a [oer_soc_espressif_family_interrupt_table::__private::Declared];\n\
         /// `own` where `rows` has one of `line` on `hart`, else the entry of a line without.\n\
         const fn entered(mut rows: Rows<'_>, hart: u8, line: u8, own: &'static VectorEntry) -> &'static VectorEntry {{\n\
         while let [row, rest @ ..] = rows {{\n\
         if row.present && row.binding.hart == hart && row.binding.line == line {{ return own; }}\n\
         rows = rest;\n\
         }}\n\
         &crate::layout::{unserved}\n\
         }}\n\
         /// The vector tables of an image whose interrupt table has `rows`.\n\
         pub const fn vector_tables(rows: Rows<'_>) -> VectorTables {{ [\n",
        alignment = alignment,
        // A table's word is a pointer: the hart's XLEN.
        pointer = vectors.pointer_bytes,
        tabled = vectors.tabled(),
        unserved = Vectors::UNSERVED,
    );
    for hart in 0..vectors.tabled() {
        // Line 0 is no source's: it has no row, and so the entry of such lines.
        if vectors.runs(hart) {
            add_line!(
                text,
                "VectorTable([Some(&crate::layout::{}),",
                Vectors::UNSERVED
            );
        } else {
            text.push_str("VectorTable([None,\n");
        }
        for line in 1..vectors.slots {
            if line < vectors.lines && vectors.runs(hart) {
                add_line!(
                    text,
                    "Some(entered(rows, {hart}, {line}, &crate::layout::{})),",
                    Vectors::entry(hart, line)
                );
            } else {
                text.push_str("None,\n");
            }
        }
        text.push_str("]),\n");
    }
    text.push_str("] }\n");
    Ok(text)
}

/// The CLIC's level bits and the level of a line without a row, which the HAL's interrupt
/// controller writes.
pub fn clic_bits(vectors: &Vectors) -> String {
    format!(
        "/// MNLBITS written by HAL.\n\
         pub const LEVEL_BITS: u8 = {};\n\
         /// The level of a line without a row in the image's interrupt table: the lowest.\n\
         pub const UNSERVED_LEVEL: u16 = {};\n",
        vectors.level_bits,
        Vectors::UNSERVED_LEVEL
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
    let choices =
        of(&|hart| format!("crate::system::platform::Hart::H{hart} => self.hart{hart}.words(),\n"));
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
         fn pending(&self, hart: crate::system::platform::Hart) -> [u32; SOURCE_WORDS] {{\n\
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
         pub const VECTOR_TABLE_ALIGNMENT_BYTES: usize = {table_alignment};\n",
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
    );
    Ok(rust)
}

/// `EXCEPTION_ENTRY_ALIGN` of a build that names no chip: assembling it fails.
const WITHOUT_CHIP: &str = "    .macro EXCEPTION_ENTRY_ALIGN\n    .error \"the exception entry's alignment needs the chip's facts\"\n    .endm\n";

/// The macro that puts an exception entry on the boundary that `mtvec` keeps
/// (`[interrupts] mtvec-alignment-bytes`), for the chip that a build names, with the facts'
/// files it was read from, for the recipe to track; without a chip it does not assemble.
///
/// # Errors
///
/// The chip's facts do not load or state no interrupts.
pub fn exception_entry(chip: Option<&str>) -> Result<(String, Vec<String>)> {
    let Some(id) = chip else {
        return Ok((WITHOUT_CHIP.into(), Vec::new()));
    };
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    Ok((exception_entry_align(&Vectors::of(&facts)?), files))
}

pub(crate) fn exception_entry_align(vectors: &Vectors) -> String {
    format!(
        "    .macro EXCEPTION_ENTRY_ALIGN\n    .balign {}\n    .endm\n",
        vectors.mtvec_alignment
    )
}
