//! One owner for ELF mapping-symbol interpretation and its interval storage.
use oer_tools_analysis_riscv_model::*;

pub struct DataRanges {
    pub ranges: Vec<CodeRange>,
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Integrity, message)
}
fn allocation() -> Error {
    Error::new(
        ErrorCode::ResourceLimited,
        "mapping symbol allocation refused",
    )
}
// https://riscv-non-isa.github.io/riscv-elf-psabi-doc/#_mapping_symbol
// ISA-qualified markers delimit code too. They do not expand decoder support.
fn kind(name: &[u8]) -> std::result::Result<Option<bool>, MappingBeyondRv32> {
    if name == b"$d" || name.starts_with(b"$d.") {
        Ok(Some(true))
    } else if name == b"$x" || name.starts_with(b"$x.") || name.starts_with(b"$xrv32") {
        Ok(Some(false))
    } else if name.starts_with(b"$xrv") {
        Err(MappingBeyondRv32)
    } else {
        Ok(None)
    }
}
/// Whether `name` is a mapping symbol: `$d` or `$x`, alone or qualified,
/// one naming an ISA beyond RV32 among them. Any other name is a symbol's,
/// whatever its first character.
pub fn is_mapping_symbol(name: &[u8]) -> bool {
    !matches!(kind(name), Ok(None))
}

/// A mapping symbol of the section names an ISA beyond RV32: its code is
/// outside the profile the analysis decodes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingBeyondRv32;
/// The name of a symbol of the section being mapped: one that cannot be read
/// is an invalid mapping symbol. Other sections' symbols are never read.
fn name<'d>(symbol: &oer_tools_analysis_elf::RawSymbol<'d>) -> Result<&'d [u8]> {
    symbol
        .name
        .ok_or_else(|| invalid("invalid mapping symbol name"))
}
/// The place of a symbol of the section `index`, or none for a symbol of
/// another section or of none.
fn offset_in(
    symbol: &oer_tools_analysis_elf::RawSymbol<'_>,
    index: oer_tools_analysis_elf::SectionIndex,
) -> Option<u64> {
    match symbol.place {
        oer_tools_analysis_elf::Place::InSection { section, offset } if section == index => {
            Some(offset)
        }
        _ => None,
    }
}

