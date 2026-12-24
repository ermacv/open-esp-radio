//! The one view of ELF files and static archives: symbols with their
//! aliases by address, sections, segments, raw relocations, and source
//! locations from DWARF ([`dwarf`]). It names no architecture: the reader
//! of one gives its relocations, its functions and its attributes their
//! meaning.
//!
//! Every host tool that reads an ELF reads it through this crate instead of
//! parsing `llvm-nm` or `llvm-objdump` output or walking `object` itself.
//! It depends on no other repository package, so Blobray's standalone
//! extraction takes it by path.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the sites are the host line's debt"
    )
)]
#![forbid(unsafe_code)]

use object::read::archive::ArchiveFile;
use object::{
    Object as _, ObjectSection, ObjectSegment, ObjectSymbol, RelocationFlags, RelocationTarget,
};
use std::collections::BTreeMap;
use std::fmt;

/// The index of a section in a file's section header table. A file's own
/// field (`st_shndx`, `sh_link`, `sh_info`, a relocation section's target)
/// becomes one at its reader; the table refuses one past its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SectionIndex(usize);

impl SectionIndex {
    /// The section at place `index` of the table.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// The index as a record or a file writes it.
    pub const fn get(self) -> usize {
        self.0
    }
}

impl fmt::Display for SectionIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// The index of a symbol in a file's symbol table (static or dynamic). A
/// file's own field (a relocation's `r_sym`) becomes one at its reader; the
/// table refuses one past its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SymbolIndex(usize);

impl SymbolIndex {
    /// The symbol at place `index` of the table.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// The index as a record or a file writes it.
    pub const fn get(self) -> usize {
        self.0
    }
}

impl fmt::Display for SymbolIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

pub mod classify;
pub mod dwarf;

/// Why a file could not be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    /// The file breaks its format, or a reader refuses it: said in its
    /// message.
    Refused(String),
    /// A well-formed ELF file of another `e_type` than a relocatable object
    /// or an executable (a shared object, a core file).
    OtherKind(u16),
}

impl Error {
    /// A refusal of a file, said in `message`: also a reader's of one
    /// architecture, which refuses what this crate reads.
    pub fn new(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(message) => f.write_str(message),
            Self::OtherKind(e_type) => write!(
                f,
                "an ELF file of type {e_type}, neither a relocatable object nor an executable"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// An `object` parse failure as this crate's error; private, so no `object`
/// type appears in the public interface.
fn parse_error(error: object::Error) -> Error {
    Error::Refused(error.to_string())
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

    pub fn range(file: &Executable<'_>, bottom: &str, top: &str) -> Result<Option<Self>> {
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

    pub fn symbol(file: &Executable<'_>, name: &str) -> Result<Option<Self>> {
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

/// Where a symbol of [`Contents`] is: in a section, at a place in it; or
/// what its value says where it has no place in its section. Its address
/// is an executable's ([`LinkedSymbol`]).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Place {
    /// Defined in the section at `section`, `offset` bytes from its start.
    /// A linker script's symbol past the section's end is here too: its
    /// offset is representable, and the section's address plus it gives
    /// the symbol's value back.
    InSection { section: SectionIndex, offset: u64 },
    /// A thread-local symbol of an executable (`STT_TLS`), whose header
    /// names `section`: its value is `offset` in the thread-local block,
    /// not an address, wherever the section lies.
    ThreadLocal { section: SectionIndex, offset: u64 },
    /// A symbol of an executable whose header names `section` and whose
    /// `value` lies below the section's address (a linker script's length
    /// or value): no place in the section, so the value is kept as it is.
    Outside { section: SectionIndex, value: u64 },
    /// Defined with no section (`SHN_ABS`).
    Absolute,
    /// A common symbol: storage the link allocates.
    Common,
    /// Undefined in this file.
    Undefined,
}

/// One entry of the static symbol table, as both kinds of file hold it:
/// its place, not its address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol<'data> {
    /// Index in the symbol table.
    pub index: SymbolIndex,
    pub name: &'data str,
    pub size: u64,
    pub kind: SymbolKind,
    pub global: bool,
    pub place: Place,
}

impl Symbol<'_> {
    /// Defined in this file: neither undefined nor common.
    pub fn defined(&self) -> bool {
        matches!(
            self.place,
            Place::InSection { .. }
                | Place::ThreadLocal { .. }
                | Place::Outside { .. }
                | Place::Absolute
        )
    }

    /// The index of the section its header names (`st_shndx`): the one
    /// that holds it, and for a thread-local or outside symbol the one it
    /// is given, where it has no address. Only [`Place::InSection`] says
    /// that it lies in the section.
    pub fn section(&self) -> Option<SectionIndex> {
        match self.place {
            Place::InSection { section, .. }
            | Place::ThreadLocal { section, .. }
            | Place::Outside { section, .. } => Some(section),
            Place::Absolute | Place::Common | Place::Undefined => None,
        }
    }

    /// The name demangled, without Rust's legacy hash.
    pub fn demangled(&self) -> String {
        demangle(self.name)
    }
}

/// One entry of an executable's static symbol table, with its address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkedSymbol<'data> {
    /// Index in the symbol table.
    pub index: SymbolIndex,
    pub name: &'data str,
    pub address: u64,
    pub size: u64,
    pub kind: SymbolKind,
    /// Defined in this file: neither undefined nor common. Section, file
    /// and absolute linker symbols are defined.
    pub defined: bool,
    pub global: bool,
    /// Its binding is weak: a link may give the name another definition.
    pub weak: bool,
    /// Index of the section that defines it.
    pub section: Option<SectionIndex>,
}

impl LinkedSymbol<'_> {
    /// The name demangled, without Rust's legacy hash.
    pub fn demangled(&self) -> String {
        demangle(self.name)
    }
}

/// A Rust (legacy or v0) name demangled without hashes; any other name as is.
pub fn demangle(name: &str) -> String {
    addr2line::demangle_auto(name.into(), None).into_owned()
}

/// One symbol-table entry whose name is kept as raw bytes, at its place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawSymbol<'data> {
    /// Index in its symbol table.
    pub index: SymbolIndex,
    /// The name's bytes; `None` when the name cannot be read.
    pub name: Option<&'data [u8]>,
    pub size: u64,
    pub kind: SymbolKind,
    pub global: bool,
    pub place: Place,
    /// The raw `st_value`: an offset in its section in an object, an
    /// address in an executable, the value of an absolute symbol, the
    /// alignment of a common one.
    pub value: u64,
    /// The raw `st_bind` of `st_info`.
    pub binding: u8,
    /// The raw `st_type` of `st_info`.
    pub symbol_type: u8,
}

