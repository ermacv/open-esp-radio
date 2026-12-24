//! The functions of an RV32 file: an executable's code symbols with every
//! name at their address (`$x`, `$d` and `.L` are no functions), and the
//! functions of either kind with their bytes and the relocations inside
//! them, at their places in their sections. Addresses and sizes are
//! RV32's, 32 bits.

use oer_analysis_elf::{
    Contents, Error, Executable, LinkedSection, LinkedSymbol, Place, Relocation, Result, Symbol,
    SymbolKind, Target,
};
use oer_portable_values_address_space::{Address, Image, Offset, Section};
use std::collections::{BTreeMap, BTreeSet};

/// A code symbol with every other name at its address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    pub address: Address<Image>,
    pub size: Offset,
    /// Every symbol name at `address`, raw and sorted.
    pub names: Vec<String>,
    /// Index of the section that holds it.
    pub section: oer_analysis_elf::SectionIndex,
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
    pub offset: Offset,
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
    pub symbol: oer_analysis_elf::SymbolIndex,
    pub name: &'data str,
    pub bytes: &'data [u8],
    pub sites: Vec<Site>,
}

/// A defined, sized data object of a relocatable object (or of an ELF image) with its
/// bytes and the relocations inside them, by offset.
#[derive(Clone, Debug)]
pub struct Object<'data> {
    /// Archive member, or empty for a standalone file.
    pub member: String,
    pub name: &'data str,
    pub size: Offset,
    /// Its bytes; none of an object whose section the file gives no bytes, which starts
    /// as zeros.
    pub bytes: &'data [u8],
    pub sites: Vec<Site>,
}

/// The defined code symbols of an executable as functions, ascending by
/// address: its function symbols, and its global untyped symbols in an
/// executable section outside every sized function, such as assembly
/// entries and a linked image's `__call_*` trampolines. Symbols at one address
/// are one function with all their names. A symbol without a size
/// extends to the next code symbol of its section, or to the section's
/// end. Mapping symbols (`$x`, `$d`) and local labels (`.L`) are not
/// functions.
pub fn functions(file: &Executable<'_>) -> Result<Vec<Function>> {
    let sections: BTreeMap<oer_analysis_elf::SectionIndex, LinkedSection<'_>> = file
        .sections()
        .map(|section| (section.index, section))
        .collect();
    let executable = |s: &LinkedSymbol<'_>| {
        s.section
            .and_then(|index| sections.get(&index))
            .is_some_and(|section| section.executable)
    };
    let sized = file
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
    let mut by_address: BTreeMap<
        Address<Image>,
        (Offset, Vec<String>, oer_analysis_elf::SectionIndex),
    > = BTreeMap::new();
    for s in file.symbols() {
        let untyped_entry = s.kind == SymbolKind::Unknown
            && s.global
            && executable(&s)
            && !sized
                .iter()
                .any(|&(start, end)| s.address > start && s.address < end);
        if !s.defined || !(s.kind == SymbolKind::Text || untyped_entry) {
            continue;
        }
        if s.name.is_empty()
            || crate::mapping::is_mapping_symbol(s.name.as_bytes())
            || s.name.starts_with(".L")
        {
            continue;
        }
        let Some(section) = s.section else { continue };
        let address = Address::of_field("symbol value", s.address)
            .map_err(|wider| Error::new(wider.to_string()))?;
        let size = Offset::of_field("symbol size", s.size)
            .map_err(|_| Error::new("symbol size beyond RV32"))?;
        let entry = by_address
            .entry(address)
            .or_insert((Offset::new(0), Vec::new(), section));
        entry.0 = entry.0.max(size);
        entry.1.push(s.name.to_owned());
    }
    let mut functions = Vec::with_capacity(by_address.len());
    let mut by_address = by_address.into_iter().peekable();
    while let Some((address, (size, mut names, section))) = by_address.next() {
        names.sort();
        names.dedup();
        let size = if size != Offset::new(0) {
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
                .map_or(end, |&(next, _)| u64::from(next.get()).min(end));
            Offset::of_field(
                "function extent",
                next.saturating_sub(u64::from(address.get())),
            )
            .map_err(|_| Error::new("function extent beyond RV32"))?
        };
        if size == Offset::new(0) {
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
pub fn code<'data>(file: &Contents<'data>, member: &str) -> Result<Vec<Code<'data>>> {
    sized_functions(file, member, |s| !s.name.is_empty())
}

