//! Borrowed ELF function views; no linker or ISA semantics.
use object::{Object, ObjectSection, ObjectSymbol, ObjectSymbolTable};
use oer_tools_analysis_blobray_domain::*;
use oer_tools_analysis_riscv_model::*;

pub struct FunctionView<'a> {
    pub abi: RiscvAbi,
    pub address_space: CodeAddressSpace,
    pub image: Option<&'a dyn ImageMemory>,
    pub section: u32,
    pub extent: CodeRange,
    pub code: &'a [u8],
    pub relocations: &'a [FunctionRelocation],
    pub data_ranges: &'a [CodeRange],
}
fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}
fn parse(error: object::Error) -> Error {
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
pub struct PreparedObject<'a, 'm> {
    /// The verified bytes the views below read.
    bytes: &'a [u8],
    file: object::File<'a>,
    /// The same bytes through the repository's ELF view, for the static
    /// image and mapping-symbol readers of `oer-tools-analysis-riscv-program`.
    elf: oer_tools_analysis_elf::Elf<'a>,
    occurrence: Option<ObjectId>,
    image: Option<oer_tools_analysis_riscv_program::ProgramView<'a>>,
    abi: RiscvAbi,
    memory: &'m WorkingMemory,
    targets: Vec<Option<std::sync::Arc<ReferenceTarget>>>,
    target_capacity: Vec<MemoryReservation<'m>>,
    sections: Vec<Option<PreparedSection<'m>>>,
    _capacity: MemoryReservation<'m>,
}
struct PreparedSection<'a> {
    relocations: Vec<FunctionRelocation>,
    mappings: oer_tools_analysis_riscv_program::mapping::DataRanges<'a>,
    _capacity: MemoryReservation<'a>,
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
/// A linked image's sections inside `read_only` hold constants whatever
/// their flags say ([`ReadOnlyWindow`]). An object outside the profile is
/// the inner refusal, and `consume` does not run.
pub fn with_prepared_object<T>(
    source: &dyn ByteSource,
    payload: &ArtifactId,
    read_only: &[ReadOnlyWindow],
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
    consume: impl FnOnce(&mut PreparedObject<'_, '_>, &mut dyn RunControl) -> Result<T>,
) -> Result<std::result::Result<T, OutsideProfile>> {
    control.phase(RunPhase::PrepareObject)?;
    // Lossless on the 64-bit host (the `compile_error!` above).
    let mut bytes = memory.bytes(source.len() as usize, control.position())?;
    source.read_at(0, &mut bytes, control)?;
    match prepare_captured(&bytes, payload, read_only, memory, control)? {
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
    read_only: &[ReadOnlyWindow],
    memory: &'a WorkingMemory,
    control: &mut dyn RunControl,
) -> Result<std::result::Result<PreparedObject<'a, 'a>, OutsideProfile>> {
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
    let file = object::File::parse(bytes).map_err(parse)?;
    let view = oer_tools_analysis_elf::Elf::parse(bytes)
        .map_err(|e| Error::new(ErrorCode::Integrity, e.to_string()))?;
    if file.is_64()
        || !file.is_little_endian()
        || file.architecture() != object::Architecture::Riscv32
        || !matches!(
            file.kind(),
            object::ObjectKind::Relocatable | object::ObjectKind::Executable
        )
    {
        return Ok(Err(OutsideProfile::NotRv32Object));
    }
    let object::File::Elf32(elf) = &file else {
        unreachable!()
    };
    use object::read::elf::SectionHeader;
    let mut static_tables = 0;
    let mut dynamic_tables = 0;
    for header in elf.elf_section_table().iter() {
        control.checkpoint(1)?;
        match header.sh_type(elf.endian()) {
            object::elf::SHT_SYMTAB => static_tables += 1,
            object::elf::SHT_DYNSYM => dynamic_tables += 1,
            _ => {}
        }
    }
    if static_tables > 1 || dynamic_tables > 1 {
        // The ELF gABI allows one section of each symbol table type.
        return Err(malformed("ambiguous physical symbol tables"));
    }
    let image = if file.kind() == object::ObjectKind::Executable {
        match oer_tools_analysis_riscv_program::ProgramView::new(
            bytes, &view, read_only, memory, control,
        )? {
            Ok(image) => Some(image),
            Err(outside) => return Ok(Err(outside)),
        }
    } else {
        None
    };
    let abi = match oer_tools_analysis_riscv_program::abi(&view) {
        Ok(abi) => abi,
        Err(outside) => return Ok(Err(outside)),
    };
    let object::File::Elf32(elf) = &file else {
        unreachable!()
    };
    let symbols = elf.elf_symbol_table().symbols().len();
    let section_count = elf.elf_section_table().len();
    // A saturated amount is more than any working memory: the reservation
    // refuses it as a spent budget.
    let _capacity = memory.reserve(
        (symbols as u64)
            .saturating_mul(
                (std::mem::size_of::<Option<std::sync::Arc<ReferenceTarget>>>()
                    + 2 * std::mem::size_of::<MemoryReservation<'_>>()) as u64,
            )
            .saturating_add(
                (section_count as u64)
                    .saturating_mul(std::mem::size_of::<Option<PreparedSection<'_>>>() as u64),
            ),
        control.position(),
    )?;
    let mut targets = reserved(symbols)?;
    targets.resize_with(symbols, || None);
    let mut sections = reserved(section_count)?;
    sections.resize_with(section_count, || None);
    let target_capacity = reserved(symbols.saturating_mul(2))?;
    Ok(Ok(PreparedObject {
        bytes,
        file,
        elf: view,
        occurrence: None,
        image,
        abi,
        memory,
        targets,
        target_capacity,
        sections,
        _capacity,
    }))
}
impl<'data> PreparedObject<'data, '_> {
    /// Exact executable bytes for an ISA consumer; no instruction semantics here.
    pub fn executable_bytes(
        &self,
        address: u32,
        length: u8,
        c: &mut dyn RunControl,
    ) -> Result<&[u8]> {
        self.image
            .as_ref()
            .ok_or_else(|| invalid("executable bytes require a linked image"))?
            .executable_bytes(address, length, c)
    }

    /// Validate physical table kind, section and index without a name lookup or
    /// interpreting one table's index in another table: none when `symbol`
    /// names no entry of this object's physical table.
    fn selected_symbol(
        &self,
        occurrence: &ObjectId,
        symbol: &SymbolId,
    ) -> Result<Option<object::Symbol<'data, '_>>> {
        let object::File::Elf32(elf) = &self.file else {
            unreachable!()
        };
        let (physical, table) = match symbol.table {
            SymbolTableKind::Static => (elf.elf_symbol_table().section(), self.file.symbol_table()),
            SymbolTableKind::Dynamic => (
                elf.elf_dynamic_symbol_table().section(),
                self.file.dynamic_symbol_table(),
            ),
        };
        let Some(table) = table.filter(|_| {
            symbol.object == *occurrence
                && physical.0 != 0
                && symbol.table_section as usize == physical.0
        }) else {
            return Ok(None);
        };
        table
            // Lossless on the 64-bit host (the `compile_error!` above).
            .symbol_by_index(object::SymbolIndex(symbol.index as usize))
            .map(Some)
            .map_err(parse)
    }

    fn prepare_section(
        &mut self,
        section_index: object::SectionIndex,
        occurrence: &ObjectId,
        control: &mut dyn RunControl,
    ) -> Result<std::result::Result<(), FunctionBlock>> {
        let file = &self.file;
        let memory = self.memory;
        let section = file.section_by_index(section_index).map_err(parse)?;
        let object::File::Elf32(elf) = file else {
            unreachable!()
        };
        let table_section = elf.elf_symbol_table().section().0 as u32;
        if self.sections[section_index.0].is_none() {
            control.phase(RunPhase::PrepareSection)?;
            let mut count = 0usize;
            for _ in section.relocations() {
                control.checkpoint(1)?;
                // An iterator yields fewer than `usize::MAX` items.
                count = count.saturating_add(1);
            }
            // A saturated amount is more than any working memory: the
            // reservation refuses it as a spent budget.
            let amount =
                (count as u64).saturating_mul(std::mem::size_of::<FunctionRelocation>() as u64);
            let _metadata = memory.reserve(amount, control.position())?;
            let mut relocations = Vec::new();
            relocations.try_reserve_exact(count).map_err(|_| {
                Error::new(ErrorCode::ResourceLimited, "relocation allocation refused")
            })?;
            // Preserve the physical relocation section and record index, not a virtual address.
            let mut relocation_section = None;
            for s in file.sections() {
                control.checkpoint(1)?;
                if let object::SectionFlags::Elf { .. } = s.flags() {
                    // Raw ELF32 sh_info/sh_link preserve table identity without ISA interpretation.
                    let object::File::Elf32(elf) = &file else {
                        unreachable!()
                    };
                    use object::read::elf::SectionHeader;
                    let header = elf.elf_section_table().section(s.index()).map_err(parse)?;
                    let hdr = (
                        header.sh_type(elf.endian()),
                        header.sh_link(elf.endian()),
                        header.sh_info(elf.endian()),
                    );
                    if matches!(hdr.0, object::elf::SHT_RELA | object::elf::SHT_REL)
                        && hdr.2 == section_index.0 as u32
                    {
                        if hdr.1 != table_section {
                            return Ok(Err(FunctionBlock::Relocations(
                                RelocationProfile::NonStaticSymbolTable,
                            )));
                        }
                        if relocation_section
                            .replace((s.index().0 as u32, hdr.0))
                            .is_some()
                        {
                            return Ok(Err(FunctionBlock::Relocations(
                                RelocationProfile::SeveralRelocationSections,
                            )));
                        }
                    }
                }
            }
            for (index, (offset, relocation)) in section.relocations().enumerate() {
                control.checkpoint(1)?;
                // ELF relocations with r_sym=0 (notably RELAX/ALIGN) are exposed
                // by object as Absolute. Keep the physical null-symbol index.
                let target = match relocation.target() {
                    object::RelocationTarget::Symbol(index) => index,
                    object::RelocationTarget::Absolute => object::SymbolIndex(0),
                    _ => {
                        return Ok(Err(FunctionBlock::Relocations(
                            RelocationProfile::NonSymbolTarget,
                        )));
                    }
                };
                if target.0 >= self.targets.len() {
                    return Err(malformed("relocation target outside symbol table"));
                }
                let target_info = if let Some(existing) = &self.targets[target.0] {
                    existing.clone()
                } else {
                    let charge = memory.reserve(
                        (std::mem::size_of::<ReferenceTarget>()
                            + 2 * std::mem::size_of::<usize>()
                            + 64) as u64,
                        control.position(),
                    )?;
                    let symbol_id = SymbolId {
                        object: occurrence.clone(),
                        table: SymbolTableKind::Static,
                        table_section,
                        index: target.0 as u64,
                    };
                    let target_info = if target.0 == 0 {
                        use object::read::elf::Sym;
                        let zero = elf
                            .elf_symbol_table()
                            .symbols()
                            .first()
                            .ok_or_else(|| malformed("missing ELF null symbol"))?;
                        if zero.st_name(elf.endian()) != 0
                            || zero.st_value(elf.endian()) != 0
                            || zero.st_size(elf.endian()) != 0
                            || zero.st_info().0 != 0
                            || zero.st_other().0 != 0
                            || zero.st_shndx(elf.endian()).0 != 0
                        {
                            return Err(malformed("invalid ELF null symbol"));
                        }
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
                        let symbol = file.symbol_by_index(target).map_err(parse)?;
                        let name = symbol.name_bytes().map_err(parse)?;
                        if name.len() > 4096 {
                            return Err(Error::new(
                                ErrorCode::ResourceLimited,
                                "reference name exceeds 4096 bytes",
                            ));
                        }
                        let charge = memory.reserve(name.len() as u64, control.position())?;
                        self.target_capacity.push(charge);
                        let mut owned_name = reserved(name.len())?;
                        owned_name.extend_from_slice(name);
                        ReferenceTarget {
                            symbol: symbol_id,
                            name: owned_name,
                            section: symbol.section_index().map(|s| s.0 as u32),
                            offset: symbol.address(),
                            binding: match symbol.flags() {
                                object::SymbolFlags::Elf { st_info, .. } => st_info.st_bind().0,
                                _ => 0,
                            },
                            definition: match symbol.section() {
                                object::SymbolSection::Undefined => SymbolDefinition::Undefined,
                                object::SymbolSection::Common => SymbolDefinition::Common,
                                object::SymbolSection::Absolute => SymbolDefinition::Absolute,
                                object::SymbolSection::Section(_) => SymbolDefinition::Section,
                                _ => SymbolDefinition::Other,
                            },
                            symbol_type: match symbol.flags() {
                                object::SymbolFlags::Elf { st_info, .. } => st_info.st_type().0,
                                _ => 0,
                            },
                        }
                    };
                    let shared = std::sync::Arc::new(target_info);
                    self.targets[target.0] = Some(shared.clone());
                    self.target_capacity.push(charge);
                    shared
                };
                // INVARIANT: `object` reads an ELF file's relocations with
                // ELF flags, from the one section whose `sh_info` names this
                // one. Removed by reading the relocation entries from that
                // section's raw ELF32 table, which gives both at once.
                let object::RelocationFlags::Elf { r_type } = relocation.flags() else {
                    return Err(invariant("non-ELF relocation"));
                };
                let (rel_section, kind) =
                    // INVARIANT: as above.
                    relocation_section.ok_or_else(|| invariant("relocation section missing"))?;
                relocations.push(FunctionRelocation {
                    section: rel_section,
                    index: index as u64,
                    offset,
                    relocation_type: r_type.0,
                    addend: if kind == object::elf::SHT_RELA {
                        Some(relocation.addend())
                    } else {
                        None
                    },
                    target: target_info,
                });
            }
            control.checkpoint(
                (count as u64).saturating_mul(u64::from(usize::BITS - count.leading_zeros())),
            )?;
            relocations.sort_unstable_by_key(|r| (r.offset, r.section, r.index));
            let Ok(mappings) = oer_tools_analysis_riscv_program::mapping::data_ranges(
                &self.elf,
                section_index.0,
                memory,
                control,
            )?
            else {
                return Ok(Err(FunctionBlock::MappingIsa));
            };
            self.sections[section_index.0] = Some(PreparedSection {
                relocations,
                mappings,
                _capacity: _metadata,
            });
        }
        Ok(Ok(()))
    }

    /// The object's bytes, verified against its payload identity, for
    /// readers of further facts of the same file.
    pub fn bytes(&self) -> &'data [u8] {
        self.bytes
    }

    /// The function `symbol` defines, over its declared size. A fact of the
    /// function, its section or its object that blocks its analysis is the
    /// inner refusal, and `consume` does not run.
    pub fn with_function<T>(
        &mut self,
        symbol: &SymbolId,
        control: &mut dyn RunControl,
        consume: impl FnOnce(FunctionView<'_>, &mut dyn RunControl) -> Result<T>,
    ) -> Result<std::result::Result<T, FunctionBlock>> {
        let occurrence = &symbol.object;
        // INVARIANT: a prepared object serves the functions of the one
        // occurrence its caller prepared it for. Removed by the
        // selected-function token the prepared object issues per symbol.
        if self.occurrence.as_ref().is_some_and(|id| id != occurrence) {
            return Err(invariant("prepared object belongs to another occurrence"));
        }
        self.occurrence = Some(occurrence.clone());
        let file = &self.file;
        // INVARIANT: the selection hands over a symbol of this object's
        // physical table, which the inventory read. Removed by the
        // selected-function token the prepared object issues per symbol.
        let symbol = self
            .selected_symbol(occurrence, symbol)?
            .ok_or_else(|| invariant("symbol belongs to another object or physical table"))?;
        // INVARIANT: the selection chose the symbol by its executable
        // section. Removed by the selected-function token.
        let section_index = symbol
            .section_index()
            .ok_or_else(|| invariant("function symbol has no defined section"))?;
        if symbol.size() == 0 {
            return Ok(Err(FunctionBlock::UnknownExtent));
        }
        let extent = CodeRange {
            start: symbol.address(),
            length: symbol.size(),
        };
        let section = file.section_by_index(section_index).map_err(parse)?;
        if !matches!(section.flags(), object::SectionFlags::Elf { sh_flags, .. } if sh_flags.intersects(object::elf::SHF_EXECINSTR))
        {
            // INVARIANT: as above. Removed by the selected-function token.
            return Err(invariant("function selection is not in executable code"));
        }
        // A saturated end lies past every section's end, so it leaves its
        // section as an overflowing one would.
        let end = extent.start.saturating_add(extent.length);
        if !extent.start.is_multiple_of(2)
            || extent.length == 0
            || extent.start < section.address()
            || section
                .address()
                .checked_add(section.size())
                .is_none_or(|limit| end > limit)
        {
            return Ok(Err(FunctionBlock::ExtentOutsideSection));
        }
        if let Err(block) = self.prepare_section(section_index, occurrence, control)? {
            return Ok(Err(block));
        }
        let section = self.file.section_by_index(section_index).map_err(parse)?;
        let image = &self.image;
        let data = section.data().map_err(parse)?;
        // `start <= end`, both inside the section (checked above); lossless
        // on the 64-bit host (the `compile_error!` above).
        let Some(code) = data
            .get((extent.start - section.address()) as usize..(end - section.address()) as usize)
        else {
            return Ok(Err(FunctionBlock::NoFileBytes));
        };
        if let Some(image) = &image {
            image.code(extent.start, code, control)?;
        }
        let prepared = self.sections[section_index.0].as_ref().unwrap();
        control.phase(RunPhase::AnalyzeFunction)?;
        consume(
            FunctionView {
                abi: self.abi,
                address_space: if image.is_some() {
                    CodeAddressSpace::Image
                } else {
                    CodeAddressSpace::Section
                },
                image: image.as_ref().map(|v| v as &dyn ImageMemory),
                section: section_index.0 as u32,
                extent,
                code,
                relocations: &prepared.relocations,
                data_ranges: &prepared.mappings.ranges,
            },
            control,
        )
        .map(Ok)
    }
}

#[path = "data.rs"]
mod data;
pub use data::DataView;
