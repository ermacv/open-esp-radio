//! The set each input's code is read by, and what of its code lies outside
//! it: for each file (each archive member), the architecture it declares,
//! the names it declares that the decoder does not decode, and each
//! encoding of its functions that the set it is read by does not hold. A
//! file that declares no set and is given none is counted instead: its
//! code read by the base alone, each encoding of another extension
//! counted, and the input's census names the smallest set that reads them.

use crate::in_process::Executable;
use crate::sets::Undeclared;
use oer_tools_analysis_elf::{Contents, File, Place, SymbolKind};
use oer_tools_analysis_riscv_decode::{
    Extension, Extensions, FileSet, IsaString, NotDecoded, Undecoded, decode,
};
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::attributes::{Architecture, architecture};
use serde::Serialize;
use std::collections::BTreeMap;

/// One input's files.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InputSets {
    /// The input's position among those given.
    pub input: u64,
    pub files: Vec<FileSets>,
    /// The census of its files that declare no set and are given none;
    /// none where it has no such file.
    pub census: Option<Census>,
}

/// What the code of an input's undeclared files needs, read by the base
/// set alone.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Census {
    /// The smallest set that reads every counted encoding, as `--isa` and
    /// a pin's record write it.
    pub smallest: String,
    /// The names of the set the input is given that the smallest set does
    /// not hold: none needs them. None where it is given none, or none wider.
    pub unneeded: Vec<String>,
    /// Each extension an encoding needs, in the decoder's order.
    pub extensions: Vec<Need>,
    /// Each encoding no extension the decoder decodes defines.
    pub undefined: Vec<Site>,
}

/// One extension the counted code needs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Need {
    /// Its name, as an ISA string writes it.
    pub extension: String,
    /// The encodings that need it.
    pub encodings: u64,
    /// The first of them, at most [`FIRST_SITES`], in the order read.
    pub first: Vec<Site>,
}

/// Where one counted encoding lies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Site {
    /// The archive member; none for an input that is one file.
    pub member: Option<String>,
    pub function: String,
    /// Its place: the offset in its section in an object, the address in
    /// an executable.
    pub address: u64,
    /// The encoding, of `length` bytes, little-endian.
    pub encoding: u32,
    pub length: u8,
}

/// The sites a need lists.
pub const FIRST_SITES: usize = 3;

/// One file: an input that is one ELF file, or an archive's member.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileSets {
    /// The archive member; none for an input that is one file.
    pub member: Option<String>,
    /// The architecture the file declares (`Tag_RISCV_arch`); none for one
    /// that declares none, which is read as the caller names.
    pub declared: Option<String>,
    /// The names it declares that the decoder does not decode, each as the
    /// file writes it.
    pub not_decoded: Vec<String>,
    pub read: Read,
}

/// How a file's code was read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Read {
    /// By the set it declares or its input is given: each encoding of its
    /// functions outside it.
    Set { outside: Vec<Outside> },
    /// It declares none and is given none: counted in its input's census.
    Census,
    /// It declares none and is read by the set its input is given, each
    /// encoding outside it listed, and counted in its input's census too.
    SetAndCensus { outside: Vec<Outside> },
}

/// An encoding of a function that the set the file is read by does not
/// hold.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Outside {
    /// The function whose bytes hold it.
    pub function: String,
    /// Its place: the offset in its section in an object, the address in
    /// an executable.
    pub address: u64,
    /// The encoding, of `length` bytes, little-endian.
    pub encoding: u32,
    pub length: u8,
    pub needs: Needs,
}

/// What an encoding outside the set needs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Needs {
    /// Extensions the decoder decodes, outside the set: their names.
    Extensions { names: Vec<String> },
    /// No extension the decoder decodes defines it.
    Undefined,
}