/// The families of the compiler's data sections, `family.object` each.
const FAMILIES: [&str; 6] = [".rodata", ".srodata", ".data", ".sdata", ".bss", ".sbss"];

/// Every data object, with its bytes and the relocations inside it, as [`code`] reads a
/// function's: each defined, sized, named data symbol (a local label, `.L`, is none), and
/// each data section that holds no such symbol, whole. A compiler gives every object a
/// section of its name, and an archive stripped of its file statics keeps a static table
/// by that section alone: `.rodata.table.5` is the object `table.5`. A section of
/// another family is the object of its whole name. Sections of merged
/// strings are left out: they are the texts of a file and no object.
pub fn objects<'data>(file: &Contents<'data>, member: &str) -> Result<Vec<Object<'data>>> {
    let named = |s: &Symbol<'data>| {
        s.kind == SymbolKind::Data && s.size > 0 && !s.name.is_empty() && !s.name.starts_with(".L")
    };
    let object = |code: Code<'data>, size: u64| {
        Ok(Object {
            member: code.member,
            name: code.name,
            size: Offset::of_field("symbol size", size)
                .map_err(|wider| Error::new(wider.to_string()))?,
            bytes: code.bytes,
            sites: code.sites,
        })
    };
    let mut out = sized(file, member, named)?
        .into_iter()
        .map(|(code, size)| object(code, size))
        .collect::<Result<Vec<_>>>()?;
    let held: BTreeSet<oer_analysis_elf::SectionIndex> = file
        .symbols()
        .filter(|s| named(s))
        .filter_map(|s| s.section())
        .collect();
    let reader = Reader::of(file, member)?;
    for section in file.sections() {
        let data = section.allocated && !section.executable && !section.strings;
        if !data || section.size == 0 || held.contains(&section.index) {
            continue;
        }
        let name = FAMILIES
            .iter()
            .find_map(|family| section.name.strip_prefix(family)?.strip_prefix('.'))
            .unwrap_or(section.name);
        let (bytes, sites) = reader.extent(name, section.index, 0, section.size)?;
        out.push(object(
            Code {
                member: member.to_owned(),
                symbol: oer_analysis_elf::SymbolIndex::new(0),
                name,
                bytes,
                sites,
            },
            section.size,
        )?);
    }
    Ok(out)
}

/// Every defined, sized function symbol as [`code`] reads it,
/// unnamed ones included.
pub fn every_code<'data>(file: &Contents<'data>, member: &str) -> Result<Vec<Code<'data>>> {
    sized_functions(file, member, |_| true)
}

/// The defined, sized function symbols `keep` admits, with their bytes
/// and relocations.
fn sized_functions<'data>(
    file: &Contents<'data>,
    member: &str,
    keep: impl Fn(&Symbol<'data>) -> bool,
) -> Result<Vec<Code<'data>>> {
    let functions = sized(file, member, |s| s.kind == SymbolKind::Text && keep(s))?;
    functions
        .into_iter()
        .map(|(code, _)| {
            if code.bytes.is_empty() {
                return Err(Error::new(format!(
                    "{member}: {} exceeds its section",
                    code.name
                )));
            }
            Ok(code)
        })
        .collect()
}

