//! The RISC-V build attributes (`.riscv.attributes`, `SHT_RISCV_ATTRIBUTES`)
//! of a file: what its producer declared, read from the file-scoped
//! `Tag_RISCV_arch`.
//!
//! SOURCE: the RISC-V ELF psABI, "Attributes": the section's format version
//! `A`, one sub-section a vendor (`riscv`), a sub-sub-section a scope
//! (`Tag_File` = 1), and a tag's value an unsigned LEB128 when the tag is
//! even, a NUL-terminated string when it is odd; `Tag_RISCV_arch` = 5.

use object::LittleEndian;
use object::elf::{FileHeader32, SHT_RISCV_ATTRIBUTES, Tag_File};
use object::read::elf::AttributesSection;

use oer_tools_analysis_elf::{Contents, Error, Result, SectionKind};

/// An `object` parse failure as the ELF crate's error.
fn parse_error(error: object::Error) -> Error {
    Error::new(error.to_string())
}

/// `Tag_RISCV_arch`.
const TAG_RISCV_ARCH: u64 = 5;
/// The vendor of the standard's attributes.
const VENDOR: &[u8] = b"riscv";

/// What a file declares of the architecture it was built for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Architecture<'data> {
    /// `Tag_RISCV_arch`'s string, as the file holds it
    /// (`rv32i2p1_m2p0_…`).
    Declared(&'data str),
    /// No attributes section, or one without `Tag_RISCV_arch`.
    Undeclared,
}

/// The architecture `file` declares in its build attributes. Two
/// attribute sections, or two architecture strings, are refused, as is a
/// section that does not parse.
///
/// # Errors
///
/// Two attribute sections, two strings, or a section that does not parse.
pub fn architecture<'data>(file: &Contents<'data>) -> Result<Architecture<'data>> {
    {
        let mut sections = file
            .sections()
            .filter(|section| section.kind == SectionKind::Other(SHT_RISCV_ATTRIBUTES.0));
        let Some(section) = sections.next() else {
            return Ok(Architecture::Undeclared);
        };
        if sections.next().is_some() {
            return Err(Error::new("two RISC-V attribute sections"));
        }
        of_section(section.data)
    }
}

/// The file-scoped `Tag_RISCV_arch` of an attributes section's bytes.
fn of_section(data: &[u8]) -> Result<Architecture<'_>> {
    let section = AttributesSection::<FileHeader32<LittleEndian>>::new(LittleEndian, data)
        .map_err(parse_error)?;
    let mut found = Architecture::Undeclared;
    let mut subsections = section.subsections().map_err(parse_error)?;
    while let Some(subsection) = subsections.next().map_err(parse_error)? {
        if subsection.vendor() != VENDOR {
            continue;
        }
        let mut scopes = subsection.subsubsections();
        while let Some(scope) = scopes.next().map_err(parse_error)? {
            if scope.tag() != Tag_File {
                continue;
            }
            let mut attributes = scope.attributes();
            while let Some(tag) = attributes.read_tag().map_err(parse_error)? {
                if tag % 2 == 0 {
                    attributes.read_integer().map_err(parse_error)?;
                    continue;
                }
                let value = attributes.read_string().map_err(parse_error)?;
                if tag != TAG_RISCV_ARCH {
                    continue;
                }
                let value = core::str::from_utf8(value)
                    .map_err(|_| Error::new("Tag_RISCV_arch is not UTF-8"))?;
                if found != Architecture::Undeclared {
                    return Err(Error::new("two Tag_RISCV_arch values"));
                }
                found = Architecture::Declared(value);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An attributes section: format `A`, the `riscv` vendor, one file
    /// scope holding `attributes`.
    fn section(vendor: &[u8], attributes: &[u8]) -> Vec<u8> {
        let scope_length = u32::try_from(1 + 4 + attributes.len()).unwrap();
        let vendor_length = u32::try_from(4 + vendor.len() + 1).unwrap() + scope_length;
        let mut bytes = vec![b'A'];
        bytes.extend(vendor_length.to_le_bytes());
        bytes.extend(vendor);
        bytes.push(0);
        bytes.push(1);
        bytes.extend(scope_length.to_le_bytes());
        bytes.extend(attributes);
        bytes
    }

    /// `Tag_RISCV_stack_align` 16, `Tag_RISCV_arch` and
    /// `Tag_RISCV_unaligned_access` 0, as LLVM writes them.
    fn attributes(arch: &str) -> Vec<u8> {
        let mut bytes = vec![4, 16, 5];
        bytes.extend(arch.as_bytes());
        bytes.extend([0, 6, 0]);
        bytes
    }

    #[test]
    fn the_file_scope_s_architecture_is_declared_past_integer_tags() {
        let arch = "rv32i2p1_m2p0_a2p1_c2p0_zmmul1p0";
        assert_eq!(
            of_section(&section(VENDOR, &attributes(arch))).unwrap(),
            Architecture::Declared(arch)
        );
    }

    #[test]
    fn a_section_without_the_tag_or_of_another_vendor_declares_nothing() {
        assert_eq!(
            of_section(&section(VENDOR, &[4, 16, 6, 0])).unwrap(),
            Architecture::Undeclared
        );
        assert_eq!(
            of_section(&section(b"gnu", &attributes("rv32i"))).unwrap(),
            Architecture::Undeclared
        );
    }

    #[test]
    fn a_broken_or_doubled_architecture_is_refused() {
        let mut twice = attributes("rv32i");
        twice.extend(attributes("rv32ic"));
        assert!(of_section(&section(VENDOR, &twice)).is_err());
        assert!(of_section(&section(VENDOR, &[5, 0xff, 0])).is_err());
        assert!(of_section(&section(VENDOR, &[5, b'r', b'v'])).is_err());
        assert!(of_section(b"B").is_err());
    }
}
