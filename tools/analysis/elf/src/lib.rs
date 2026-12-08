//! The one view of ELF files and static archives: symbols with their
//! aliases by address, sections, relocations with the one RV32 relocation
//! table ([`rv32`]), the functions of a relocatable object with their
//! relocation sites, and source locations from DWARF ([`dwarf`]).
//!
//! Every host tool that reads an ELF reads it through this crate instead of
//! parsing `llvm-nm` or `llvm-objdump` output or walking `object` itself.
//! It depends on no other repository package, so Blobray's standalone
//! extraction takes it by path.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use object::read::archive::ArchiveFile;
use object::{
    Object as _, ObjectSection, ObjectSegment, ObjectSymbol, RelocationFlags, RelocationTarget,
};
use std::collections::BTreeMap;
use std::fmt;

mod attributes;
pub mod classify;
pub mod dwarf;
pub mod rv32;

pub use attributes::Architecture;

/// Why a file could not be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error(String);

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// An `object` parse failure as this crate's error; private, so no `object`
/// type appears in the public interface.
fn parse_error(error: object::Error) -> Error {
    Error(error.to_string())
}

pub type Result<T> = std::result::Result<T, Error>;

/// The linked extent of storage. Placement and stack consumers share this
/// result; an extent says nothing about the current value of a pointer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageBounds {
    pub start: u64,
    pub end: u64,
    pub capacity: u64,
}

impl StorageBounds {
    pub fn new(start: u64, end: u64) -> Result<Self> {
        let capacity = end
            .checked_sub(start)
            .ok_or_else(|| Error::new(format!("reversed storage {start:#x}..{end:#x}")))?;
        Ok(Self {
            start,
            end,
            capacity,
        })
    }

    pub fn range(file: &Elf<'_>, bottom: &str, top: &str) -> Result<Option<Self>> {
        match (file.address(bottom), file.address(top)) {
            (None, None) => Ok(None),
            (Some(start), Some(end)) => Self::new(start, end).map(Some),
            _ => Err(Error::new(format!(
                "the image links only one of `{bottom}` and `{top}`"
            ))),
        }
    }

    /// Empty placed sections are valid; a stack budget needs nonempty storage.
    pub fn nonempty(self) -> Result<Self> {
        if self.capacity == 0 {
            return Err(Error::new(format!(
                "empty storage {:#x}..{:#x}",
                self.start, self.end
            )));
        }
        Ok(self)
    }

    pub fn symbol(file: &Elf<'_>, name: &str) -> Result<Option<Self>> {
        let Some(symbol) = file.symbol(name) else {
            return Ok(None);
        };
        let end = symbol
            .address
            .checked_add(symbol.size)
            .ok_or_else(|| Error::new(format!("storage `{name}` overflows")))?;
        Self::new(symbol.address, end).map(Some)
    }
}

/// What a symbol names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SymbolKind {
    Text,
    Data,
    Section,
    File,
    Tls,
    Unknown,
}

impl SymbolKind {
    /// Classify the type nibble of `st_info`, with the same interpretation as
    /// the ELF reader: common objects are data and GNU indirect functions text.
    pub fn of_type(st_type: u8) -> Self {
        use object::elf::*;
        match SymbolType(st_type) {
            STT_FUNC | STT_GNU_IFUNC => Self::Text,
            STT_OBJECT | STT_COMMON => Self::Data,
            STT_SECTION => Self::Section,
            STT_FILE => Self::File,
            STT_TLS => Self::Tls,
            _ => Self::Unknown,
        }
    }
}

/// One entry of the static symbol table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol<'data> {
    /// Index in the symbol table.
    pub index: usize,
    pub name: &'data str,
    pub address: u64,
    pub size: u64,
    pub kind: SymbolKind,
    /// Defined in this file: neither undefined nor common. Section, file
    /// and absolute linker symbols are defined.
    pub defined: bool,
    pub global: bool,
    /// Index of the section that defines it.
    pub section: Option<usize>,
}

impl Symbol<'_> {
    /// The name demangled, without Rust's legacy hash.
    pub fn demangled(&self) -> String {
        demangle(self.name)
    }
}

/// A Rust (legacy or v0) name demangled without hashes; any other name as is.
pub fn demangle(name: &str) -> String {
    addr2line::demangle_auto(name.into(), None).into_owned()
}

