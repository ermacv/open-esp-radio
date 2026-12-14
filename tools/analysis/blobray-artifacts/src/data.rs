//! Borrowed data slices from the same prepared ELF owner as function views.
use super::*;
use oer_tools_analysis_riscv_decode::{Address, Offset};
use oer_tools_analysis_riscv_program::rv32::Field;
pub struct DataView<'a> {
    pub span: DataSpan,
    pub bytes: &'a [u8],
    pub relocations: &'a [FunctionRelocation],
    /// Where the data's section starts, in its file's space.
    pub section_start: CodeStart,
    pub max_relocation_width: u8,
}
impl PreparedObject<'_> {
    pub fn validate_data_symbol(&self, occurrence: &ObjectId, symbol: &SymbolId) -> Result<()> {
        self.selected_symbol(occurrence, symbol)?
            .map(|_| ())
            .ok_or_else(|| invalid("symbol belongs to another object or physical table"))
    }

    /// Resolve an exact physical span, including NOBITS, without materializing bytes.
    pub fn data_location(
        &mut self,
        occurrence: &ObjectId,
        selector: &DataSelector,
        control: &mut Work,
    ) -> Result<DataLocation> {
        if self.occurrence.as_ref().is_some_and(|id| id != occurrence) {
            return Err(invalid("prepared data belongs to another occurrence"));
        }
        self.occurrence = Some(occurrence.clone());
        let (index, offset, length) = match selector {
            DataSelector::Section {
                section,
                offset,
                length,
            } => (SectionIndex::new(*section as usize), *offset, *length),
            DataSelector::Symbol { symbol, length } => {
                let symbol = self
                    .selected_symbol(occurrence, symbol)?
                    .ok_or_else(|| invalid("symbol belongs to another object or physical table"))?;
                let Place::InSection { section, offset } = symbol.place else {
                    return Err(invalid("data symbol has no address in a section"));
                };
                let length = length.unwrap_or(symbol.size);
                if symbol.size != 0 && length > symbol.size {
                    return Err(invalid("requested bytes exceed declared symbol size"));
                }
                (section, offset, length)
            }
            DataSelector::Image { address, length } => {
                let Read::Executable { file, .. } = &self.read else {
                    return Err(invalid("image addresses require executable ELF"));
                };
                let end = address
                    .checked_add(*length)
                    .ok_or_else(|| invalid("image range overflow"))?;
                let mut found = None;
                for s in file.sections() {
                    control.checkpoint(1)?;
                    if s.allocated
                        && *address >= s.address
                        && s.address.checked_add(s.size).is_some_and(|n| end <= n)
                    {
                        if found.is_some() {
                            return Err(invalid("ambiguous image data range"));
                        }
                        found = Some((s.index, address - s.address, *length));
                    }
                }
                found.ok_or_else(|| invalid("image range has no exact section"))?
            }
        };
        if length == 0 {
            return Err(Error::new(
                ErrorCode::NeedsExtent,
                "data requires a nonempty explicit range or sized symbol",
            ));
        }
        let section = self.read.contents().section(index).map_err(elf)?;
        if section.compressed {
            return Err(Error::new(
                ErrorCode::Incompatible,
                "compressed data sections require an explicit decompression profile",
            ));
        }
        // A section other than `NOBITS` occupies its size in the file, so
        // a range inside the section is inside its file backing.
        offset
            .checked_add(length)
            .filter(|end| *end <= section.size)
            .ok_or_else(|| invalid("data range exceeds section"))?;
        let file_range = if section.nobits {
            None
        } else {
            Some(CodeRange {
                start: section
                    .file_offset
                    .checked_add(offset)
                    .ok_or_else(|| invalid("file range overflow"))?,
                length,
            })
        };
        Ok(DataLocation {
            selector: selector.clone(),
            section: index.get() as u32,
            section_range: CodeRange {
                start: offset,
                length,
            },
            file_range,
            image_address: match (&self.read, section.allocated) {
                (Read::Executable { .. }, true) => Some(
                    self.read
                        .origin(index)?
                        .checked_add(offset)
                        .ok_or_else(|| invalid("data address overflow"))?,
                ),
                (Read::Executable { .. }, false) | (Read::Object(_), _) => None,
            },
            section_writable: section.writable,
        })
    }
    pub fn with_data<T>(
        &mut self,
        occurrence: &ObjectId,
        selector: &DataSelector,
        control: &mut Work,
        consume: impl FnOnce(DataView<'_>, &mut Work) -> Result<T>,
    ) -> Result<T> {
        let location = self.data_location(occurrence, selector, control)?;
        // The location is a record: its section becomes an index here.
        let index = SectionIndex::new(location.section as usize);
        let offset = location.section_range.start;
        let length = location.section_range.length;
        let end = offset + length; // Checked by data_location.
        let file_range = location
            .file_range
            .ok_or_else(|| invalid("data has no captured file bytes (NOBITS)"))?;
        // A section the profile does not read refuses the request for its
        // data, as it blocks a function in it.
        self.prepare_section(index, occurrence, control)?
            .map_err(|block| Error::new(ErrorCode::Incompatible, block.to_string()))?;
        let contents = self.read.contents();
        let section = contents.section(index).map_err(elf)?;
        let bytes = section
            .data
            .get(
                usize::try_from(offset).map_err(|_| invalid("data offset overflow"))?
                    ..usize::try_from(end).map_err(|_| invalid("data end overflow"))?,
            )
            .ok_or_else(|| invalid("missing data bytes"))?;
        let file_start = file_range.start;
        let prepared = self
            .sections
            .get(index.get())
            .and_then(Option::as_ref)
            .ok_or_else(|| invalid("prepared section missing"))?;
        let origin = self.read.origin(index)?;
        let mut writable = section.writable;
        if let Read::Executable { image, .. } = &self.read
            && section.allocated
        {
            writable |= image.data_range(
                Address::of_field(
                    "section address",
                    origin
                        .checked_add(offset)
                        .ok_or_else(|| invalid("data address overflow"))?,
                )?,
                file_start,
                Offset::of_field("data length", length)?,
                control,
            )?;
        }
        let mut max_relocation_width = 0;
        let mut overlapping_relocations = 0;
        let mut unknown_relocation_extents = 0;
        for relocation in contents.relocations(index).map_err(elf)? {
            control.checkpoint(1)?;
            // The bytes a relocation writes are the table's `Data(n)`;
            // `NONE` writes none. Every other form (an instruction's
            // immediate, a ULEB128, a hint such as `RELAX` or `ALIGN`, which
            // a link may answer by moving bytes) has no extent this reader
            // establishes.
            let width = match oer_tools_analysis_riscv_program::rv32::kind(relocation.r_type).field
            {
                Field::Data(width) => width,
                Field::None
                    if relocation.r_type
                        == oer_tools_analysis_riscv_program::rv32::R_RISCV_NONE.0 =>
                {
                    continue;
                }
                _ => {
                    unknown_relocation_extents += 1;
                    continue;
                }
            };
            max_relocation_width = max_relocation_width.max(width);
            let start = relocation.offset;
            let write_end = start
                .checked_add(u64::from(width))
                .filter(|end| *end <= section.size)
                .ok_or_else(|| invalid("relocation write exceeds target section"))?;
            overlapping_relocations += u64::from(start < end && offset < write_end);
        }
        let span = DataSpan {
            selector: selector.clone(),
            section: index.get() as u32,
            section_range: CodeRange {
                start: offset,
                length,
            },
            file_range: CodeRange {
                start: file_start,
                length,
            },
            image_address: match (&self.read, section.allocated) {
                (Read::Executable { .. }, true) => Some(
                    origin
                        .checked_add(offset)
                        .ok_or_else(|| invalid("image address overflow"))?,
                ),
                (Read::Executable { .. }, false) | (Read::Object(_), _) => None,
            },
            writable,
            digest: ArtifactId::of_bytes_controlled(bytes, control)?,
            export_offset: 0,
            section_relocations: prepared.relocations.len() as u64,
            overlapping_relocations,
            unknown_relocation_extents,
        };
        consume(
            DataView {
                span,
                bytes,
                relocations: &prepared.relocations,
                section_start: self.read.start(origin)?,
                max_relocation_width,
            },
            control,
        )
    }
}