/// One section header, as both kinds of file hold it: no address.
#[derive(Clone, Debug)]
pub struct Section<'data> {
    pub index: SectionIndex,
    pub name: &'data str,
    pub size: u64,
    /// `SHF_ALLOC`: occupies memory at run time.
    pub allocated: bool,
    /// `SHF_WRITE`.
    pub writable: bool,
    /// `SHF_EXECINSTR`.
    pub executable: bool,
    /// `SHF_TLS`.
    pub tls: bool,
    /// `SHF_STRINGS`: it holds texts that end in zero.
    pub strings: bool,
    /// `SHT_NOBITS`: no bytes in the file.
    pub nobits: bool,
    /// What the section header says it holds.
    pub kind: SectionKind,
    /// The raw `sh_flags`, whose bits the booleans above name in part.
    pub flags: u64,
    /// For a `SHT_REL` or `SHT_RELA` section, the section it relocates
    /// (`sh_info`).
    pub relocates: Option<SectionIndex>,
    /// `sh_link`, whose meaning is the section type's: for a relocation
    /// section, its symbol table.
    pub links: usize,
    /// `SHF_COMPRESSED`: the bytes are a compression header and data.
    pub compressed: bool,
    /// Where its bytes start in the file; zero for `NOBITS`.
    pub file_offset: u64,
    /// The section's bytes in the file; empty for `NOBITS`.
    pub data: &'data [u8],
}

/// One section header of an executable, with its address.
#[derive(Clone, Debug)]
pub struct LinkedSection<'data> {
    pub index: SectionIndex,
    pub name: &'data str,
    pub address: u64,
    pub size: u64,
    /// `sh_addralign`: the alignment the link gave the section's address;
    /// 0 and 1 mean none.
    pub align: u64,
    /// `SHF_ALLOC`: occupies memory at run time.
    pub allocated: bool,
    /// `SHF_WRITE`.
    pub writable: bool,
    /// `SHF_EXECINSTR`.
    pub executable: bool,
    /// `SHF_TLS`.
    pub tls: bool,
    /// `SHF_STRINGS`: it holds texts that end in zero.
    pub strings: bool,
    /// `SHT_NOBITS`: no bytes in the file.
    pub nobits: bool,
    /// What the section header says it holds.
    pub kind: SectionKind,
    /// The raw `sh_flags`, whose bits the booleans above name in part.
    pub flags: u64,
    /// For a `SHT_REL` or `SHT_RELA` section, the section it relocates
    /// (`sh_info`).
    pub relocates: Option<SectionIndex>,
    /// `sh_link`, whose meaning is the section type's: for a relocation
    /// section, its symbol table.
    pub links: usize,
    /// `SHF_COMPRESSED`: the bytes are a compression header and data.
    pub compressed: bool,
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
    /// The raw `sh_type` this kind is of.
    pub fn raw(self) -> u32 {
        use object::elf::*;
        match self {
            Self::Program => SHT_PROGBITS.0,
            Self::NoBits => SHT_NOBITS.0,
            Self::SymbolTable => SHT_SYMTAB.0,
            Self::DynamicSymbolTable => SHT_DYNSYM.0,
            Self::Rel => SHT_REL.0,
            Self::Rela => SHT_RELA.0,
            Self::Dynamic => SHT_DYNAMIC.0,
            Self::Other(raw) => raw,
        }
    }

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

impl LinkedSection<'_> {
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
    Symbol(SymbolIndex),
    /// The start of the section at this index.
    Section(SectionIndex),
    /// No symbol: the addend is the value.
    Absolute,
    /// A form this crate does not name.
    Other,
}

/// One relocation of a section, as both kinds of file hold it: the place
/// it patches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Relocation {
    /// The section it patches.
    pub section: SectionIndex,
    /// Its place in that section: `r_offset` in a relocatable object, less
    /// the section's address in a linked file.
    pub offset: u64,
    /// ELF `r_type`, whose meaning is the architecture's.
    pub r_type: u32,
    pub target: Target,
    pub addend: i64,
    /// The addend is the patched word's own contents (`SHT_REL`), not an
    /// explicit field (`SHT_RELA`).
    pub implicit_addend: bool,
}

/// One record of one relocation section: its index in that section's
/// table and the relocation it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    pub index: usize,
    pub relocation: Relocation,
}

/// One relocation an executable kept (`--emit-relocs`), at the address it
/// patches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkedRelocation {
    /// The section it patches.
    pub section: SectionIndex,
    /// `r_offset`: the address it patches.
    pub at: u64,
    /// ELF `r_type`, whose meaning is the architecture's.
    pub r_type: u32,
    pub target: Target,
    pub addend: i64,
    /// The addend is the patched word's own contents (`SHT_REL`), not an
    /// explicit field (`SHT_RELA`).
    pub implicit_addend: bool,
}

/// One parsed ELF file, read once: the reading both kinds hold.
struct Reading<'data> {
    file: object::File<'data>,
    capture_id: u64,
    /// `e_machine`, read from the header's bytes.
    machine: u16,
    /// `e_type`, read from the header's bytes.
    e_type: u16,
    /// The static symbol table's entry count, the null symbol included.
    symbol_count: usize,
}

