//! The fixed part of every entry script: what a linked ELF holds and no
//! memory takes. Named so that `--orphan-handling=error` refuses every
//! other input section that no row places.

use alloc::{string::ToString, vec::Vec};

use crate::{Entry, Sections, Source};

const FILE: &str = "build/link/script/src/fixed.rs";

/// The DWARF sections a link keeps. `.debug_aranges` is not among them
/// ([`DROPPED`]).
pub const DEBUG: [&str; 14] = [
    ".debug_abbrev",
    ".debug_info",
    ".debug_line",
    ".debug_loc",
    ".debug_ranges",
    ".debug_str",
    ".debug_frame",
    ".debug_line_str",
    ".debug_loclists",
    ".debug_rnglists",
    ".debug_str_offsets",
    ".debug_addr",
    ".debug_pubnames",
    ".debug_pubtypes",
];

/// The toolchain's metadata: its comment and the compiler's frame records
/// (`-Z emit-stack-sizes`, which a stack analysis reads).
pub const METADATA: [&str; 2] = [".comment", ".stack_sizes"];

/// The symbol tables.
pub const TABLES: [&str; 3] = [".symtab", ".strtab", ".shstrtab"];

/// The input section every link drops: LLVM 22's fat-LTO aranges builder
/// can append a compilation unit's low address after later functions in a
/// shared input section, encoding a backward span as an enormous length.
/// The units' ranges and line tables stay; this optional accelerator of
/// address-to-unit lookup goes.
pub const DROPPED: &str = ".debug_aranges";

/// The fixed part, as one block of the script's own order.
pub fn sections() -> Sections {
    let source = |fact: &str| Source::new(fact, FILE);
    let mut entries = Vec::new();
    entries.push(Entry::Discard {
        inputs: alloc::vec![DROPPED.to_string()],
        source: source("LLVM 22's fat-LTO aranges can hold a backward span: dropped"),
    });
    entries.extend(METADATA.map(|name| Entry::Info {
        name: name.to_string(),
        begins: 0,
        source: source("the toolchain's metadata, which takes no memory"),
    }));
    entries.extend(DEBUG.iter().chain(&TABLES).map(|name| Entry::Unallocated {
        name: (*name).to_string(),
        source: source("debugging information and symbol tables, which take no memory"),
    }));
    Sections {
        entries,
        insert: None,
    }
}
