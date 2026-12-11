//! The set each input's code is read by, and what of its code lies outside
//! it: for each file (each archive member), the architecture it declares,
//! the names it declares that the decoder does not decode, and each
//! encoding of its functions that the set it is read by does not hold.

use crate::in_process::Executable;
use crate::sets::Undeclared;
use oer_tools_analysis_elf::{Contents, File, Place, SymbolKind};
use oer_tools_analysis_riscv_decode::{Extensions, FileSet, NotDecoded, Undecoded, decode};
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::attributes::{Architecture, architecture};
use serde::Serialize;

/// One input's files.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InputSets {
    /// The input's position among those given.
    pub input: u64,
    pub files: Vec<FileSets>,
}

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
    /// Each encoding of its functions outside the set it is read by.
    pub outside: Vec<Outside>,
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
/// input says ([`Executable::undeclared`]).
///
/// # Errors
///
/// A file does not read, its declaration does not read, or it declares
/// none and its input refuses it; the work is spent.
pub fn instruction_sets(inputs: &[Executable], control: &mut Work) -> Result<Vec<InputSets>> {
    let mut sets = Vec::with_capacity(inputs.len());
    for (index, executable) in inputs.iter().enumerate() {
        let input = index as u64;
        let file = File::read(executable.bytes())
            .map_err(|error| Error::new(ErrorCode::Integrity, format!("input {input}: {error}")))?;
        let mut files = Vec::new();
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
                    control,
                )?);
            }
            File::Executable(image) => {
                let name = || crate::sets::object_name(input, None);
                let address = |section: usize, offset: u64| -> Result<u64> {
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
                    control,
                )?);
            }
        }
        sets.push(InputSets { input, files });
    }
    Ok(sets)
}

/// The sets of one file whose contents are `file`; `address` gives the
/// place of `offset` in `section`.
fn file_sets(
    member: Option<String>,
    file: &Contents<'_>,
    address: &dyn Fn(usize, u64) -> Result<u64>,
    undeclared: &Undeclared,
    file_name: &dyn Fn() -> String,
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
    let not_decoded = match FileSet::read(declared) {
        Ok(FileSet::Declared(declared)) => declared
            .not_decoded()
            .map(|name| match name {
                NotDecoded::Name(name) => name.text().to_owned(),
                NotDecoded::Written(written) => written.to_owned(),
            })
            .collect(),
        Ok(FileSet::Undeclared) => Vec::new(),
        Err(error) => {
            return Err(Error::new(
                ErrorCode::Integrity,
                format!("{}: its architecture: {error:?}", file_name()),
            ));
        }
    };
    let set = crate::sets::set_of(file, undeclared, file_name)?;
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
                    needs,
                });
                Ok(())
            },
            control,
        )?;
    }
    Ok(FileSets {
        member,
        declared: declared.map(str::to_owned),
        not_decoded,
        outside,
    })
}

/// What a sweep gives each encoding outside the set: its offset, the
/// encoding, its length in bytes and what it needs.
type Found<'f> = dyn FnMut(usize, u32, u8, Needs, &mut Work) -> Result<()> + 'f;

/// Decode `code` from its start, one instruction after another, within
/// `set`, and give `found` each encoding outside it: its offset, the
/// encoding, its length in bytes and what it needs. An encoding whose
/// length the code does not hold ends the sweep.
fn sweep(code: &[u8], set: Extensions, found: &mut Found<'_>, control: &mut Work) -> Result<()> {
    let mut at = 0;
    while let Some(bytes) = code.get(at..).filter(|bytes| !bytes.is_empty()) {
        control.checkpoint(1)?;
        let (length, needs) = match decode(bytes, set) {
            Ok(decoded) => (decoded.length().bytes(), None),
            Err(Undecoded::NotSelected { length, needs }) => (
                length.bytes(),
                Some(Needs::Extensions {
                    names: names(needs),
                }),
            ),
            Err(Undecoded::Outside { length }) => (length.bytes(), Some(Needs::Undefined)),
            // A table jump is named by a set that holds Zcmt: in the set,
            // and not decoded, which its declaration reports.
            Err(Undecoded::TableJump(_)) => (2, None),
            Err(Undecoded::LongerThan32Bits) => {
                let width = bytes.len().min(4);
                found(
                    at,
                    word(bytes, width),
                    width as u8,
                    Needs::Undefined,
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