/// The sets of `inputs`' files, a file that declares none read as its
/// input says ([`Executable::undeclared`]), or counted where its input
/// gives no set. Every file that declares none is counted, beside the set
/// its input gives it where it is given one.
///
/// # Errors
///
/// A file does not read or its declaration does not read; the work is
/// spent.
pub fn instruction_sets(inputs: &[Executable], control: &mut Work) -> Result<Vec<InputSets>> {
    let mut sets = Vec::with_capacity(inputs.len());
    for (index, executable) in inputs.iter().enumerate() {
        let input = index as u64;
        let file = File::read(executable.bytes())
            .map_err(|error| Error::new(ErrorCode::Integrity, format!("input {input}: {error}")))?;
        let mut files = Vec::new();
        let mut book = Book::default();
        match file {
            File::Archive(archive) => {
                for member in archive.members() {
                    let member = member.map_err(|not| {
                        Error::new(ErrorCode::Integrity, format!("input {input}: {not:?}"))
                    })?;
                    let name = || crate::sets::object_name(input, Some(member.name.as_bytes()));
                    files.push(file_sets(
                        Some(member.name.clone()),
                        member.object.contents(),
                        &|_, offset| Ok(offset),
                        executable.undeclared(),
                        &name,
                        &mut book,
                        control,
                    )?);
                }
            }
            File::Object(object) => {
                let name = || crate::sets::object_name(input, None);
                files.push(file_sets(
                    None,
                    object.contents(),
                    &|_, offset| Ok(offset),
                    executable.undeclared(),
                    &name,
                    &mut book,
                    control,
                )?);
            }
            File::Executable(image) => {
                let name = || crate::sets::object_name(input, None);
                let address =
                    |section: oer_tools_analysis_elf::SectionIndex, offset: u64| -> Result<u64> {
                        let section = image
                            .section(section)
                            .map_err(|error| Error::new(ErrorCode::Integrity, error.to_string()))?;
                        Ok(section.address.wrapping_add(offset))
                    };
                files.push(file_sets(
                    None,
                    image.contents(),
                    &address,
                    executable.undeclared(),
                    &name,
                    &mut book,
                    control,
                )?);
            }
        }
        // A census of an input none of whose files was counted is none.
        let counted = files.iter().any(|file| match file.read {
            Read::Census | Read::SetAndCensus { .. } => true,
            Read::Set { .. } => false,
        });
        sets.push(InputSets {
            input,
            files,
            census: if counted {
                Some(book.census(executable.undeclared())?)
            } else {
                None
            },
        });
    }
    Ok(sets)
}

/// The sets of one file whose contents are `file`; `address` gives the
/// place of `offset` in `section`.
fn file_sets(
    member: Option<String>,
    file: &Contents<'_>,
    address: &dyn Fn(oer_tools_analysis_elf::SectionIndex, u64) -> Result<u64>,
    undeclared: &Undeclared,
    file_name: &dyn Fn() -> String,
    book: &mut Book,
    control: &mut Work,
) -> Result<FileSets> {
    let declared = match architecture(file) {
        Ok(Architecture::Declared(string)) => Some(string),
        Ok(Architecture::Undeclared) => None,
        Err(error) => {
            return Err(Error::new(
                ErrorCode::Integrity,
                format!("{}: its build attributes: {error}", file_name()),
            ));
        }
    };
    // The set its code is read by, or none for a file counted.
    let (not_decoded, set) = match (FileSet::read(declared), undeclared) {
        (Ok(FileSet::Declared(declared)), _) => (
            declared
                .not_decoded()
                .map(|name| match name {
                    NotDecoded::Name(name) => name.text().to_owned(),
                    NotDecoded::Written(written) => written.to_owned(),
                })
                .collect(),
            Some(declared.set),
        ),
        (Ok(FileSet::Undeclared), Undeclared::ReadAs { set, .. }) => (Vec::new(), Some(*set)),
        (Ok(FileSet::Undeclared), Undeclared::Refused) => (Vec::new(), None),
        (Err(error), _) => {
            return Err(Error::new(
                ErrorCode::Integrity,
                format!("{}: its architecture: {error:?}", file_name()),
            ));
        }
    };
    // Its code is counted where it declares no set, whatever set it is
    // read by; a declared file is not.
    let counted = declared.is_none();
    let mut outside = Vec::new();
    for symbol in file.symbols() {
        let Place::InSection { section, offset } = symbol.place else {
            continue;
        };
        if symbol.kind != SymbolKind::Text || symbol.size == 0 {
            continue;
        }
        let Ok(header) = file.section(section) else {
            continue;
        };
        if !header.executable {
            continue;
        }
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let end = usize::try_from(offset.saturating_add(symbol.size)).unwrap_or(usize::MAX);
        let Some(code) = header.data.get(start..end) else {
            continue;
        };
        if let Some(set) = set {
            sweep(
                code,
                set,
                &mut |at, encoding, length, needs, c| {
                    c.checkpoint(1)?;
                    outside.push(Outside {
                        function: symbol.name.to_owned(),
                        address: address(section, offset.wrapping_add(at as u64))?,
                        encoding,
                        length,
                        needs: match needs {
                            Found::Needs(needs) => Needs::Extensions {
                                names: names(needs),
                            },
                            Found::Undefined => Needs::Undefined,
                        },
                    });
                    Ok(())
                },
                control,
            )?;
        }
        if counted {
            sweep(
                code,
                Extensions::EMPTY,
                &mut |at, encoding, length, needs, c| {
                    c.checkpoint(1)?;
                    book.count(
                        needs,
                        Site {
                            member: member.clone(),
                            function: symbol.name.to_owned(),
                            address: address(section, offset.wrapping_add(at as u64))?,
                            encoding,
                            length,
                        },
                    );
                    Ok(())
                },
                control,
            )?;
        }
    }
    Ok(FileSets {
        member,
        declared: declared.map(str::to_owned),
        not_decoded,
        read: match (set, counted) {
            (Some(_), false) => Read::Set { outside },
            (Some(_), true) => Read::SetAndCensus { outside },
            (None, _) => Read::Census,
        },
    })
}