/// One symbol-table entry whose name is kept as raw bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawSymbol<'data> {
    /// Index in its symbol table.
    pub index: usize,
    /// The name's bytes; `None` when the name cannot be read.
    pub name: Option<&'data [u8]>,
    pub address: u64,
    pub size: u64,
    pub kind: SymbolKind,
    /// Defined in this file: neither undefined nor common.
    pub defined: bool,
    pub global: bool,
    /// Index of the section that defines it.
    pub section: Option<usize>,
}

/// One section header.
#[derive(Clone, Debug)]
pub struct Section<'data> {
    pub index: usize,
    pub name: &'data str,
    pub address: u64,
    pub size: u64,
    /// `SHF_ALLOC`: occupies memory at run time.
    pub allocated: bool,
    /// `SHF_WRITE`.
    pub writable: bool,
    /// `SHF_EXECINSTR`.
    pub executable: bool,
    /// `SHF_TLS`.
    pub tls: bool,
    /// `SHT_NOBITS`: no bytes in the file.
    pub nobits: bool,
    /// What the section header says it holds.
    pub kind: SectionKind,
    /// For a `SHT_REL` or `SHT_RELA` section, the section it relocates
    /// (`sh_info`).
    pub relocates: Option<usize>,
    /// Where its bytes start in the file; zero for `NOBITS`.
    pub file_offset: u64,
    /// The section's bytes in the file; empty for `NOBITS`.
    pub data: &'data [u8],
}

/// The type of a section header (`sh_type`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionKind {
    /// `SHT_PROGBITS`: contents the file carries.
    Program,
    /// `SHT_NOBITS`.
    NoBits,
    /// `SHT_SYMTAB`.
    SymbolTable,
    /// `SHT_DYNSYM`.
    DynamicSymbolTable,
    /// `SHT_REL`.
    Rel,
    /// `SHT_RELA`.
    Rela,
    /// `SHT_DYNAMIC`.
    Dynamic,
    /// Any other type.
    Other(u32),
}

impl SectionKind {
    /// Classify the raw section-header `sh_type`.
    pub fn of(sh_type: u32) -> Self {
        use object::elf::*;
        match object::elf::SectionType(sh_type) {
            SHT_PROGBITS => Self::Program,
            SHT_NOBITS => Self::NoBits,
            SHT_SYMTAB => Self::SymbolTable,
            SHT_DYNSYM => Self::DynamicSymbolTable,
            SHT_REL => Self::Rel,
            SHT_RELA => Self::Rela,
            SHT_DYNAMIC => Self::Dynamic,
            other => Self::Other(other.0),
        }
    }
}

/// One program header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProgramHeader {
    pub kind: ProgramHeaderKind,
    pub address: u64,
    pub file_offset: u64,
    /// Bytes the file carries.
    pub file_size: u64,
    /// Bytes in memory; beyond `file_size` they are zero.
    pub memory_size: u64,
    /// The raw `p_flags`; [`ProgramHeader::readable`], `writable` and
    /// `executable` name its permission bits.
    pub flags: u32,
}

impl ProgramHeader {
    /// `PF_R`.
    pub fn readable(&self) -> bool {
        self.flags & object::elf::PF_R.0 != 0
    }

    /// `PF_W`.
    pub fn writable(&self) -> bool {
        self.flags & object::elf::PF_W.0 != 0
    }

    /// `PF_X`.
    pub fn executable(&self) -> bool {
        self.flags & object::elf::PF_X.0 != 0
    }
}

/// The type of a program header (`p_type`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramHeaderKind {
    /// `PT_LOAD`.
    Load,
    /// `PT_DYNAMIC`.
    Dynamic,
    /// `PT_INTERP`.
    Interpreter,
    /// `PT_TLS`.
    Tls,
    /// Any other type.
    Other(u32),
}

impl Section<'_> {
    /// Whether `address` lies in the section's address range.
    pub fn contains(&self, address: u64) -> bool {
        address
            .checked_sub(self.address)
            .is_some_and(|offset| offset < self.size)
    }

    /// The little-endian word at `address`, when the file holds it.
    pub fn word(&self, address: u64) -> Option<u32> {
        let at = usize::try_from(address.checked_sub(self.address)?).ok()?;
        let bytes = self.data.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_le_bytes(*bytes))
    }
}

/// One loadable program segment.
#[derive(Clone, Debug)]
pub struct Segment<'data> {
    pub address: u64,
    /// Size in memory.
    pub size: u64,
    /// `PF_X`.
    pub executable: bool,
    /// The segment's bytes in the file, which may be fewer than `size`.
    pub data: &'data [u8],
}

impl<'data> Segment<'data> {
    /// The `length` file bytes at `address`, when the segment holds them all.
    pub fn bytes(&self, address: u64, length: usize) -> Option<&'data [u8]> {
        let at = usize::try_from(address.checked_sub(self.address)?).ok()?;
        self.data.get(at..at.checked_add(length)?)
    }
}

