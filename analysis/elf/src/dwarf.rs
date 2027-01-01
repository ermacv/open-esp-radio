//! Source locations from an image's DWARF: [`Symbolizer::frames`] names the
//! functions inlined at an address and where each was written. [`load`]
//! gives the debug information itself to analyses that read DWARF entries
//! (return types, variable declarations).

use crate::{Contents, Error, Executable, Result};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

pub use addr2line::gimli;

/// The reader every DWARF view of this crate uses: reference-counted, so a
/// [`Symbolizer`] owns its sections.
pub type Reader = gimli::EndianArcSlice<gimli::RunTimeEndian>;

/// Debug information of one ELF.
pub type Dwarf = gimli::Dwarf<Reader>;

/// Load the debug sections of `elf`; a missing section reads empty.
pub fn load(elf: &Contents<'_>) -> Result<Dwarf> {
    use object::{Object, ObjectSection};
    let endian = if elf.object().is_little_endian() {
        gimli::RunTimeEndian::Little
    } else {
        gimli::RunTimeEndian::Big
    };
    gimli::Dwarf::load(
        |id: gimli::SectionId| -> std::result::Result<Reader, Error> {
            let data = match elf.object().section_by_name(id.name()) {
                Some(section) => section.uncompressed_data().map_err(crate::parse_error)?,
                None => Default::default(),
            };
            Ok(gimli::EndianArcSlice::new(Arc::from(&*data), endian))
        },
    )
}

/// The names of the functions that `dwarf` describes, demangled without hashes: of one that is inlined everywhere too, which
/// no symbol has.
pub fn functions<R: gimli::Reader>(dwarf: &gimli::Dwarf<R>) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let mut units = dwarf.units();
    while let Some(header) = units.next()? {
        let unit = dwarf.unit(header)?;
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs()? {
            if entry.tag() != gimli::DW_TAG_subprogram {
                continue;
            }
            let Some(name) = entry.attr_value(gimli::DW_AT_linkage_name) else {
                continue;
            };
            let name = dwarf.attr_string(&unit, name)?;
            names.insert(crate::demangle(&name.to_string_lossy()?));
        }
    }
    Ok(names)
}

/// The reader of the DWARF a [`DebugSections`] lends: slices of the ELF's
/// bytes.
pub type SliceReader<'a> = gimli::EndianSlice<'a, gimli::RunTimeEndian>;

/// The debug sections of one ELF, each borrowed from its bytes: unlike
/// [`load`], they are never copied. This crate reads no compressed section
/// (`object` without its compression feature): one is an error.
pub struct DebugSections<'data> {
    endian: gimli::RunTimeEndian,
    sections: Vec<(gimli::SectionId, &'data [u8])>,
}

/// The bytes of a debug section in the file, or an error for a compressed
/// one, which this crate does not read.
fn plain_data<'data>(section: &object::Section<'data, '_>) -> Result<&'data [u8]> {
    use object::ObjectSection;
    let data = section.compressed_data().map_err(crate::parse_error)?;
    if data.format != object::CompressionFormat::None {
        return Err(Error::new(format!(
            "compressed debug section {}: not supported",
            section.name().unwrap_or("?")
        )));
    }
    Ok(data.data)
}

impl<'data> DebugSections<'data> {
    /// The sections a [`gimli::Dwarf`] reads, each once.
    fn ids() -> Vec<gimli::SectionId> {
        let mut ids = Vec::new();
        // The loader only notes what it is asked for: it cannot fail.
        let Ok(_) = gimli::Dwarf::load(
            |id| -> std::result::Result<SliceReader<'_>, core::convert::Infallible> {
                ids.push(id);
                Ok(gimli::EndianSlice::new(&[], gimli::RunTimeEndian::Little))
            },
        );
        ids
    }

    /// The debug sections of `elf`; a missing section reads empty.
    pub fn load(elf: &Contents<'data>) -> Result<Self> {
        use object::Object;
        let endian = if elf.object().is_little_endian() {
            gimli::RunTimeEndian::Little
        } else {
            gimli::RunTimeEndian::Big
        };
        let mut sections = Vec::new();
        for id in Self::ids() {
            if let Some(section) = elf.object().section_by_name(id.name()) {
                sections.push((id, plain_data(&section)?));
            }
        }
        Ok(Self { endian, sections })
    }

    /// The debug information these sections hold.
    pub fn dwarf(&self) -> Result<gimli::Dwarf<SliceReader<'_>>> {
        gimli::Dwarf::load(|id| -> std::result::Result<SliceReader<'_>, Error> {
            let data = self
                .sections
                .iter()
                .find(|(section, _)| *section == id)
                .map_or(&[][..], |(_, data)| &data[..]);
            Ok(gimli::EndianSlice::new(data, self.endian))
        })
    }
}

/// One frame of the inline chain at an address.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Frame {
    /// The function, demangled without hashes.
    pub function: Option<String>,
    /// The source file as the compiler recorded it.
    pub file: Option<String>,
    pub line: Option<u32>,
}