/// What an ELF header says of the machine a file is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    /// `e_ident[EI_CLASS]`: 32 or 64.
    pub bits: u8,
    /// `e_ident[EI_DATA]`.
    pub little_endian: bool,
    /// `e_machine`.
    pub machine: u16,
}

/// Whether `bytes` are a static archive or an ELF file.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(b"!<arch>\n") || bytes.starts_with(b"\x7fELF")
}

/// One member of an [`Archive`] that is a relocatable object: its place in
/// the archive, its member name, its bytes and the object.
pub struct Member<'data> {
    pub index: usize,
    pub name: String,
    pub bytes: &'data [u8],
    pub object: Object<'data>,
}

/// One member of an [`Archive`] that is no relocatable object, by name,
/// with why.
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
    /// another format, with its bytes.
    NotElf(&'data [u8]),
    /// LLVM bitcode (raw or in its wrapper), with its bytes.
    Bitcode(&'data [u8]),
    /// A member of a thin archive, whose bytes live outside the archive.
    Thin,
    /// ELF magic, but the file does not parse; with its bytes.
    Malformed(Error, &'data [u8]),
    /// An ELF file of another kind than a relocatable object (`e_type`): an
    /// executable, a shared object; with its bytes.
    NotRelocatable(u16, &'data [u8]),
    /// The archive's member header or data cannot be read; no member after
    /// it is read.
    Unreadable(Error),
}

impl fmt::Display for Reason<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotElf(_) => f.write_str("not an ELF object"),
            Self::Bitcode(_) => f.write_str("LLVM bitcode"),
            Self::Thin => f.write_str("a thin archive's member, whose bytes live elsewhere"),
            Self::Malformed(error, _) => write!(f, "malformed ELF: {error}"),
            Self::NotRelocatable(e_type, _) => {
                write!(f, "an ELF file of type {e_type}, no relocatable object")
            }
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
        Self::Refused(not.to_string())
    }
}

/// Whether `bytes` are LLVM bitcode: its raw magic or its wrapper's.
pub fn is_bitcode(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BC\xc0\xde") || bytes.starts_with(&[0xde, 0xc0, 0x17, 0x0b])
}

/// What an input's bytes are, read once: an archive of objects, a
/// relocatable object, or a linked executable.
pub enum File<'data> {
    Archive(Archive<'data>),
    Object(Object<'data>),
    Executable(Executable<'data>),
}

impl<'data> File<'data> {
    /// Read `bytes`: a static or thin archive, or an ELF file of either
    /// kind. Another ELF (a shared object, a core file) is refused by its
    /// `e_type`, as is what is neither.
    pub fn read(bytes: &'data [u8]) -> Result<Self> {
        if bytes.starts_with(b"!<arch>\n") || bytes.starts_with(b"!<thin>\n") {
            return Archive::read(bytes).map(Self::Archive);
        }
        let reading = Reading::parse(bytes)?;
        match reading.file.kind() {
            object::ObjectKind::Relocatable => Ok(Self::Object(Object {
                contents: Contents::of(reading, Addressing::Offsets),
            })),
            object::ObjectKind::Executable => Executable::of(reading).map(Self::Executable),
            _ => Err(Error::OtherKind(reading.e_type)),
        }
    }
}

/// A static or thin archive.
pub struct Archive<'data> {
    bytes: &'data [u8],
}

impl<'data> Archive<'data> {
    /// Read `bytes` as an archive; one whose header cannot be read is
    /// refused.
    pub fn read(bytes: &'data [u8]) -> Result<Self> {
        ArchiveFile::parse(bytes).map_err(parse_error)?;
        Ok(Self { bytes })
    }

    /// Every member, in archive order, as a [`Member`] or as the
    /// [`NotObject`] that names why it is none. An unreadable member ends the
    /// archive.
    pub fn members(&self) -> Members<'data> {
        match ArchiveFile::parse(self.bytes) {
            Ok(archive) => Members(Walk::Archive {
                bytes: self.bytes,
                members: archive.members(),
                index: 0,
            }),
            Err(error) => Members(Walk::Unreadable(Some(parse_error(error)))),
        }
    }
}

/// The members of an [`Archive`], one at a time.
pub struct Members<'data>(Walk<'data>);

enum Walk<'data> {
    Archive {
        bytes: &'data [u8],
        members: object::read::archive::ArchiveMemberIterator<'data>,
        index: usize,
    },
    /// The archive did not parse again: its one item is the refusal.
    Unreadable(Option<Error>),
    /// After an unreadable member header: nothing after it can be found.
    Ended,
}

impl<'data> Iterator for Members<'data> {
    type Item = std::result::Result<Member<'data>, NotObject<'data>>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            Walk::Unreadable(error) => error.take().map(|error| {
                Err(NotObject {
                    index: 0,
                    member: String::new(),
                    reason: Reason::Unreadable(error),
                })
            }),
            Walk::Archive {
                bytes,
                members,
                index,
            } => {
                let at = *index;
                *index = at.saturating_add(1);
                let member = match members.next()? {
                    Ok(member) => member,
                    Err(error) => {
                        self.0 = Walk::Ended;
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
            Walk::Ended => None,
        }
    }
}

fn classify<'data>(
    index: usize,
    member: String,
    bytes: &'data [u8],
) -> std::result::Result<Member<'data>, NotObject<'data>> {
    let reason = if bytes.starts_with(b"\x7fELF") {
        match Reading::parse(bytes) {
            Ok(reading) if reading.file.kind() == object::ObjectKind::Relocatable => {
                return Ok(Member {
                    index,
                    name: member,
                    bytes,
                    object: Object {
                        contents: Contents::of(reading, Addressing::Offsets),
                    },
                });
            }
            Ok(reading) => Reason::NotRelocatable(reading.e_type, bytes),
            Err(error) => Reason::Malformed(error, bytes),
        }
    } else if is_bitcode(bytes) {
        Reason::Bitcode(bytes)
    } else {
        Reason::NotElf(bytes)
    };
    Err(NotObject {
        index,
        member,
        reason,
    })
}