/// What a relocation refers to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    /// The symbol at this symbol-table index.
    Symbol(usize),
    /// The start of the section at this index.
    Section(usize),
    /// No symbol: the addend is the value.
    Absolute,
    /// A form an RV32 ELF does not use.
    Other,
}

/// One relocation of a section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Relocation {
    /// The section it patches.
    pub section: usize,
    /// `r_offset`: the address it patches in a linked file, its offset in
    /// the section in a relocatable object.
    pub at: u64,
    /// ELF `r_type`; [`rv32::kind`] describes it.
    pub r_type: u32,
    pub target: Target,
    pub addend: i64,
    /// The addend is the patched word's own contents (`SHT_REL`), not an
    /// explicit field (`SHT_RELA`).
    pub implicit_addend: bool,
}

/// A code symbol with every other name at its address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    pub address: u32,
    pub size: u32,
    /// Every symbol name at `address`, raw and sorted.
    pub names: Vec<String>,
    /// Index of the section that holds it.
    pub section: usize,
}

impl Function {
    /// The first name, or the address when it has none.
    pub fn label(&self) -> String {
        match self.names.first() {
            Some(name) => name.clone(),
            None => format!("{:#010x}", self.address),
        }
    }
}

/// What one relocation inside a relocatable function refers to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reference {
    /// A position in the function's own section: the target's offset
    /// (addend included) from the function start. Section symbols and local
    /// labels resolve here.
    Local(i64),
    /// A named symbol elsewhere.
    Symbol(String),
    /// A section or unnamed symbol of another section.
    Anonymous,
    /// A non-symbol target.
    Other,
}

/// One relocation inside a relocatable function.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Site {
    /// Byte offset from the function start.
    pub offset: usize,
    /// ELF `r_type`.
    pub r_type: u32,
    pub reference: Reference,
}

/// A defined, sized function of a relocatable object (or of an ELF image)
/// with its bytes and the relocations inside them, by offset.
#[derive(Clone, Debug)]
pub struct Code<'data> {
    /// Archive member, or empty for a standalone file.
    pub member: String,
    /// Index of its symbol in the static symbol table.
    pub symbol: usize,
    pub name: &'data str,
    pub bytes: &'data [u8],
    pub sites: Vec<Site>,
}

/// One parsed ELF file.
pub struct Elf<'data> {
    file: object::File<'data>,
    capture_id: u64,
}

/// Whether `bytes` are a static archive or an ELF file.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(b"!<arch>\n") || bytes.starts_with(b"\x7fELF")
}

/// One member of [`objects`] that is an ELF file: its place in the
/// archive, its member name (empty for a single file) and the parsed file.
pub struct Object<'data> {
    pub index: usize,
    pub member: String,
    pub elf: Elf<'data>,
}

/// One member of [`objects`] that is no ELF object, by name, with why.
#[derive(Debug, Eq, PartialEq)]
pub struct NotObject<'data> {
    pub index: usize,
    pub member: String,
    pub reason: Reason<'data>,
}

/// Why a member is no ELF object.
#[derive(Debug, Eq, PartialEq)]
pub enum Reason<'data> {
    /// Neither ELF nor LLVM bitcode: a linker script, metadata, text or
    /// another format.
    NotElf,
    /// LLVM bitcode (raw or in its wrapper), with its bytes.
    Bitcode(&'data [u8]),
    /// A member of a thin archive, whose bytes live outside the archive.
    Thin,
    /// ELF magic, but the file does not parse.
    Malformed(Error),
    /// The archive's member header or data cannot be read; no member after
    /// it is read.
    Unreadable(Error),
}

impl fmt::Display for Reason<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotElf => f.write_str("not an ELF object"),
            Self::Bitcode(_) => f.write_str("LLVM bitcode"),
            Self::Thin => f.write_str("a thin archive's member, whose bytes live elsewhere"),
            Self::Malformed(error) => write!(f, "malformed ELF: {error}"),
            Self::Unreadable(error) => write!(f, "unreadable member: {error}"),
        }
    }
}

impl fmt::Display for NotObject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.member.is_empty() {
            write!(f, "member {}: {}", self.index, self.reason)
        } else {
            write!(f, "{}: {}", self.member, self.reason)
        }
    }
}

impl From<NotObject<'_>> for Error {
    fn from(not: NotObject<'_>) -> Self {
        Self(not.to_string())
    }
}

