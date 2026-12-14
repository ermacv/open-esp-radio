//! Borrowed ELF function views; no linker or ISA semantics.
use oer_tools_analysis_blobray_domain::*;
use oer_tools_analysis_elf::{Place, RawSymbol, SectionIndex, SectionKind, SymbolIndex, Target};
use oer_tools_analysis_riscv_decode::Address;
use oer_tools_analysis_riscv_model::*;

pub struct FunctionView<'a> {
    /// The function's first byte, in its file's space.
    pub start: CodeStart,
    /// The function's bytes from its start.
    pub length: u64,
    pub image: Option<&'a dyn ImageMemory>,
    pub section: u32,
    pub code: &'a [u8],
    pub relocations: &'a [FunctionRelocation],
    pub data_ranges: &'a [CodeRange],
}
fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}
/// The ELF reader refused the bytes.
fn elf(error: oer_tools_analysis_elf::Error) -> Error {
    Error::new(ErrorCode::Integrity, error.to_string())
}
/// The input's bytes break the ELF format they declare.
fn malformed(message: &str) -> Error {
    Error::new(ErrorCode::Integrity, message)
}
/// The tool's own contract between two of its modules broke; each caller
/// names the step that removes it.
fn invariant(message: &str) -> Error {
    Error::new(ErrorCode::Invariant, message)
}
// Offsets and sizes of bytes held in memory are `u64` in the ELF views and
// `usize` in the slices: on the 64-bit hosts the tool builds for, the one
// converts to the other without loss.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("the function views convert u64 offsets of in-memory bytes to usize");
pub struct PreparedObject<'a> {
    /// The verified bytes the reading below holds.
    bytes: &'a [u8],
    read: Read<'a>,
    occurrence: Option<ObjectId>,
    targets: Vec<Option<std::sync::Arc<ReferenceTarget>>>,
    sections: Vec<Option<PreparedSection>>,
}
/// The bytes read once as their kind; a linked image holds its program
/// view, which an object has none of.
enum Read<'a> {
    Object(oer_tools_analysis_elf::Object<'a>),
    Executable {
        file: oer_tools_analysis_elf::Executable<'a>,
        image: oer_tools_analysis_riscv_program::ProgramView<'a>,
    },
}

impl<'a> Read<'a> {
    fn contents(&self) -> &oer_tools_analysis_elf::Contents<'a> {
        match self {
            Self::Object(object) => object.contents(),
            Self::Executable { file, .. } => file.contents(),
        }
    }

    /// `at`, a number this reader computed from the file's fields, as a
    /// position of its space: an image's address or a section's place.
    fn start(&self, at: u64) -> Result<CodeStart> {
        Ok(match self {
            Self::Executable { .. } => CodeStart::Image(Address::of_field("image address", at)?),
            Self::Object(_) => CodeStart::Section(Address::of_field("section place", at)?),
        })
    }

    /// Where the place 0 of `section` lies in the function's address
    /// space: the section's address in an image, its start in an object.
    fn origin(&self, section: SectionIndex) -> Result<u64> {
        match self {
            Self::Object(_) => Ok(0),
            Self::Executable { file, .. } => file
                .section(section)
                .map(|section| section.address)
                .map_err(elf),
        }
    }
}

/// Which of the two kinds a prepared object was read as.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedKind {
    /// A relocatable object: places are section offsets.
    Object,
    /// A linked executable: places are image addresses.
    Executable,
}