impl<'data> Reading<'data> {
    /// Parse an ELF file.
    fn parse(bytes: &'data [u8]) -> Result<Self> {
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
        // `e_type` and `e_machine`: two bytes each at offsets 16 and 18 of
        // both classes' header, in the file's byte order.
        let half = |at: std::ops::Range<usize>| {
            bytes
                .get(at)
                .and_then(|field| <[u8; 2]>::try_from(field).ok())
                .map(|field| {
                    if file.is_little_endian() {
                        u16::from_le_bytes(field)
                    } else {
                        u16::from_be_bytes(field)
                    }
                })
                .ok_or_else(|| Error::new("an ELF header without its type and machine"))
        };
        let (e_type, machine) = (half(16..18)?, half(18..20)?);
        let symbol_count = match &file {
            object::File::Elf32(elf) => symbol_table(elf)?,
            object::File::Elf64(elf) => symbol_table(elf)?,
            _ => return Err(Error::new("not an ELF file")),
        };
        // Every section's name and bytes, and every loadable segment's
        // bytes, lie in the file: a header that places them past its end
        // breaks the file.
        for section in file.sections() {
            let index = section.index().0;
            section
                .name()
                .map_err(|_| Error::new(format!("section {index} has no readable name")))?;
            section.data().map_err(|_| {
                Error::new(format!(
                    "the bytes of section {index} lie past the end of the file"
                ))
            })?;
        }
        for segment in file.segments() {
            segment.data().map_err(|_| {
                Error::new(format!(
                    "the bytes of the segment at {:#x} lie past the end of the file",
                    segment.address()
                ))
            })?;
        }
        Ok(Self {
            file,
            capture_id,
            machine,
            e_type,
            symbol_count,
        })
    }

    fn header(&self) -> Header {
        Header {
            bits: if self.file.is_64() { 64 } else { 32 },
            little_endian: self.file.is_little_endian(),
            machine: self.machine,
        }
    }
}

/// How a file's numbers place its symbols and relocations: as offsets in
/// their sections (a relocatable object), or as addresses (an executable).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Addressing {
    Offsets,
    Addresses,
}

/// What both kinds of file hold: symbols at their places in sections,
/// sections, relocations at their places, the header. No address: an
/// executable's addresses are [`Executable`]'s.
pub struct Contents<'data> {
    reading: Reading<'data>,
    addressing: Addressing,
}

impl<'data> Contents<'data> {
    fn of(reading: Reading<'data>, addressing: Addressing) -> Self {
        Self {
            reading,
            addressing,
        }
    }