/// Whether `bytes` are LLVM bitcode: its raw magic or its wrapper's.
pub fn is_bitcode(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BC\xc0\xde") || bytes.starts_with(&[0xde, 0xc0, 0x17, 0x0b])
}

/// Every member of `bytes`, in archive order, as an [`Object`] or as the
/// [`NotObject`] that names why it is none: each member of a static or thin
/// archive, or the single file `bytes` with an empty name. An archive whose
/// header cannot be read is refused.
pub fn objects(bytes: &[u8]) -> Result<Objects<'_>> {
    if bytes.starts_with(b"!<arch>\n") || bytes.starts_with(b"!<thin>\n") {
        let archive = ArchiveFile::parse(bytes).map_err(parse_error)?;
        return Ok(Objects(Members::Archive {
            bytes,
            members: archive.members(),
            index: 0,
        }));
    }
    Ok(Objects(Members::Single(Some(bytes))))
}

/// The members [`objects`] reads, one at a time.
pub struct Objects<'data>(Members<'data>);

enum Members<'data> {
    Single(Option<&'data [u8]>),
    Archive {
        bytes: &'data [u8],
        members: object::read::archive::ArchiveMemberIterator<'data>,
        index: usize,
    },
    /// After an unreadable member header: nothing after it can be found.
    Ended,
}

impl<'data> Iterator for Objects<'data> {
    type Item = std::result::Result<Object<'data>, NotObject<'data>>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            Members::Single(bytes) => bytes.take().map(|bytes| classify(0, String::new(), bytes)),
            Members::Archive {
                bytes,
                members,
                index,
            } => {
                let at = *index;
                *index = at.saturating_add(1);
                let member = match members.next()? {
                    Ok(member) => member,
                    Err(error) => {
                        self.0 = Members::Ended;
                        return Some(Err(NotObject {
                            index: at,
                            member: String::new(),
                            reason: Reason::Unreadable(parse_error(error)),
                        }));
                    }
                };
                let name = String::from_utf8_lossy(member.name()).into_owned();
                if member.is_thin() {
                    return Some(Err(NotObject {
                        index: at,
                        member: name,
                        reason: Reason::Thin,
                    }));
                }
                Some(match member.data(*bytes) {
                    Ok(data) => classify(at, name, data),
                    Err(error) => Err(NotObject {
                        index: at,
                        member: name,
                        reason: Reason::Unreadable(parse_error(error)),
                    }),
                })
            }
            Members::Ended => None,
        }
    }
}

fn classify<'data>(
    index: usize,
    member: String,
    bytes: &'data [u8],
) -> std::result::Result<Object<'data>, NotObject<'data>> {
    let reason = if bytes.starts_with(b"\x7fELF") {
        match Elf::parse(bytes) {
            Ok(elf) => return Ok(Object { index, member, elf }),
            Err(error) => Reason::Malformed(error),
        }
    } else if is_bitcode(bytes) {
        Reason::Bitcode(bytes)
    } else {
        Reason::NotElf
    };
    Err(NotObject {
        index,
        member,
        reason,
    })
}