/// The defined, sized symbols `keep` admits, each with its bytes, its relocations and
/// its size: no bytes where the file gives its section none.
fn sized<'data>(
    file: &Contents<'data>,
    member: &str,
    keep: impl Fn(&Symbol<'data>) -> bool,
) -> Result<Vec<(Code<'data>, u64)>> {
    let reader = Reader::of(file, member)?;
    let mut out = Vec::new();
    for s in file.symbols() {
        if s.size == 0 || !keep(&s) {
            continue;
        }
        let (index, offset) = match s.place {
            Place::InSection { section, offset } => (section, offset),
            // A sized symbol whose value is no address in its section has no
            // bytes to take.
            Place::Outside { value, .. } => {
                let what = match s.kind {
                    SymbolKind::Text => "function",
                    _ => "object",
                };
                return Err(Error::new(format!(
                    "{what} {} at {value:#x} lies below its section",
                    s.name
                )));
            }
            Place::ThreadLocal { .. } | Place::Absolute | Place::Common | Place::Undefined => {
                continue;
            }
        };
        let (bytes, sites) = reader.extent(s.name, index, offset, s.size)?;
        let code = Code {
            member: member.to_owned(),
            symbol: s.index,
            name: s.name,
            bytes,
            sites,
        };
        out.push((code, s.size));
    }
    Ok(out)
}

/// A file's sections with their relocations, read by extents.
struct Reader<'f, 'data> {
    file: &'f Contents<'data>,
    /// Archive member, or empty for a standalone file.
    member: &'f str,
    relocations: BTreeMap<oer_analysis_elf::SectionIndex, Vec<Relocation>>,
}

impl<'f, 'data> Reader<'f, 'data> {
    fn of(file: &'f Contents<'data>, member: &'f str) -> Result<Self> {
        let mut relocations = BTreeMap::new();
        for s in file.sections() {
            relocations.insert(s.index, file.relocations(s.index)?);
        }
        Ok(Self {
            file,
            member,
            relocations,
        })
    }

    /// The `size` bytes of `name` at `offset` of section `index`, and the relocations
    /// inside them; no bytes where the file gives the section none.
    fn extent(
        &self,
        name: &str,
        index: oer_analysis_elf::SectionIndex,
        offset: u64,
        size: u64,
    ) -> Result<(&'data [u8], Vec<Site>)> {
        let Self {
            file,
            member,
            relocations,
        } = self;
        let header = file.section(index)?;
        let start = usize::try_from(offset).map_err(|_| Error::new("function offset overflow"))?;
        // The function's start in its section's space: every relocation
        // below is of the same section, so their positions compare.
        let function_start = Address::<Section>::of_field("symbol value", offset)
            .map_err(|wider| Error::new(wider.to_string()))?;
        let end = start
            .checked_add(usize::try_from(size).map_err(|_| Error::new("size overflow"))?)
            .ok_or_else(|| Error::new("function extent overflow"))?;
        let bytes = if header.nobits {
            // The section starts as zeros, which the file does not hold.
            Some(header.data)
        } else {
            header.data.get(start..end)
        };
        let Some(bytes) = bytes else {
            return Err(Error::new(format!(
                "{member}: {} exceeds its section",
                name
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
                    name, r.offset
                ))
            })
        };
        let mut sites = Vec::new();
        for r in relocations.get(&index).into_iter().flatten() {
            // The relocation's place in the function, if it is inside it.
            let Some(offset) = Address::<Section>::of_field("relocation offset", r.offset)
                .ok()
                .filter(|at| usize::try_from(at.get()).is_ok_and(|at| at < end))
                .and_then(|at| at.checked_sub(function_start))
            else {
                continue;
            };
            let reference = match r.target {
                Target::Symbol(target) => {
                    let target: Symbol<'_> = file.symbol_at(target)?;
                    let own = match target.place {
                        Place::InSection { section, offset }
                            if section == index
                                && (target.kind == SymbolKind::Section || !target.global) =>
                        {
                            Some(offset)
                        }
                        Place::InSection { .. }
                        | Place::ThreadLocal { .. }
                        | Place::Outside { .. }
                        | Place::Absolute
                        | Place::Common
                        | Place::Undefined => None,
                    };
                    if let Some(offset) = own {
                        local(r, i64::try_from(offset).ok())?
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
        Ok((bytes, sites))
    }
}

#[cfg(test)]
mod tests;