    /// The underlying `object` view, for this crate's DWARF reader only:
    /// no `object` type leaves the crate.
    pub(crate) fn object(&self) -> &object::File<'data> {
        &self.reading.file
    }

    /// The header's class, byte order and machine: the numbers a reader of
    /// one architecture compares with its own.
    pub fn header(&self) -> Header {
        self.reading.header()
    }

    /// The raw `e_flags` of the file header.
    pub fn header_flags(&self) -> u32 {
        match self.reading.file.flags() {
            object::FileFlags::Elf { e_flags, .. } => e_flags.0,
            _ => 0,
        }
    }

    /// Process-local identity of this immutable parsed capture. A newly
    /// parsed file, including identical bytes, requires fresh proof context.
    pub fn capture_id(&self) -> u64 {
        self.reading.capture_id
    }

    /// Whether the file has a static symbol table.
    pub fn has_symbol_table(&self) -> bool {
        self.reading.file.symbol_table().is_some()
    }

    fn placed(&self, entry: &object::Symbol<'data, '_>) -> Option<Symbol<'data>> {
        let name = entry.name().ok()?;
        Some(Symbol {
            index: SymbolIndex::new(entry.index().0),
            name,
            size: entry.size(),
            kind: symbol_kind(entry),
            global: entry.is_global(),
            place: place(self, entry),
        })
    }

    /// Every symbol of the static symbol table, in table order, at its
    /// place. Symbols whose name is unreadable are skipped.
    pub fn symbols(&self) -> impl Iterator<Item = Symbol<'data>> + '_ {
        self.reading
            .file
            .symbols()
            .filter_map(|entry| self.placed(&entry))
    }

    /// The symbol at `index` of the static symbol table.
    pub fn symbol_at(&self, index: SymbolIndex) -> Result<Symbol<'data>> {
        let entry = self
            .reading
            .file
            .symbol_by_index(object::SymbolIndex(index.get()))
            .map_err(parse_error)?;
        self.placed(&entry)
            .ok_or_else(|| Error::new(format!("symbol {index} has no readable name")))
    }

    /// The first defined symbol named `name`.
    pub fn symbol(&self, name: &str) -> Option<Symbol<'data>> {
        self.symbols().find(|s| s.defined() && s.name == name)
    }

    /// Every symbol of the dynamic symbol table, in table order. Symbols
    /// whose name is unreadable are skipped.
    pub fn dynamic_symbols(&self) -> impl Iterator<Item = Symbol<'data>> + '_ {
        self.reading
            .file
            .dynamic_symbols()
            .filter_map(|entry| self.placed(&entry))
    }

    /// Every entry of the static and then the dynamic symbol table, in table
    /// order, with its name as raw bytes: `None` when the name cannot be
    /// read. Unlike [`Contents::symbols`], no entry is skipped for its name,
    /// so a reader can select entries by section first and refuse an
    /// unreadable name only where it matters.
    pub fn raw_symbols(&self) -> impl Iterator<Item = RawSymbol<'data>> + '_ {
        self.raw_symbols_of(SymbolTable::Static)
            .chain(self.raw_symbols_of(SymbolTable::Dynamic))
    }

    /// Every entry of the symbol table `table`, in table order, its null
    /// entry excepted, as [`Contents::raw_symbols`] gives them.
    pub fn raw_symbols_of(
        &self,
        table: SymbolTable,
    ) -> impl Iterator<Item = RawSymbol<'data>> + '_ {
        let entries = match &self.reading.file {
            object::File::Elf32(elf) => raw_entries(self, elf, table),
            object::File::Elf64(elf) => raw_entries(self, elf, table),
            // `Reading::parse` read an ELF file of either class alone.
            _ => Vec::new(),
        };
        entries.into_iter()
    }

    /// The entry at `index` of the static symbol table, its name as raw
    /// bytes and never required to be readable.
    pub fn raw_symbol_at(&self, index: SymbolIndex) -> Result<RawSymbol<'data>> {
        self.raw_entry_at(SymbolTable::Static, index)
    }

    /// The section index of the static symbol table, when the file has one.
    pub fn symbol_table_section(&self) -> Option<SectionIndex> {
        self.sections()
            .find(|section| section.kind == SectionKind::SymbolTable)
            .map(|section| section.index)
    }

    /// The number of entries of the static symbol table, the null symbol
    /// at index 0 included; zero without one.
    pub fn symbol_count(&self) -> usize {
        self.reading.symbol_count
    }

    /// The section index of the dynamic symbol table, when the file has
    /// one.
    pub fn dynamic_symbol_table_section(&self) -> Option<SectionIndex> {
        self.sections()
            .find(|section| section.kind == SectionKind::DynamicSymbolTable)
            .map(|section| section.index)
    }

    /// The entry at `index` of the dynamic symbol table, its name as raw
    /// bytes and never required to be readable.
    pub fn raw_dynamic_symbol_at(&self, index: SymbolIndex) -> Result<RawSymbol<'data>> {
        self.raw_entry_at(SymbolTable::Dynamic, index)
    }

    fn raw_entry_at(&self, table: SymbolTable, index: SymbolIndex) -> Result<RawSymbol<'data>> {
        match &self.reading.file {
            object::File::Elf32(elf) => raw_entry_at(self, elf, table, index),
            object::File::Elf64(elf) => raw_entry_at(self, elf, table, index),
            _ => Err(Error::new("not an ELF file")),
        }
    }

    /// The records of the relocation section at `index`, in table order,
    /// each with its index there and at its place in the section it
    /// patches. A section of another type, and a linked file's record
    /// below the section it patches, are refused.
    pub fn relocation_records(&self, index: SectionIndex) -> Result<Vec<Record>> {
        let patched = self
            .linked_section(index)?
            .relocates
            .ok_or_else(|| Error::new(format!("section {index} is not a relocation section")))?;
        let base = match self.addressing {
            Addressing::Offsets => 0,
            Addressing::Addresses => self.linked_section(patched)?.address,
        };
        let raw = match &self.reading.file {
            object::File::Elf32(elf) => raw_records(elf, index)?,
            object::File::Elf64(elf) => raw_records(elf, index)?,
            _ => return Err(Error::new("not an ELF file")),
        };
        raw.into_iter()
            .enumerate()
            .map(|(record, raw)| {
                let offset = raw.at.checked_sub(base).ok_or_else(|| {
                    Error::new(format!(
                        "a relocation at {:#x} lies below its section {patched} at {base:#x}",
                        raw.at
                    ))
                })?;
                Ok(Record {
                    index: record,
                    relocation: Relocation {
                        section: patched,
                        offset,
                        r_type: raw.r_type,
                        target: match raw.symbol {
                            0 => Target::Absolute,
                            symbol => Target::Symbol(SymbolIndex::new(symbol as usize)),
                        },
                        addend: raw.addend,
                        implicit_addend: raw.implicit_addend,
                    },
                })
            })
            .collect()
    }

    /// Every section header, in table order.
    pub fn sections(&self) -> impl Iterator<Item = Section<'data>> + '_ {
        self.reading
            .file
            .sections()
            .map(|s| unplaced(section(&self.reading.file, &s)))
    }

    /// The section at `index`.
    pub fn section(&self, index: SectionIndex) -> Result<Section<'data>> {
        self.linked_section(index).map(unplaced)
    }

    /// The first section named `name`.
    pub fn section_by_name(&self, name: &str) -> Option<Section<'data>> {
        self.reading
            .file
            .section_by_name(name)
            .map(|s| unplaced(section(&self.reading.file, &s)))
    }

    fn linked_section(&self, index: SectionIndex) -> Result<LinkedSection<'data>> {
        Ok(section(
            &self.reading.file,
            &self
                .reading
                .file
                .section_by_index(object::SectionIndex(index.get()))
                .map_err(parse_error)?,
        ))
    }

    fn linked_relocations(
        &self,
        index: SectionIndex,
    ) -> Result<impl Iterator<Item = LinkedRelocation> + '_> {
        let header = self
            .reading
            .file
            .section_by_index(object::SectionIndex(index.get()))
            .map_err(parse_error)?;
        Ok(header
            .relocations()
            .filter_map(move |(at, r)| relocation(index, at, &r)))
    }

    /// The relocations of the section at `index`, in file order, each at
    /// its place in the section it patches. A linked file's relocation
    /// below its section is refused.
    pub fn relocations(&self, index: SectionIndex) -> Result<Vec<Relocation>> {
        let base = match self.addressing {
            Addressing::Offsets => 0,
            Addressing::Addresses => self.linked_section(index)?.address,
        };
        self.linked_relocations(index)?
            .map(|r| {
                let offset = r.at.checked_sub(base).ok_or_else(|| {
                    Error::new(format!(
                        "a relocation at {:#x} lies below its section {index} at {base:#x}",
                        r.at
                    ))
                })?;
                Ok(Relocation {
                    section: r.section,
                    offset,
                    r_type: r.r_type,
                    target: r.target,
                    addend: r.addend,
                    implicit_addend: r.implicit_addend,
                })
            })
            .collect()
    }
}

