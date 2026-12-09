# oer-tools-analysis-elf

The one view of ELF files and static archives that every host tool reads
through; nothing else parses `llvm-nm` or `llvm-objdump` output or walks
`object` for symbols, sections or relocations. It names no architecture
(the layer test `the_elf_crate_names_no_architecture`): what RV32 gives a
file (its relocation table, its functions, its build attributes, the
machine an executable must be) is
[`oer-tools-analysis-riscv-program`](../riscv-program/README.md)'s.

- A file is read once as its kind: `File::read(bytes)` gives
  `File::{Archive, Object, Executable}`, and refuses another ELF (a shared
  object, a core file) by its `e_type`. A reader of one kind reads that
  kind (`Object::read`, `Executable::read`, `Archive::read`), which refuses
  another by its `e_type`; a reader of any input matches the `File` once.
- `Archive::members()` yields every member in order: a `Member` (its index,
  name and `Object`), or a `NotObject` naming its `Reason` (`NotElf`,
  `Bitcode`, `Thin`, `Malformed`, `Unreadable`, `NotRelocatable` with the
  member's `e_type`); no member is dropped, and each caller decides what
  each reason means to it. An unreadable member ends the archive.
- What both kinds hold is `Contents`, reached by `contents()`: symbols at
  their `Place` (`InSection { section, offset }`, `Absolute`, `Common`,
  `Undefined`), sections without addresses, relocations at their `offset`
  in the section they patch, the `header()` (class, byte order,
  `e_machine`) and `header_flags()`. It gives no address and takes none.
  An executable's addresses are `Executable`'s: its `symbols()`
  (`LinkedSymbol`), `symbol`, `address`, `addresses`, `sections()`
  (`LinkedSection`, with `contains` and `word`), `relocations()`
  (`LinkedRelocation`, at the address it patches), `target_address`,
  `entry`, `program_headers` and `segments`. An executable with a defined
  symbol below its section, which has no place there, is refused at its
  reading. `StorageBounds` and the DWARF `Symbolizer`, which answer by
  address, take an `Executable`; `dwarf::load` and `DebugSections` read
  `Contents`. `is_binary` and `is_bitcode` recognize the bytes.
- `SymbolKind::of_type` and `SectionKind::of` classify raw symbol and section
  types into the same types the parsed views use. Symbol classification
  matches `object`, including common data and GNU indirect functions.
- `classify` owns section indices (`SHN_XINDEX` uses its extended index),
  section flags including TLS and object types. Its header-only
  `is_executable_image` recognizes little-endian executables without another
  inventory pass. Consumers of captured ELF facts share these classifications
  without depending on `object`.
- Symbols: `symbols()`, `symbol(name)`, `demangle(name)`.
- Sections: `sections()`, `section(index)`, `section_by_name`, with their
  allocation, write, execute, TLS and `NOBITS` flags, header type
  (`SectionKind`), the section a `REL`/`RELA` section relocates
  (`relocates`), file offset and bytes (a section whose range leaves the
  file reads as empty: check `file_offset + size` before trusting it);
  `symbol_table_section()` and `dynamic_symbols()`. `raw_symbols()` lists
  every entry of both tables with its name as raw bytes, `None` when it
  cannot be read, where `symbols()` skips such an entry.
- Program headers: `program_headers()`, each with its type
  (`ProgramHeaderKind`: load, dynamic, interpreter, TLS), addresses, file and
  memory sizes and permissions; `header_flags()` is the raw `e_flags`.
- No `object` type appears in the public interface: callers see only these
  views and this crate's `Error`. `object`, `gimli` and `addr2line` are this
  crate's to depend on; `oer-tools-analysis-blobray-artifacts`, Blobray's metered streaming
  reader and object writer, is the one other owner of `object`
  ([format libraries](../riscv-README.md#format-libraries)).
- Relocations: `relocations(section)`, each with an explicit or implicit
  (`SHT_REL`, in the patched word) addend; an executable's
  `target_address`. A
  relocation's `r_type` is a number here; its meaning is the
  architecture's.
- `dwarf::Symbolizer::frames(address)`: the inline chain at an address with
  each frame's demangled function, file and line. `Symbolizer::new` copies
  each debug section; `Symbolizer::shared` reads them as ranges of the ELF's
  shared bytes. `dwarf::load` gives the debug information itself to
  analyses that read DWARF entries; `dwarf::DebugSections` lends it from
  the ELF's bytes without copies. A compressed debug section is an error:
  `object` is built without its compression feature.

It has no repository path dependency, so Blobray's standalone extraction
takes it by path beside the RV32 crates. Blobray's own artifact inventory
(`tools/analysis/blobray-artifacts`) stays separate: it streams member and
section bytes under Blobray's work budget and
keeps artifact, member and symbol-table identities for evidence, which a
whole-file view does not.