impl<'data> Elf<'data> {
    /// Parse an ELF file.
    pub fn parse(bytes: &'data [u8]) -> Result<Self> {
        let file = object::File::parse(bytes).map_err(parse_error)?;
        if file.format() != object::BinaryFormat::Elf {
            return Err(Error::new("not an ELF file"));
        }
        static NEXT_CAPTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let capture_id = NEXT_CAPTURE
            .fetch_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |n| n.checked_add(1),
            )
            .map_err(|_| Error::new("ELF capture identities exhausted"))?;
        Ok(Self { file, capture_id })
    }

    /// Parse a static little-endian RV32 executable.
    pub fn executable(bytes: &'data [u8]) -> Result<Self> {
        let elf = Self::parse(bytes)?;
        if elf.file.kind() != object::ObjectKind::Executable
            || elf.file.architecture() != object::Architecture::Riscv32
            || !elf.file.is_little_endian()
        {
            return Err(Error::new("not a static little-endian RV32 executable"));
        }
        Ok(elf)
    }

    /// The header's entry point (`e_entry`).
    pub fn entry(&self) -> u64 {
        self.file.entry()
    }

    /// Whether the file is a relocatable object.
    pub fn is_relocatable(&self) -> bool {
        self.file.kind() == object::ObjectKind::Relocatable
    }

    /// Whether the file has a static symbol table.
    pub fn has_symbol_table(&self) -> bool {
        self.file.symbol_table().is_some()
    }

    /// The underlying `object` view, for this crate's DWARF reader only:
    /// no `object` type leaves the crate.
    pub(crate) fn object(&self) -> &object::File<'data> {
        &self.file
    }

    /// Every symbol of the static symbol table, in table order. Symbols
    /// whose name is unreadable are skipped.
    pub fn symbols(&self) -> impl Iterator<Item = Symbol<'data>> + '_ {
        self.file.symbols().filter_map(symbol)
    }

    /// Process-local identity of this immutable parsed capture. A newly
    /// parsed image, including identical bytes, requires fresh proof context.
    pub fn capture_id(&self) -> u64 {
        self.capture_id
    }

    /// The symbol at `index` of the static symbol table.
    pub fn symbol_at(&self, index: usize) -> Result<Symbol<'data>> {
        let entry = self
            .file
            .symbol_by_index(object::SymbolIndex(index))
            .map_err(parse_error)?;
        symbol(entry).ok_or_else(|| Error::new(format!("symbol {index} has no readable name")))
    }

    /// The first defined symbol named `name`.
    pub fn symbol(&self, name: &str) -> Option<Symbol<'data>> {
        self.symbols().find(|s| s.defined && s.name == name)
    }

    /// The address of the first defined symbol named `name`.
    pub fn address(&self, name: &str) -> Option<u64> {
        self.symbol(name).map(|s| s.address)
    }

    /// Every defined, named symbol by name; a name defined twice keeps its
    /// first address.
    pub fn addresses(&self) -> BTreeMap<&'data str, u64> {
        let mut map = BTreeMap::new();
        for s in self.symbols().filter(|s| s.defined && !s.name.is_empty()) {
            map.entry(s.name).or_insert(s.address);
        }
        map
    }

    /// Every program header, in table order; none for a file without them.
    pub fn program_headers(&self) -> Vec<ProgramHeader> {
        use object::read::elf::{FileHeader, ProgramHeader as _};
        fn headers<H: FileHeader>(file: &object::read::elf::ElfFile<'_, H>) -> Vec<ProgramHeader> {
            let endian = file.endian();
            file.elf_program_headers()
                .iter()
                .map(|header| ProgramHeader {
                    kind: match header.p_type(endian) {
                        object::elf::PT_LOAD => ProgramHeaderKind::Load,
                        object::elf::PT_DYNAMIC => ProgramHeaderKind::Dynamic,
                        object::elf::PT_INTERP => ProgramHeaderKind::Interpreter,
                        object::elf::PT_TLS => ProgramHeaderKind::Tls,
                        other => ProgramHeaderKind::Other(other.0),
                    },
                    address: header.p_vaddr(endian).into(),
                    file_offset: header.p_offset(endian).into(),
                    file_size: header.p_filesz(endian).into(),
                    memory_size: header.p_memsz(endian).into(),
                    flags: header.p_flags(endian).0,
                })
                .collect()
        }
        match &self.file {
            object::File::Elf32(file) => headers(file),
            object::File::Elf64(file) => headers(file),
            _ => Vec::new(),
        }
    }

    /// The raw `e_flags` of the file header.
    pub fn header_flags(&self) -> u32 {
        match self.file.flags() {
            object::FileFlags::Elf { e_flags, .. } => e_flags.0,
            _ => 0,
        }
    }

    /// The section index of the static symbol table, when the file has one.
    pub fn symbol_table_section(&self) -> Option<usize> {
        self.sections()
            .find(|section| section.kind == SectionKind::SymbolTable)
            .map(|section| section.index)
    }

    /// Every entry of the static and then the dynamic symbol table, in table
    /// order, with its name as raw bytes: `None` when the name cannot be
    /// read. Unlike [`Elf::symbols`], no entry is skipped, so a reader can
    /// select entries by section first and refuse an unreadable name only
    /// where it matters.
    pub fn raw_symbols(&self) -> impl Iterator<Item = RawSymbol<'data>> + '_ {
        self.file
            .symbols()
            .chain(self.file.dynamic_symbols())
            .map(raw_symbol)
    }

    /// The entry at `index` of the static symbol table, its name as raw
    /// bytes and never required to be readable.
    pub fn raw_symbol_at(&self, index: usize) -> Result<RawSymbol<'data>> {
        Ok(raw_symbol(
            self.file
                .symbol_by_index(object::SymbolIndex(index))
                .map_err(parse_error)?,
        ))
    }

    /// Every symbol of the dynamic symbol table, in table order. Symbols
    /// whose name is unreadable are skipped.
    pub fn dynamic_symbols(&self) -> impl Iterator<Item = Symbol<'data>> + '_ {
        self.file.dynamic_symbols().filter_map(symbol)
    }

    /// Every loadable segment, in program-header order.
    pub fn segments(&self) -> impl Iterator<Item = Segment<'data>> + '_ {
        self.file.segments().map(|segment| Segment {
            address: segment.address(),
            size: segment.size(),
            executable: matches!(
                segment.flags(),
                object::SegmentFlags::Elf { p_flags, .. } if p_flags.contains(object::elf::PF_X)
            ),
            data: segment.data().unwrap_or_default(),
        })
    }

    /// Every section header, in table order.
    pub fn sections(&self) -> impl Iterator<Item = Section<'data>> + '_ {
        self.file.sections().map(|s| section(&self.file, &s))
    }

    /// The section at `index`.
    pub fn section(&self, index: usize) -> Result<Section<'data>> {
        Ok(section(
            &self.file,
            &self
                .file
                .section_by_index(object::SectionIndex(index))
                .map_err(parse_error)?,
        ))
    }

    /// The first section named `name`.
    pub fn section_by_name(&self, name: &str) -> Option<Section<'data>> {
        self.file
            .section_by_name(name)
            .map(|s| section(&self.file, &s))
    }

    /// The relocations of the section at `index`, in file order, read as
    /// the caller iterates: nothing is collected.
    pub fn relocations(&self, index: usize) -> Result<impl Iterator<Item = Relocation> + '_> {
        let header = self
            .file
            .section_by_index(object::SectionIndex(index))
            .map_err(parse_error)?;
        Ok(header
            .relocations()
            .filter_map(move |(at, r)| relocation(index, at, &r)))
    }

    /// The value a relocation's symbol, section or absolute target plus its
    /// addend designates: an address in a linked file.
    pub fn target_address(&self, relocation: &Relocation) -> Result<u64> {
        let base = match relocation.target {
            Target::Symbol(index) => self.symbol_at(index)?.address,
            Target::Section(index) => self.section(index)?.address,
            Target::Absolute => 0,
            Target::Other => return Err(Error::new("relocation without a target")),
        };
        Ok(base.wrapping_add_signed(relocation.addend))
    }

    /// The defined code symbols of an executable as functions, ascending by
    /// address: its function symbols, and its global untyped symbols in an
    /// executable section outside every sized function, such as assembly
    /// entries and a linked image's `__call_*` trampolines. Symbols at one address
    /// are one function with all their names. A symbol without a size
    /// extends to the next code symbol of its section, or to the section's
    /// end. Mapping symbols (`$x`, `$d`) and local labels (`.L`) are not
    /// functions.
    pub fn functions(&self) -> Result<Vec<Function>> {
        let sections: BTreeMap<usize, Section<'_>> = self
            .sections()
            .map(|section| (section.index, section))
            .collect();
        let executable = |s: &Symbol<'_>| {
            s.section
                .and_then(|index| sections.get(&index))
                .is_some_and(|section| section.executable)
        };
        let sized = self
            .symbols()
            .filter(|s| s.kind == SymbolKind::Text && s.size > 0)
            .map(|s| {
                let end = s.address.checked_add(s.size).ok_or_else(|| {
                    Error::new(format!(
                        "function symbol {}: its address {:#x} and size {:#x} pass the address space",
                        s.name, s.address, s.size
                    ))
                })?;
                Ok((s.address, end))
            })
            .collect::<Result<Vec<(u64, u64)>>>()?;
        let mut by_address: BTreeMap<u32, (u32, Vec<String>, usize)> = BTreeMap::new();
        for s in self.symbols() {
            let untyped_entry = s.kind == SymbolKind::Unknown
                && s.global
                && executable(&s)
                && !sized
                    .iter()
                    .any(|&(start, end)| s.address > start && s.address < end);
            if !s.defined || !(s.kind == SymbolKind::Text || untyped_entry) {
                continue;
            }
            if s.name.is_empty() || s.name.starts_with('$') || s.name.starts_with(".L") {
                continue;
            }
            let Some(section) = s.section else { continue };
            let address = u32::try_from(s.address).map_err(|_| Error::new("symbol beyond RV32"))?;
            let size = u32::try_from(s.size).map_err(|_| Error::new("symbol size beyond RV32"))?;
            let entry = by_address
                .entry(address)
                .or_insert((0, Vec::new(), section));
            entry.0 = entry.0.max(size);
            entry.1.push(s.name.to_owned());
        }
        let mut functions = Vec::with_capacity(by_address.len());
        let mut by_address = by_address.into_iter().peekable();
        while let Some((address, (size, mut names, section))) = by_address.next() {
            names.sort();
            names.dedup();
            let size = if size != 0 {
                size
            } else {
                let header = sections
                    .get(&section)
                    .ok_or_else(|| Error::new("symbol in a missing section"))?;
                let end = header.address.checked_add(header.size).ok_or_else(|| {
                    Error::new(format!(
                        "section {}: its address {:#x} and size {:#x} pass the address space",
                        header.name, header.address, header.size
                    ))
                })?;
                let next = by_address
                    .peek()
                    .map_or(end, |&(next, _)| u64::from(next).min(end));
                u32::try_from(next.saturating_sub(u64::from(address)))
                    .map_err(|_| Error::new("function extent beyond RV32"))?
            };
            if size == 0 {
                continue;
            }
            functions.push(Function {
                address,
                size,
                names,
                section,
            });
        }
        Ok(functions)
    }

    /// Every defined, sized, named function symbol with its bytes and the
    /// relocations inside them. A relocation targeting the function's own
    /// section through its section symbol or a local symbol is a
    /// [`Reference::Local`] offset, addend included.
    pub fn code(&self, member: &str) -> Result<Vec<Code<'data>>> {
        self.sized_functions(member, |s| !s.name.is_empty())
    }

    /// Every defined, sized function symbol as [`Elf::code`] reads it,
    /// unnamed ones included.
    pub fn every_code(&self, member: &str) -> Result<Vec<Code<'data>>> {
        self.sized_functions(member, |_| true)
    }

    /// The defined, sized function symbols `keep` admits, with their bytes
    /// and relocations.
    fn sized_functions(
        &self,
        member: &str,
        keep: impl Fn(&Symbol<'data>) -> bool,
    ) -> Result<Vec<Code<'data>>> {
        let mut relocations: BTreeMap<usize, Vec<Relocation>> = BTreeMap::new();
        for s in self.sections() {
            relocations.insert(s.index, self.relocations(s.index)?.collect());
        }
        let mut out = Vec::new();
        for s in self.symbols() {
            if s.kind != SymbolKind::Text || s.size == 0 || !s.defined || !keep(&s) {
                continue;
            }
            let Some(index) = s.section else { continue };
            let header = self.section(index)?;
            let start = s
                .address
                .checked_sub(header.address)
                .ok_or_else(|| {
                    Error::new(format!(
                        "{member}: {} at {:#x} lies below its section {} at {:#x}",
                        s.name, s.address, header.name, header.address
                    ))
                })
                .and_then(|offset| {
                    usize::try_from(offset).map_err(|_| Error::new("function offset overflow"))
                })?;
            let end = start
                .checked_add(usize::try_from(s.size).map_err(|_| Error::new("size overflow"))?)
                .ok_or_else(|| Error::new("function extent overflow"))?;
            let Some(bytes) = header.data.get(start..end) else {
                return Err(Error::new(format!(
                    "{member}: {} exceeds its section",
                    s.name
                )));
            };
            // A position `in_section` of the function's section, with the
            // relocation's addend, as an offset from the function's start:
            // the file's numbers, whose sum need not fit.
            let local = |r: &Relocation, in_section: Option<i64>| {
                in_section
                    .and_then(|offset| offset.checked_add(r.addend))
                    .zip(i64::try_from(start).ok())
                    .and_then(|(offset, start)| offset.checked_sub(start))
                    .map(Reference::Local)
                    .ok_or_else(|| {
                        Error::new(format!(
                            "{member}: {}: the relocation at {:#x} names a position outside the address space",
                            s.name, r.at
                        ))
                    })
            };
            let mut sites = Vec::new();
            for r in relocations.get(&index).into_iter().flatten() {
                // The relocation's place in the function, if it is inside it.
                let Some(offset) =
                    r.at.checked_sub(header.address)
                        .and_then(|o| usize::try_from(o).ok())
                        .filter(|offset| *offset < end)
                        .and_then(|offset| offset.checked_sub(start))
                else {
                    continue;
                };
                let reference = match r.target {
                    Target::Symbol(target) => {
                        let target = self.symbol_at(target)?;
                        if target.section == Some(index)
                            && (target.kind == SymbolKind::Section || !target.global)
                        {
                            local(r, signed_difference(target.address, header.address))?
                        } else if target.name.is_empty() || target.kind == SymbolKind::Section {
                            Reference::Anonymous
                        } else {
                            Reference::Symbol(target.name.to_owned())
                        }
                    }
                    Target::Section(target) if target == index => local(r, Some(0))?,
                    Target::Section(_) => Reference::Anonymous,
                    Target::Absolute | Target::Other => Reference::Other,
                };
                sites.push(Site {
                    offset,
                    r_type: r.r_type,
                    reference,
                });
            }
            sites.sort_by_key(|site| (site.offset, site.r_type));
            out.push(Code {
                member: member.to_owned(),
                symbol: s.index,
                name: s.name,
                bytes,
                sites,
            });
        }
        Ok(out)
    }
}