/// `section` without its address.
fn unplaced(section: LinkedSection<'_>) -> Section<'_> {
    Section {
        index: section.index,
        name: section.name,
        size: section.size,
        allocated: section.allocated,
        writable: section.writable,
        executable: section.executable,
        tls: section.tls,
        strings: section.strings,
        nobits: section.nobits,
        kind: section.kind,
        flags: section.flags,
        relocates: section.relocates,
        links: section.links,
        compressed: section.compressed,
        file_offset: section.file_offset,
        data: section.data,
    }
}

/// A relocatable object: sections without addresses, relocations to apply.
pub struct Object<'data> {
    contents: Contents<'data>,
}

impl<'data> Object<'data> {
    /// Read `bytes` as a relocatable object; another kind is refused by its
    /// `e_type`.
    pub fn read(bytes: &'data [u8]) -> Result<Self> {
        let reading = Reading::parse(bytes)?;
        if reading.file.kind() != object::ObjectKind::Relocatable {
            return Err(Error::new(format!(
                "an ELF file of type {}, no relocatable object",
                reading.e_type
            )));
        }
        Ok(Self {
            contents: Contents::of(reading, Addressing::Offsets),
        })
    }

    pub fn contents(&self) -> &Contents<'data> {
        &self.contents
    }
}

/// A linked executable: segments, a memory layout, an entry, and the
/// addresses of its symbols, sections and kept relocations.
pub struct Executable<'data> {
    contents: Contents<'data>,
}

impl<'data> Executable<'data> {
    /// Read `bytes` as a static executable, of any machine (its reader
    /// refuses another by [`Contents::header`]); another kind is refused by
    /// its `e_type`, and so is a file with a defined symbol below its
    /// section, which has no place there.
    pub fn read(bytes: &'data [u8]) -> Result<Self> {
        let reading = Reading::parse(bytes)?;
        if reading.file.kind() != object::ObjectKind::Executable {
            return Err(Error::new(format!(
                "an ELF file of type {}, no static executable",
                reading.e_type
            )));
        }
        Self::of(reading)
    }

    fn of(reading: Reading<'data>) -> Result<Self> {
        let contents = Contents::of(reading, Addressing::Addresses);
        Ok(Self { contents })
    }

    pub fn contents(&self) -> &Contents<'data> {
        &self.contents
    }

    /// The header's class, byte order and machine.
    pub fn header(&self) -> Header {
        self.contents.header()
    }

    /// The header's entry point (`e_entry`).
    pub fn entry(&self) -> u64 {
        self.contents.reading.file.entry()
    }

    /// Every symbol of the static symbol table, in table order, with its
    /// address. Symbols whose name is unreadable are skipped.
    pub fn symbols(&self) -> impl Iterator<Item = LinkedSymbol<'data>> + '_ {
        self.contents.reading.file.symbols().filter_map(symbol)
    }

    /// The symbol at `index` of the static symbol table.
    pub fn symbol_at(&self, index: SymbolIndex) -> Result<LinkedSymbol<'data>> {
        let entry = self
            .contents
            .reading
            .file
            .symbol_by_index(object::SymbolIndex(index.get()))
            .map_err(parse_error)?;
        symbol(entry).ok_or_else(|| Error::new(format!("symbol {index} has no readable name")))
    }

    /// The first defined symbol named `name`.
    pub fn symbol(&self, name: &str) -> Option<LinkedSymbol<'data>> {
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
        match &self.contents.reading.file {
            object::File::Elf32(file) => headers(file),
            object::File::Elf64(file) => headers(file),
            _ => Vec::new(),
        }
    }

    /// Every loadable segment, in program-header order.
    pub fn segments(&self) -> impl Iterator<Item = Segment<'data>> + '_ {
        self.contents
            .reading
            .file
            .segments()
            .map(|segment| Segment {
                address: segment.address(),
                size: segment.size(),
                executable: matches!(
                    segment.flags(),
                    object::SegmentFlags::Elf { p_flags, .. } if p_flags.contains(object::elf::PF_X)
                ),
                // The reading refused a segment whose bytes lie past the
                // end of the file.
                data: segment.data().unwrap_or_default(),
            })
    }

    /// Every section header, in table order, with its address.
    pub fn sections(&self) -> impl Iterator<Item = LinkedSection<'data>> + '_ {
        self.contents
            .reading
            .file
            .sections()
            .map(|s| section(&self.contents.reading.file, &s))
    }

    /// The section at `index`, with its address.
    pub fn section(&self, index: SectionIndex) -> Result<LinkedSection<'data>> {
        self.contents.linked_section(index)
    }

    /// The first section named `name`, with its address.
    pub fn section_by_name(&self, name: &str) -> Option<LinkedSection<'data>> {
        self.contents
            .reading
            .file
            .section_by_name(name)
            .map(|s| section(&self.contents.reading.file, &s))
    }

    /// The relocations the link kept of the section at `index`, in file
    /// order, each at the address it patches.
    pub fn relocations(
        &self,
        index: SectionIndex,
    ) -> Result<impl Iterator<Item = LinkedRelocation> + '_> {
        self.contents.linked_relocations(index)
    }

    /// The address a kept relocation's symbol, section or absolute target
    /// plus its addend designates.
    pub fn target_address(&self, relocation: &LinkedRelocation) -> Result<u64> {
        let base = match relocation.target {
            Target::Symbol(index) => self.symbol_at(index)?.address,
            Target::Section(index) => self.section(index)?.address,
            Target::Absolute => 0,
            Target::Other => return Err(Error::new("relocation without a target")),
        };
        Ok(base.wrapping_add_signed(relocation.addend))
    }
}