struct PreparedSection {
    relocations: Vec<FunctionRelocation>,
    mappings: oer_tools_analysis_riscv_program::mapping::DataRanges,
}
fn reserved<T>(count: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(count).map_err(|_| {
        Error::new(
            ErrorCode::ResourceLimited,
            "object metadata allocation refused",
        )
    })?;
    Ok(v)
}
/// Own captured bytes in this callback scope; parsed views cannot escape it.
/// A linked image's sections inside `constants`' read-only windows hold
/// constants whatever their flags say ([`ReadOnlyWindow`]), and its
/// declarations are read before the file's bytes. An object outside the
/// profile is the inner refusal, and `consume` does not run.
pub fn with_prepared_object<T>(
    source: &dyn ByteSource,
    payload: &ArtifactId,
    constants: ConstantMemory<'_>,
    control: &mut Work,
    consume: impl FnOnce(&mut PreparedObject<'_>, &mut Work) -> Result<T>,
) -> Result<std::result::Result<T, OutsideProfile>> {
    control.phase(RunPhase::PrepareObject)?;
    // Lossless on the 64-bit host (the `compile_error!` above).
    let mut bytes = vec![0; source.len() as usize];
    source.read_at(0, &mut bytes, control)?;
    match prepare_captured(&bytes, payload, constants, control)? {
        Ok(mut object) => consume(&mut object, control).map(Ok),
        Err(outside) => Ok(Err(outside)),
    }
}

/// Prepare caller-owned immutable captured bytes for repeated function visits.
/// The payload digest is verified before views are exposed. The caller keeps
/// the bytes alive; this value owns and admits only its metadata and indexes.
/// A well-formed object outside the profile is the inner refusal.
pub fn prepare_captured<'a>(
    bytes: &'a [u8],
    payload: &ArtifactId,
    constants: ConstantMemory<'a>,
    control: &mut Work,
) -> Result<std::result::Result<PreparedObject<'a>, OutsideProfile>> {
    control.phase(RunPhase::PrepareObject)?;
    let actual = ArtifactId::of_bytes_controlled(bytes, control)?;
    // INVARIANT: `payload` is the digest an inventory of these same bytes
    // computed. Removed by a prepared payload that carries its digest.
    if actual != *payload {
        return Err(Error::new(
            ErrorCode::Invariant,
            "function payload differs from captured inventory",
        ));
    }
    let parsed = match oer_tools_analysis_elf::File::read(bytes) {
        Ok(parsed) => parsed,
        // A well-formed file of another kind is outside the profile: its
        // functions are blocked, the run goes on.
        Err(oer_tools_analysis_elf::Error::OtherKind(_)) => {
            return Ok(Err(OutsideProfile::NotRv32Object));
        }
        Err(error) => return Err(elf(error)),
    };
    let contents = match &parsed {
        oer_tools_analysis_elf::File::Object(object) => object.contents(),
        oer_tools_analysis_elf::File::Executable(executable) => executable.contents(),
        oer_tools_analysis_elf::File::Archive(_) => return Ok(Err(OutsideProfile::NotRv32Object)),
    };
    if let Err(outside) = oer_tools_analysis_riscv_program::rv32::profile(&contents.header()) {
        return Ok(Err(outside));
    }
    let mut static_tables = 0;
    let mut dynamic_tables = 0;
    let mut section_count = 0;
    for section in contents.sections() {
        control.checkpoint(1)?;
        match section.kind {
            SectionKind::SymbolTable => static_tables += 1,
            SectionKind::DynamicSymbolTable => dynamic_tables += 1,
            _ => {}
        }
        section_count = section_count.max(section.index.get().saturating_add(1));
    }
    if static_tables > 1 || dynamic_tables > 1 {
        // The ELF gABI allows one section of each symbol table type.
        return Err(malformed("ambiguous physical symbol tables"));
    }
    let file = match parsed {
        oer_tools_analysis_elf::File::Object(object) => Read::Object(object),
        oer_tools_analysis_elf::File::Executable(executable) => {
            match oer_tools_analysis_riscv_program::ProgramView::new(
                bytes,
                &executable,
                constants,
                control,
            )? {
                Ok(image) => Read::Executable {
                    file: executable,
                    image,
                },
                Err(outside) => return Ok(Err(outside)),
            }
        }
        oer_tools_analysis_elf::File::Archive(_) => return Ok(Err(OutsideProfile::NotRv32Object)),
    };
    let contents = file.contents();
    if let Err(outside) = oer_tools_analysis_riscv_program::abi(contents) {
        return Ok(Err(outside));
    }
    let symbols = contents.symbol_count();
    let mut targets = reserved(symbols)?;
    targets.resize_with(symbols, || None);
    let mut sections = reserved(section_count)?;
    sections.resize_with(section_count, || None);
    Ok(Ok(PreparedObject {
        bytes,
        read: file,
        occurrence: None,
        targets,
        sections,
    }))
}
impl<'data> PreparedObject<'data> {
    /// Validate physical table kind, section and index without a name lookup or
    /// interpreting one table's index in another table: none when `symbol`
    /// names no entry of this object's physical table.
    fn selected_symbol(
        &self,
        occurrence: &ObjectId,
        symbol: &SymbolId,
    ) -> Result<Option<RawSymbol<'data>>> {
        let contents = self.read.contents();
        let physical = match symbol.table {
            SymbolTableKind::Static => contents.symbol_table_section(),
            SymbolTableKind::Dynamic => contents.dynamic_symbol_table_section(),
        };
        if symbol.object != *occurrence
            || !physical.is_some_and(|physical| {
                physical.get() != 0 && symbol.table_section as usize == physical.get()
            })
        {
            return Ok(None);
        }
        // Lossless on the 64-bit host (the `compile_error!` above).
        let index = SymbolIndex::new(symbol.index as usize);
        match symbol.table {
            SymbolTableKind::Static => contents.raw_symbol_at(index),
            SymbolTableKind::Dynamic => contents.raw_dynamic_symbol_at(index),
        }
        .map(Some)
        .map_err(elf)
    }

    fn prepare_section(
        &mut self,
        section_index: SectionIndex,
        occurrence: &ObjectId,
        control: &mut Work,
    ) -> Result<std::result::Result<(), FunctionBlock>> {
        if self
            .sections
            .get(section_index.get())
            .is_some_and(Option::is_some)
        {
            return Ok(Ok(()));
        }
        let contents = self.read.contents();
        let table_section = contents.symbol_table_section().map_or(0, SectionIndex::get);
        control.phase(RunPhase::PrepareSection)?;
        // The one relocation section of this section, read as its own
        // table: its physical index and the index of each record.
        let mut relocation_section = None;
        for s in contents.sections() {
            control.checkpoint(1)?;
            if matches!(s.kind, SectionKind::Rel | SectionKind::Rela)
                && s.relocates == Some(section_index)
            {
                if s.links != table_section {
                    return Ok(Err(FunctionBlock::Relocations(
                        RelocationProfile::NonStaticSymbolTable,
                    )));
                }
                if relocation_section.replace(s.index).is_some() {
                    return Ok(Err(FunctionBlock::Relocations(
                        RelocationProfile::SeveralRelocationSections,
                    )));
                }
            }
        }
        let records = match relocation_section {
            Some(section) => contents.relocation_records(section).map_err(elf)?,
            None => Vec::new(),
        };
        for _ in &records {
            control.checkpoint(1)?;
        }
        let count = records.len();
        let mut relocations = Vec::new();
        relocations
            .try_reserve_exact(count)
            .map_err(|_| Error::new(ErrorCode::ResourceLimited, "relocation allocation refused"))?;
        let origin = self.read.origin(section_index)?;
        for record in &records {
            control.checkpoint(1)?;
            let relocation = &record.relocation;
            // A record with `r_sym = 0` (notably RELAX/ALIGN) keeps the
            // physical null-symbol index.
            let target = match relocation.target {
                Target::Symbol(index) => index.get(),
                Target::Absolute => 0,
                Target::Section(_) | Target::Other => {
                    return Ok(Err(FunctionBlock::Relocations(
                        RelocationProfile::NonSymbolTarget,
                    )));
                }
            };
            let slot = self
                .targets
                .get_mut(target)
                .ok_or_else(|| malformed("relocation target outside symbol table"))?;
            let target_info = if let Some(existing) = slot {
                existing.clone()
            } else {
                let symbol_id = SymbolId {
                    object: occurrence.clone(),
                    table: SymbolTableKind::Static,
                    table_section: table_section as u32,
                    index: target as u64,
                };
                // The reader refused a file whose entry 0 is not the null
                // symbol.
                let target_info = if target == 0 {
                    ReferenceTarget {
                        symbol: symbol_id,
                        name: Vec::new(),
                        section: None,
                        offset: 0,
                        binding: 0,
                        definition: SymbolDefinition::Null,
                        symbol_type: 0,
                    }
                } else {
                    let symbol = contents
                        .raw_symbol_at(SymbolIndex::new(target))
                        .map_err(elf)?;
                    let name = symbol
                        .name
                        .ok_or_else(|| malformed("relocation target name unreadable"))?;
                    if name.len() > 4096 {
                        return Err(Error::new(
                            ErrorCode::ResourceLimited,
                            "reference name exceeds 4096 bytes",
                        ));
                    }
                    let mut owned_name = reserved(name.len())?;
                    owned_name.extend_from_slice(name);
                    ReferenceTarget {
                        symbol: symbol_id,
                        name: owned_name,
                        section: target_section(symbol.place),
                        offset: symbol.value,
                        binding: symbol.binding,
                        definition: target_definition(symbol.place),
                        symbol_type: symbol.symbol_type,
                    }
                };
                let shared = std::sync::Arc::new(target_info);
                *slot = Some(shared.clone());
                shared
            };
            relocations.push(FunctionRelocation {
                // `records` is empty without a relocation section.
                section: relocation_section.map_or(0, |section| section.get() as u32),
                index: record.index as u64,
                // `r_offset`: the place in an object, the address in an image.
                offset: origin
                    .checked_add(relocation.offset)
                    .ok_or_else(|| malformed("relocation address overflow"))?,
                relocation_type: relocation.r_type,
                addend: (!relocation.implicit_addend).then_some(relocation.addend),
                target: target_info,
            });
        }
        control.checkpoint(
            (count as u64).saturating_mul(u64::from(usize::BITS - count.leading_zeros())),
        )?;
        relocations.sort_unstable_by_key(|r| (r.offset, r.section, r.index));
        let Ok(mappings) = oer_tools_analysis_riscv_program::mapping::data_ranges(
            contents,
            section_index,
            origin,
            control,
        )?
        else {
            return Ok(Err(FunctionBlock::MappingIsa));
        };
        let slot = self
            .sections
            .get_mut(section_index.get())
            .ok_or_else(|| malformed("section index outside the section table"))?;
        *slot = Some(PreparedSection {
            relocations,
            mappings,
        });
        Ok(Ok(()))
    }

    /// The object's bytes, verified against its payload identity, for
    /// readers of further facts of the same file.
    pub fn bytes(&self) -> &'data [u8] {
        self.bytes
    }

    /// The object's contents as it was read once, for readers of its
    /// further facts (its declared architecture).
    pub fn contents(&self) -> &oer_tools_analysis_elf::Contents<'data> {
        self.read.contents()
    }

    /// The kind the object was read as.
    pub fn kind(&self) -> PreparedKind {
        match self.read {
            Read::Object(_) => PreparedKind::Object,
            Read::Executable { .. } => PreparedKind::Executable,
        }
    }

    /// The function `symbol` defines, over its declared size. A fact of the
    /// function, its section or its object that blocks its analysis is the
    /// inner refusal, and `consume` does not run.
    pub fn with_function<T>(
        &mut self,
        symbol: &SymbolId,
        control: &mut Work,
        consume: impl FnOnce(FunctionView<'_>, &mut Work) -> Result<T>,
    ) -> Result<std::result::Result<T, FunctionBlock>> {
        let occurrence = &symbol.object;
        // INVARIANT: a prepared object serves the functions of the one
        // occurrence its caller prepared it for. Removed by the
        // selected-function token the prepared object issues per symbol.
        if self.occurrence.as_ref().is_some_and(|id| id != occurrence) {
            return Err(invariant("prepared object belongs to another occurrence"));
        }
        self.occurrence = Some(occurrence.clone());
        // INVARIANT: the selection hands over a symbol of this object's
        // physical table, which the inventory read. Removed by the
        // selected-function token the prepared object issues per symbol.
        let symbol = self
            .selected_symbol(occurrence, symbol)?
            .ok_or_else(|| invariant("symbol belongs to another object or physical table"))?;
        let (section_index, offset) = match symbol.place {
            Place::InSection { section, offset } => (section, offset),
            // The selection takes a symbol by the section its header names:
            // a value that is no address in it is the function's own fact.
            Place::ThreadLocal { .. } | Place::Outside { .. } => {
                return Ok(Err(FunctionBlock::ExtentOutsideSection));
            }
            // INVARIANT: the selection chose the symbol by its executable
            // section. Removed by the selected-function token.
            Place::Absolute | Place::Common | Place::Undefined => {
                return Err(invariant("function symbol has no defined section"));
            }
        };
        if symbol.size == 0 {
            return Ok(Err(FunctionBlock::UnknownExtent));
        }
        let origin = self.read.origin(section_index)?;
        let extent = CodeRange {
            start: origin
                .checked_add(offset)
                .ok_or_else(|| malformed("function address overflow"))?,
            length: symbol.size,
        };
        let section = self.read.contents().section(section_index).map_err(elf)?;
        if !section.executable {
            // INVARIANT: as above. Removed by the selected-function token.
            return Err(invariant("function selection is not in executable code"));
        }
        // A saturated end lies past every section's end, so it leaves its
        // section as an overflowing one would.
        let end = extent.start.saturating_add(extent.length);
        if !extent.start.is_multiple_of(2)
            || extent.length == 0
            || extent.start < origin
            || origin
                .checked_add(section.size)
                .is_none_or(|limit| end > limit)
        {
            return Ok(Err(FunctionBlock::ExtentOutsideSection));
        }
        if let Err(block) = self.prepare_section(section_index, occurrence, control)? {
            return Ok(Err(block));
        }
        // `origin <= start <= end`, both inside the section (checked
        // above); lossless on the 64-bit host (the `compile_error!` above).
        let Some(code) = section
            .data
            .get((extent.start - origin) as usize..(end - origin) as usize)
        else {
            return Ok(Err(FunctionBlock::NoFileBytes));
        };
        let image = match &self.read {
            Read::Executable { image, .. } => {
                image.code(
                    Address::of_field("function start", extent.start)?,
                    code,
                    control,
                )?;
                Some(image)
            }
            Read::Object(_) => None,
        };
        let prepared = self
            .sections
            .get(section_index.get())
            .and_then(Option::as_ref)
            .ok_or_else(|| invariant("prepared section missing"))?;
        control.phase(RunPhase::AnalyzeFunction)?;
        consume(
            FunctionView {
                start: self.read.start(extent.start)?,
                length: extent.length,
                image: image.map(|v| v as &dyn ImageMemory),
                section: section_index.get() as u32,
                code,
                relocations: &prepared.relocations,
                data_ranges: &prepared.mappings.ranges,
            },
            control,
        )
        .map(Ok)
    }
}