fn raw_symbol<'data>(entry: object::Symbol<'data, '_>) -> RawSymbol<'data> {
    RawSymbol {
        index: entry.index().0,
        name: entry.name_bytes().ok(),
        address: entry.address(),
        size: entry.size(),
        kind: symbol_kind(&entry),
        defined: !entry.is_undefined() && !entry.is_common(),
        global: entry.is_global(),
        section: entry.section_index().map(|index| index.0),
    }
}

fn symbol_kind(entry: &object::Symbol<'_, '_>) -> SymbolKind {
    match entry.flags() {
        object::SymbolFlags::Elf { st_info, .. } => SymbolKind::of_type(st_info.st_type().0),
        _ => SymbolKind::Unknown,
    }
}

fn symbol<'data>(entry: object::Symbol<'data, '_>) -> Option<Symbol<'data>> {
    let name = entry.name().ok()?;
    Some(Symbol {
        index: entry.index().0,
        name,
        address: entry.address(),
        size: entry.size(),
        kind: symbol_kind(&entry),
        defined: !entry.is_undefined() && !entry.is_common(),
        global: entry.is_global(),
        section: entry.section_index().map(|index| index.0),
    })
}

fn section<'data>(
    file: &object::File<'data>,
    header: &object::Section<'data, '_>,
) -> Section<'data> {
    let flags = classify::SectionFlags(match header.flags() {
        object::SectionFlags::Elf { sh_flags, .. } => sh_flags.0,
        _ => 0,
    });
    // Only `SHT_NOBITS` (and the null section) occupy no file bytes.
    let file_range = header.file_range();
    let nobits = file_range.is_none();
    let (sh_type, sh_info) = elf_section_header(file, header.index().0);
    let kind = SectionKind::of(sh_type);
    Section {
        index: header.index().0,
        name: header.name().unwrap_or_default(),
        address: header.address(),
        size: header.size(),
        allocated: flags.allocated(),
        writable: flags.writable(),
        executable: flags.executable(),
        tls: flags.tls(),
        nobits,
        kind,
        relocates: matches!(kind, SectionKind::Rel | SectionKind::Rela).then_some(sh_info as usize),
        file_offset: file_range.map_or(0, |(offset, _)| offset),
        data: if nobits {
            &[]
        } else {
            header.data().unwrap_or_default()
        },
    }
}