/// The place of `entry` in `contents`: its value, in a linked file less
/// its section's address; in a linked file, a thread-local symbol's offset
/// in its block, or a value below its section kept as it is.
fn place<'data>(contents: &Contents<'_>, entry: &impl object::ObjectSymbol<'data>) -> Place {
    if entry.is_undefined() {
        return Place::Undefined;
    }
    if entry.is_common() {
        return Place::Common;
    }
    let Some(section) = entry.section_index() else {
        return Place::Absolute;
    };
    let (section, value) = (SectionIndex::new(section.0), entry.address());
    match contents.addressing {
        Addressing::Offsets => Place::InSection {
            section,
            offset: value,
        },
        Addressing::Addresses if symbol_kind(entry) == SymbolKind::Tls => Place::ThreadLocal {
            section,
            offset: value,
        },
        Addressing::Addresses => {
            let base = contents
                .reading
                .file
                .section_by_index(object::SectionIndex(section.get()))
                .ok()
                .map_or(0, |header| object::ObjectSection::address(&header));
            match value.checked_sub(base) {
                Some(offset) => Place::InSection { section, offset },
                None => Place::Outside { section, value },
            }
        }
    }
}

/// One of a file's two symbol tables.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SymbolTable {
    /// `SHT_SYMTAB`.
    Static,
    /// `SHT_DYNSYM`.
    Dynamic,
}

/// `entry` as it is held, with `value`, its raw `st_value` read with it:
/// `object` gives a common symbol's value as 0, where it is its alignment.
fn raw_of<'data>(
    contents: &Contents<'data>,
    entry: &impl object::ObjectSymbol<'data>,
    value: u64,
) -> RawSymbol<'data> {
    RawSymbol {
        index: SymbolIndex::new(entry.index().0),
        name: entry.name_bytes().ok(),
        size: entry.size(),
        kind: symbol_kind(entry),
        global: entry.is_global(),
        place: place(contents, entry),
        value,
        binding: match entry.flags() {
            object::SymbolFlags::Elf { st_info, .. } => st_info.st_bind().0,
            _ => 0,
        },
        symbol_type: match entry.flags() {
            object::SymbolFlags::Elf { st_info, .. } => st_info.st_type().0,
            _ => 0,
        },
    }
}

/// Every entry of `file`'s symbol table `table`, its null entry excepted.
fn raw_entries<'data, Elf, R>(
    contents: &Contents<'data>,
    file: &object::read::elf::ElfFile<'data, Elf, R>,
    table: SymbolTable,
) -> Vec<RawSymbol<'data>>
where
    Elf: object::read::elf::FileHeader,
    R: object::ReadRef<'data>,
{
    use object::read::elf::Sym;
    let endian = file.endian();
    let entries = match table {
        SymbolTable::Static => file.symbols(),
        SymbolTable::Dynamic => file.dynamic_symbols(),
    };
    entries
        .map(|entry| raw_of(contents, &entry, entry.elf_symbol().st_value(endian).into()))
        .collect()
}

/// The entry at `index` of `table` in `file`.
fn raw_entry_at<'data, Elf, R>(
    contents: &Contents<'data>,
    file: &object::read::elf::ElfFile<'data, Elf, R>,
    table: SymbolTable,
    index: SymbolIndex,
) -> Result<RawSymbol<'data>>
where
    Elf: object::read::elf::FileHeader,
    R: object::ReadRef<'data>,
{
    use object::read::elf::Sym;
    use object::{Object as _, ObjectSymbolTable as _};
    let index = object::SymbolIndex(index.get());
    let entry = match table {
        SymbolTable::Static => file.symbol_by_index(index),
        SymbolTable::Dynamic => file
            .dynamic_symbol_table()
            .ok_or_else(|| Error::new("no dynamic symbol table"))?
            .symbol_by_index(index),
    }
    .map_err(parse_error)?;
    let value = entry.elf_symbol().st_value(file.endian()).into();
    Ok(raw_of(contents, &entry, value))
}

fn symbol_kind<'data>(entry: &impl object::ObjectSymbol<'data>) -> SymbolKind {
    match entry.flags() {
        object::SymbolFlags::Elf { st_info, .. } => SymbolKind::of_type(st_info.st_type().0),
        _ => SymbolKind::Unknown,
    }
}

fn symbol<'data>(entry: object::Symbol<'data, '_>) -> Option<LinkedSymbol<'data>> {
    let name = entry.name().ok()?;
    Some(LinkedSymbol {
        index: SymbolIndex::new(entry.index().0),
        name,
        address: entry.address(),
        size: entry.size(),
        kind: symbol_kind(&entry),
        defined: !entry.is_undefined() && !entry.is_common(),
        global: entry.is_global(),
        weak: entry.is_weak(),
        section: entry
            .section_index()
            .map(|index| SectionIndex::new(index.0)),
    })
}

fn section<'data>(
    file: &object::File<'data>,
    header: &object::Section<'data, '_>,
) -> LinkedSection<'data> {
    let flags = classify::SectionFlags(match header.flags() {
        object::SectionFlags::Elf { sh_flags, .. } => sh_flags.0,
        _ => 0,
    });
    // Only `SHT_NOBITS` (and the null section) occupy no file bytes.
    let file_range = header.file_range();
    let nobits = file_range.is_none();
    let (sh_type, sh_link, sh_info) = elf_section_header(file, SectionIndex::new(header.index().0));
    let kind = SectionKind::of(sh_type);
    LinkedSection {
        index: SectionIndex::new(header.index().0),
        // The reading refused a section without a readable name.
        name: header.name().unwrap_or_default(),
        address: header.address(),
        size: header.size(),
        align: header.align(),
        allocated: flags.allocated(),
        writable: flags.writable(),
        executable: flags.executable(),
        tls: flags.tls(),
        strings: flags.strings(),
        nobits,
        kind,
        flags: flags.0,
        relocates: matches!(kind, SectionKind::Rel | SectionKind::Rela)
            .then_some(SectionIndex::new(sh_info as usize)),
        links: sh_link as usize,
        compressed: flags.compressed(),
        file_offset: file_range.map_or(0, |(offset, _)| offset),
        data: if nobits {
            &[]
        } else {
            // The reading refused a section whose bytes lie past the end
            // of the file.
            header.data().unwrap_or_default()
        },
    }
}