/// What an encoding outside the set it is read by needs.
#[derive(Clone, Copy, Debug)]
enum Found {
    /// Extensions the decoder decodes.
    Needs(Extensions),
    /// No extension the decoder decodes defines it.
    Undefined,
}

/// The census of an input being counted.
#[derive(Default)]
struct Book {
    /// Each extension needed: its encodings and their first sites.
    needs: BTreeMap<Extension, (u64, Vec<Site>)>,
    undefined: Vec<Site>,
}

impl Book {
    fn count(&mut self, found: Found, site: Site) {
        match found {
            Found::Needs(needs) => {
                for extension in needs.members() {
                    let (encodings, first) = self.needs.entry(extension).or_default();
                    *encodings = encodings.saturating_add(1);
                    if first.len() < FIRST_SITES {
                        first.push(site.clone());
                    }
                }
            }
            Found::Undefined => self.undefined.push(site),
        }
    }

    /// The census, with the names of the set `undeclared` gives that the
    /// smallest set does not hold.
    ///
    /// # Errors
    ///
    /// `Invariant`: the smallest set's string does not read back (the
    /// decoder's `IsaString` test holds that it does).
    fn census(self, undeclared: &Undeclared) -> Result<Census> {
        let smallest = self.needs.keys().fold(Extensions::EMPTY, |set, extension| {
            set.union(extension.set())
        });
        let written = IsaString(smallest).to_string();
        // The smallest set as its string reads back, with what its names
        // imply (F's Zicsr): a given name it holds is needed.
        let read_back = match FileSet::read(Some(&written)) {
            Ok(FileSet::Declared(declared)) => declared.set,
            Ok(FileSet::Undeclared) | Err(_) => {
                return Err(Error::new(
                    ErrorCode::Invariant,
                    format!("the census's set {written} does not read back"),
                ));
            }
        };
        let unneeded = match undeclared {
            Undeclared::ReadAs { set, .. } => names(set.without(read_back)),
            Undeclared::Refused => Vec::new(),
        };
        Ok(Census {
            smallest: written,
            unneeded,
            extensions: self
                .needs
                .into_iter()
                .map(|(extension, (encodings, first))| Need {
                    extension: names(extension.set()).concat(),
                    encodings,
                    first,
                })
                .collect(),
            undefined: self.undefined,
        })
    }
}

/// What a sweep gives each encoding outside the set: its offset, the
/// encoding, its length in bytes and what it needs.
type Sink<'f> = dyn FnMut(usize, u32, u8, Found, &mut Work) -> Result<()> + 'f;

/// Decode `code` from its start, one instruction after another, within
/// `set`, and give `found` each encoding outside it: its offset, the
/// encoding, its length in bytes and what it needs. An encoding whose
/// length the code does not hold ends the sweep.
fn sweep(code: &[u8], set: Extensions, found: &mut Sink<'_>, control: &mut Work) -> Result<()> {
    let mut at = 0;
    while let Some(bytes) = code.get(at..).filter(|bytes| !bytes.is_empty()) {
        control.checkpoint(1)?;
        let (length, needs) = match decode(bytes, set) {
            Ok(decoded) => (decoded.length().bytes(), None),
            Err(Undecoded::NotSelected { length, needs }) => {
                (length.bytes(), Some(Found::Needs(needs)))
            }
            Err(Undecoded::Outside { length }) => (length.bytes(), Some(Found::Undefined)),
            // A table jump is named by a set that holds Zcmt: in the set,
            // and not decoded, which its declaration reports.
            Err(Undecoded::TableJump(_)) => (2, None),
            Err(Undecoded::LongerThan32Bits) => {
                let width = bytes.len().min(4);
                found(
                    at,
                    word(bytes, width),
                    width as u8,
                    Found::Undefined,
                    control,
                )?;
                return Ok(());
            }
            Err(Undecoded::Empty | Undecoded::Truncated { .. }) => return Ok(()),
        };
        if let Some(needs) = needs {
            found(at, word(bytes, length), length as u8, needs, control)?;
        }
        at += length;
    }
    Ok(())
}

/// The first `length` bytes of `bytes`, little-endian.
fn word(bytes: &[u8], length: usize) -> u32 {
    bytes
        .iter()
        .take(length)
        .rev()
        .fold(0, |word, &byte| (word << 8) | u32::from(byte))
}

/// The names of `set`, as an ISA string writes them.
fn names(set: Extensions) -> Vec<String> {
    set.members()
        .map(|extension| format!("{extension:?}").to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests;