/// The `sh_type` and `sh_info` of the section at `index` of `file`.
fn elf_section_header(file: &object::File<'_>, index: usize) -> (u32, u32) {
    use object::read::elf::SectionHeader;
    let index = object::SectionIndex(index);
    match file {
        object::File::Elf32(elf) => elf
            .elf_section_table()
            .section(index)
            .map_or((0, 0), |header| {
                (header.sh_type(elf.endian()).0, header.sh_info(elf.endian()))
            }),
        object::File::Elf64(elf) => elf
            .elf_section_table()
            .section(index)
            .map_or((0, 0), |header| {
                (header.sh_type(elf.endian()).0, header.sh_info(elf.endian()))
            }),
        _ => (0, 0),
    }
}

/// `minuend - subtrahend` of two of a file's addresses, if an `i64` holds it.
fn signed_difference(minuend: u64, subtrahend: u64) -> Option<i64> {
    match minuend.checked_sub(subtrahend) {
        Some(ahead) => i64::try_from(ahead).ok(),
        None => subtrahend
            .checked_sub(minuend)
            .and_then(|behind| 0_i64.checked_sub_unsigned(behind)),
    }
}

fn relocation(section: usize, at: u64, r: &object::Relocation) -> Option<Relocation> {
    let RelocationFlags::Elf { r_type } = r.flags() else {
        return None;
    };
    Some(Relocation {
        section,
        at,
        r_type: r_type.0,
        target: match r.target() {
            RelocationTarget::Symbol(index) => Target::Symbol(index.0),
            RelocationTarget::Section(index) => Target::Section(index.0),
            RelocationTarget::Absolute => Target::Absolute,
            _ => Target::Other,
        },
        addend: r.addend(),
        implicit_addend: r.has_implicit_addend(),
    })
}

#[cfg(test)]
mod tests;