/// Address-to-source lookup over one image's DWARF.
pub struct Symbolizer {
    context: addr2line::Context<Reader>,
}

impl Symbolizer {
    /// The symbolizer of the executable `bytes`: it answers by address.
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let dwarf = load(Executable::read(bytes)?.contents())?;
        let context = addr2line::Context::from_dwarf(dwarf)
            .map_err(|error| Error::new(format!("DWARF: {error}")))?;
        Ok(Self { context })
    }

    /// The symbolizer of the ELF `bytes`, sharing them: each debug section
    /// is a range of `bytes`, never a copy. A compressed section is an
    /// error, as in [`DebugSections`].
    pub fn shared(bytes: Arc<[u8]>) -> Result<Self> {
        use gimli::Reader as _;
        use object::{Object, ObjectSection};
        let executable = Executable::read(&bytes)?;
        let elf = executable.contents();
        let endian = if elf.object().is_little_endian() {
            gimli::RunTimeEndian::Little
        } else {
            gimli::RunTimeEndian::Big
        };
        let whole = gimli::EndianArcSlice::new(bytes.clone(), endian);
        let dwarf = gimli::Dwarf::load(|id: gimli::SectionId| -> Result<Reader> {
            let Some(section) = elf.object().section_by_name(id.name()) else {
                return Ok(gimli::EndianArcSlice::new(Arc::from(&[][..]), endian));
            };
            plain_data(&section)?;
            let Some((offset, size)) = section.file_range() else {
                return Ok(gimli::EndianArcSlice::new(Arc::from(&[][..]), endian));
            };
            let host = |value: u64, what: &str| {
                usize::try_from(value).map_err(|_| {
                    Error::new(format!(
                        "debug section {}: its file {what} {value:#x} is beyond this host's memory",
                        id.name()
                    ))
                })
            };
            let mut reader = whole.clone();
            reader.skip(host(offset, "offset")?)?;
            reader.truncate(host(size, "size")?)?;
            Ok(reader)
        })?;
        let context = addr2line::Context::from_dwarf(dwarf)
            .map_err(|error| Error::new(format!("DWARF: {error}")))?;
        Ok(Self { context })
    }

    /// The symbolizer of the ELF at `path`.
    pub fn read(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
        Self::new(&bytes)
    }

    /// The frames at `address`, innermost (the inlined function) first and
    /// the out-of-line function last; empty where the DWARF describes no
    /// code.
    pub fn frames(
        &self,
        address: oer_portable_values_address_space::Address<
            oer_portable_values_address_space::Image,
        >,
    ) -> Result<Vec<Frame>> {
        let error = |error: gimli::Error| Error::new(format!("DWARF at {address:#010x}: {error}"));
        let mut frames = self
            .context
            .find_frames(u64::from(address.get()))
            .skip_all_loads()
            .map_err(error)?;
        let mut out = Vec::new();
        while let Some(frame) = frames.next().map_err(error)? {
            let function = match frame.function {
                Some(function) => Some(function.demangle().map_err(error)?.into_owned()),
                None => None,
            };
            let (file, line) = match frame.location {
                Some(location) => (location.file.map(str::to_owned), location.line),
                None => (None, None),
            };
            out.push(Frame {
                function,
                file,
                line,
            });
        }
        Ok(out)
    }
}

impl From<gimli::Error> for Error {
    fn from(error: gimli::Error) -> Self {
        Error::new(format!("DWARF: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function is named by its linkage name, demangled, whether it has an address or not; what is no function is not.
    #[test]
    fn a_function_without_an_address_is_named_too() {
        // One unit with children; a function and a variable of it, each with a linkage name in place.
        let abbreviations = [
            1, 0x11, 1, 0, 0, // DW_TAG_compile_unit
            2, 0x2e, 0, 0x6e, 0x08, 0,
            0, // DW_TAG_subprogram, DW_AT_linkage_name, DW_FORM_string
            3, 0x34, 0, 0x6e, 0x08, 0, 0, // DW_TAG_variable
            0,
        ];
        let mut entries = vec![4, 0, 0, 0, 0, 0, 4, 1];
        for (kind, name) in [(2, "_RNvC4demo6intake\0"), (3, "_RNvC4demo5OTHER\0")] {
            entries.push(kind);
            entries.extend_from_slice(name.as_bytes());
        }
        entries.push(0);
        let mut info = u32::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
        info.append(&mut entries);
        let sections = DebugSections {
            endian: gimli::RunTimeEndian::Little,
            sections: vec![
                (gimli::SectionId::DebugAbbrev, &abbreviations[..]),
                (gimli::SectionId::DebugInfo, &info[..]),
            ],
        };
        let names = functions(&sections.dwarf().unwrap()).unwrap();
        assert_eq!(names, BTreeSet::from(["demo::intake".to_owned()]));
    }
}