/// The data ranges the mapping symbols of `section_index` mark, or the
/// mapping beyond RV32 one of them declares. A range starts at `origin`
/// plus its place in the section: the section's address in an image, zero
/// where its offsets are the code's addresses (an object).
pub fn data_ranges(
    file: &oer_tools_analysis_elf::Contents<'_>,
    section_index: oer_tools_analysis_elf::SectionIndex,
    origin: u64,
    control: &mut Work,
) -> Result<std::result::Result<DataRanges, MappingBeyondRv32>> {
    let section = file
        .section(section_index)
        .map_err(|_| invalid("invalid mapping section"))?;
    let end = section.size;
    let mut count = 0usize;
    for symbol in file.raw_symbols() {
        control.checkpoint(1)?;
        if offset_in(&symbol, section_index).is_none() {
            continue;
        }
        let Ok(found) = kind(name(&symbol)?) else {
            return Ok(Err(MappingBeyondRv32));
        };
        if found.is_some() {
            count = count
                .checked_add(1)
                .ok_or_else(|| invalid("mapping count overflow"))?;
        }
    }
    let mut mappings = Vec::new();
    mappings
        .try_reserve_exact(count)
        .map_err(|_| allocation())?;
    let mut ranges = Vec::new();
    ranges.try_reserve_exact(count).map_err(|_| allocation())?;
    for symbol in file.raw_symbols() {
        control.checkpoint(1)?;
        let Some(offset) = offset_in(&symbol, section_index) else {
            continue;
        };
        // Every mapping symbol of the section was classified above.
        let Ok(Some(is_data)) = kind(name(&symbol)?) else {
            continue;
        };
        if symbol.global
            || symbol.kind != oer_tools_analysis_elf::SymbolKind::Unknown
            || symbol.size != 0
            || offset > end
            || (!is_data && offset & 1 != 0)
        {
            return Err(invalid("invalid ELF mapping symbol"));
        }
        mappings.push((offset, is_data));
    }
    // In-place, bounded storage; charge the comparison bound before sorting.
    control.checkpoint(
        (count as u64).saturating_mul(u64::from(usize::BITS - count.leading_zeros())),
    )?;
    mappings.sort_unstable();
    mappings.dedup();
    for (i, &(start, is_data)) in mappings.iter().enumerate() {
        control.checkpoint(1)?;
        let next = mappings.get(i + 1).map_or(end, |m| m.0);
        if next == start && i + 1 < mappings.len() {
            return Err(invalid("conflicting ELF mapping symbols"));
        }
        if is_data && next > start {
            ranges.push(CodeRange {
                start: origin
                    .checked_add(start)
                    .ok_or_else(|| invalid("mapping range overflow"))?,
                length: next - start,
            });
        }
    }
    Ok(Ok(DataRanges { ranges }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::write::{Object, StandardSection, Symbol, SymbolSection};
    use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};

    /// A relocatable RV32 object whose `.text` holds eight bytes and a `$d`
    /// mapping symbol at offset 4, with the `.text` section index.
    fn object() -> (Vec<u8>, oer_tools_analysis_elf::SectionIndex) {
        let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let text = object.section_id(StandardSection::Text);
        object.append_section_data(text, &[0; 8], 4);
        object.add_symbol(Symbol {
            name: b"$d".to_vec(),
            value: 4,
            size: 0,
            kind: SymbolKind::Label,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        let bytes = object.write().unwrap();
        let index = oer_tools_analysis_elf::Object::read(&bytes)
            .unwrap()
            .contents()
            .section_by_name(".text")
            .unwrap()
            .index;
        (bytes, index)
    }

    #[test]
    fn a_mapping_symbol_is_d_or_x_alone_or_qualified() {
        for name in [
            &b"$d"[..],
            b"$d.1",
            b"$x",
            b"$x.2",
            b"$xrv32imac",
            b"$xrv64i",
        ] {
            assert!(is_mapping_symbol(name), "{}", String::from_utf8_lossy(name));
        }
        for name in [&b"$"[..], b"$custom", b"$dx", b"$xyz", b"x", b""] {
            assert!(
                !is_mapping_symbol(name),
                "{}",
                String::from_utf8_lossy(name)
            );
        }
    }

    #[test]
    fn a_mapping_symbol_marks_data_and_an_unreadable_name_fails() {
        let (mut bytes, text) = object();
        let ranges = data_ranges(
            oer_tools_analysis_elf::Object::read(&bytes)
                .unwrap()
                .contents(),
            text,
            0,
            &mut Work::new(u64::MAX),
        )
        .unwrap()
        .unwrap()
        .ranges;
        assert_eq!(
            ranges,
            [CodeRange {
                start: 4,
                length: 4
            }]
        );
        // Point the `$d` symbol's name outside the string table.
        let read = oer_tools_analysis_elf::Object::read(&bytes).unwrap();
        let elf = read.contents();
        let table = elf.section(elf.symbol_table_section().unwrap()).unwrap();
        let entry = elf
            .raw_symbols()
            .find(|s| s.name == Some(b"$d".as_slice()))
            .unwrap()
            .index;
        let at = (table.file_offset + 16 * entry.get() as u64) as usize;
        bytes[at..at + 4].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
        let error = data_ranges(
            oer_tools_analysis_elf::Object::read(&bytes)
                .unwrap()
                .contents(),
            text,
            0,
            &mut Work::new(u64::MAX),
        )
        .err()
        .unwrap();
        assert_eq!(error.message, "invalid mapping symbol name");
    }

    #[test]
    fn an_unreadable_name_in_another_section_is_never_read() {
        let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let text = object.section_id(StandardSection::Text);
        object.append_section_data(text, &[0; 8], 4);
        let data = object.section_id(StandardSection::Data);
        object.append_section_data(data, &[0; 4], 4);
        object.add_symbol(Symbol {
            name: b"other".to_vec(),
            value: 0,
            size: 4,
            kind: SymbolKind::Data,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(data),
            flags: SymbolFlags::None,
        });
        let mut bytes = object.write().unwrap();
        let read = oer_tools_analysis_elf::Object::read(&bytes).unwrap();
        let elf = read.contents();
        let text = elf.section_by_name(".text").unwrap().index;
        let table = elf.section(elf.symbol_table_section().unwrap()).unwrap();
        let entry = elf
            .raw_symbols()
            .find(|s| s.name == Some(b"other".as_slice()))
            .unwrap()
            .index;
        let at = (table.file_offset + 16 * entry.get() as u64) as usize;
        bytes[at..at + 4].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
        let ranges = data_ranges(
            oer_tools_analysis_elf::Object::read(&bytes)
                .unwrap()
                .contents(),
            text,
            0,
            &mut Work::new(u64::MAX),
        )
        .unwrap()
        .unwrap()
        .ranges;
        assert!(ranges.is_empty());
    }

    #[test]
    fn a_mapping_symbol_beyond_rv32_is_the_sections_refusal_not_an_error() {
        let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let text = object.section_id(StandardSection::Text);
        object.append_section_data(text, &[0; 8], 4);
        object.add_symbol(Symbol {
            name: b"$xrv64i2p1".to_vec(),
            value: 0,
            size: 0,
            kind: SymbolKind::Label,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        let bytes = object.write().unwrap();
        let read = oer_tools_analysis_elf::Object::read(&bytes).unwrap();
        let elf = read.contents();
        let index = elf.section_by_name(".text").unwrap().index;
        let refused = data_ranges(elf, index, 0, &mut Work::new(u64::MAX)).unwrap();
        assert!(matches!(refused, Err(MappingBeyondRv32)));
    }
}