/// The section a relocation target names as its home: the one it lies in,
/// none where its value is no address in a section.
fn target_section(place: Place) -> Option<u32> {
    match place {
        Place::InSection { section, .. } => Some(section.get() as u32),
        Place::ThreadLocal { .. }
        | Place::Outside { .. }
        | Place::Absolute
        | Place::Common
        | Place::Undefined => None,
    }
}

/// How a relocation target is defined: a thread-local offset and a value
/// below its section are neither a place in a section nor an absolute
/// address, so `Other`.
fn target_definition(place: Place) -> SymbolDefinition {
    match place {
        Place::Undefined => SymbolDefinition::Undefined,
        Place::Common => SymbolDefinition::Common,
        Place::Absolute => SymbolDefinition::Absolute,
        Place::InSection { .. } => SymbolDefinition::Section,
        Place::ThreadLocal { .. } | Place::Outside { .. } => SymbolDefinition::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_with_no_address_in_a_section_is_other_and_has_no_section() {
        for place in [
            Place::ThreadLocal {
                section: SectionIndex::new(3),
                offset: 0x10,
            },
            Place::Outside {
                section: SectionIndex::new(3),
                value: 0,
            },
        ] {
            assert_eq!(
                (target_section(place), target_definition(place)),
                (None, SymbolDefinition::Other),
                "{place:?}"
            );
        }
        let in_section = Place::InSection {
            section: SectionIndex::new(3),
            offset: 4,
        };
        assert_eq!(
            (target_section(in_section), target_definition(in_section)),
            (Some(3), SymbolDefinition::Section)
        );
        assert_eq!(
            target_definition(Place::Absolute),
            SymbolDefinition::Absolute
        );
        assert_eq!(target_section(Place::Absolute), None);
    }
}

#[path = "data.rs"]
mod data;
pub use data::DataView;