/// The `sh_type`, `sh_link` and `sh_info` of the section at `index` of
/// `file`.
fn elf_section_header(file: &object::File<'_>, index: SectionIndex) -> (u32, u32, u32) {
    use object::read::elf::SectionHeader;
    let index = object::SectionIndex(index.get());
    match file {
        object::File::Elf32(elf) => {
            elf.elf_section_table()
                .section(index)
                .map_or((0, 0, 0), |header| {
                    (
                        header.sh_type(elf.endian()).0,
                        header.sh_link(elf.endian()),
                        header.sh_info(elf.endian()),
                    )
                })
        }
        object::File::Elf64(elf) => {
            elf.elf_section_table()
                .section(index)
                .map_or((0, 0, 0), |header| {
                    (
                        header.sh_type(elf.endian()).0,
                        header.sh_link(elf.endian()),
                        header.sh_info(elf.endian()),
                    )
                })
        }
        _ => (0, 0, 0),
    }
}

/// The static symbol table's entry count. Its entry 0, when it has one,
/// is the null symbol, all of whose fields are zero (ELF gABI, "Symbol
/// Table", index 0); another is refused, and so is a symbol of either
/// table whose section index names no section of the file, and a symbol or
/// relocation table whose entry size is not its type's.
fn symbol_table<'data, Elf, R>(file: &object::read::elf::ElfFile<'data, Elf, R>) -> Result<usize>
where
    Elf: object::read::elf::FileHeader,
    R: object::ReadRef<'data>,
{
    use object::read::elf::Sym;
    let endian = file.endian();
    let symbols = file.elf_symbol_table().symbols();
    if let Some(zero) = symbols.first()
        && (zero.st_name(endian) != 0
            || zero.st_value(endian).into() != 0
            || zero.st_size(endian).into() != 0
            || zero.st_info().0 != 0
            || zero.st_other().0 != 0
            || zero.st_shndx(endian).0 != 0)
    {
        return Err(Error::new(
            "the symbol table's entry 0 is not the null symbol",
        ));
    }
    // A table's entries are of its type's size, and fill it (ELF gABI,
    // "Sections", `sh_entsize`).
    {
        use object::read::elf::SectionHeader;
        for (index, header) in file.elf_section_table().enumerate() {
            let entry = match header.sh_type(endian) {
                object::elf::SHT_SYMTAB | object::elf::SHT_DYNSYM => size_of::<Elf::Sym>(),
                object::elf::SHT_REL => size_of::<Elf::Rel>(),
                object::elf::SHT_RELA => size_of::<Elf::Rela>(),
                _ => continue,
            } as u64;
            let (stride, size) = (
                header.sh_entsize(endian).into(),
                header.sh_size(endian).into(),
            );
            if stride != entry || !size.is_multiple_of(entry) {
                return Err(Error::new(format!(
                    "section {} holds entries of {stride} bytes in {size}, not of {entry}",
                    index.0
                )));
            }
        }
    }
    // A symbol defined in a section names one of the file's sections.
    let sections = file.elf_section_table().len();
    for entry in file.symbols().chain(file.dynamic_symbols()) {
        if let Some(section) = object::ObjectSymbol::section_index(&entry)
            && section.0 >= sections
        {
            return Err(Error::new(format!(
                "symbol {} names section {}, which the file does not have",
                object::ObjectSymbol::index(&entry).0,
                section.0
            )));
        }
    }
    Ok(symbols.len())
}

/// One record of a relocation section, its fields as the file holds them.
struct RawRecord {
    /// `r_offset`.
    at: u64,
    r_type: u32,
    /// `r_sym`: an index in the section's symbol table, 0 for none.
    symbol: u32,
    addend: i64,
    implicit_addend: bool,
}

/// The records of the `SHT_REL` or `SHT_RELA` section at `index`.
fn raw_records<'data, Elf, R>(
    file: &object::read::elf::ElfFile<'data, Elf, R>,
    index: SectionIndex,
) -> Result<Vec<RawRecord>>
where
    Elf: object::read::elf::FileHeader,
    R: object::ReadRef<'data>,
{
    use object::read::elf::{Rel, Rela, SectionHeader};
    let endian = file.endian();
    let header = file
        .elf_section_table()
        .section(object::SectionIndex(index.get()))
        .map_err(parse_error)?;
    if let Some((records, _)) = header.rel(endian, file.data()).map_err(parse_error)? {
        return Ok(records
            .iter()
            .map(|r| RawRecord {
                at: r.r_offset(endian).into(),
                r_type: r.r_type(endian).0,
                symbol: r.r_sym(endian),
                addend: 0,
                implicit_addend: true,
            })
            .collect());
    }
    if let Some((records, _)) = header.rela(endian, file.data()).map_err(parse_error)? {
        let mips64el = file.elf_header().is_mips64el(endian);
        return Ok(records
            .iter()
            .map(|r| RawRecord {
                at: r.r_offset(endian).into(),
                r_type: r.r_type(endian, mips64el).0,
                symbol: r.r_sym(endian, mips64el),
                addend: r.r_addend(endian).into(),
                implicit_addend: false,
            })
            .collect());
    }
    Err(Error::new(format!(
        "section {index} is not a relocation section"
    )))
}

fn relocation(section: SectionIndex, at: u64, r: &object::Relocation) -> Option<LinkedRelocation> {
    let RelocationFlags::Elf { r_type } = r.flags() else {
        return None;
    };
    Some(LinkedRelocation {
        section,
        at,
        r_type: r_type.0,
        target: match r.target() {
            RelocationTarget::Symbol(index) => Target::Symbol(SymbolIndex::new(index.0)),
            RelocationTarget::Section(index) => Target::Section(SectionIndex::new(index.0)),
            RelocationTarget::Absolute => Target::Absolute,
            _ => Target::Other,
        },
        addend: r.addend(),
        implicit_addend: r.has_implicit_addend(),
    })
}

#[cfg(test)]
mod tests;
