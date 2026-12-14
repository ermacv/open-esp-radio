//! ELF records are emitted synchronously from the one reading of the
//! payload; no symbol accumulator.
use super::*;
use crate::meter::Meter;
use oer_tools_analysis_elf::{Contents, Place, SectionIndex, SymbolTable};

/// The profile of an inspected file, by the header its inventory keeps.
///
/// # Errors
///
/// [`OutsideProfile::NotRv32Object`]: another class, byte order or machine.
pub fn profile(
    elf: &ElfInventory,
) -> std::result::Result<oer_tools_analysis_riscv_program::rv32::Rv32, OutsideProfile> {
    oer_tools_analysis_riscv_program::rv32::profile(&oer_tools_analysis_elf::Header {
        bits: elf.bits,
        little_endian: elf.little_endian,
        machine: elf.machine,
    })
}

/// Unknown payloads only need a prefix and streaming hash. An ELF payload
/// is read whole, once, by the ELF reading.
pub fn inspect_source(
    source: &dyn ByteSource,
    object: &ObjectId,
    control: &mut Work,
    sink: &mut dyn ElfSink,
) -> Result<(ArtifactId, Option<ElfInventory>)> {
    control.phase(RunPhase::ReadCaptured)?;
    let content = hash_source(source, control)?;
    let mut prefix = [0; 16];
    let count = source.len().min(prefix.len() as u64) as usize;
    source.read_at(0, &mut prefix[..count], control)?;
    let elf = if prefix.starts_with(b"\x7fELF") {
        let bytes = read_scratch(source, control)?;
        inspect_payload(&bytes, object, control, sink)?
    } else {
        inspect_payload(&prefix[..count], object, control, sink)?
    };
    Ok((content, elf))
}

/// The two kinds the reading gives an ELF payload.
enum Read<'data> {
    Object(oer_tools_analysis_elf::Object<'data>),
    Executable(oer_tools_analysis_elf::Executable<'data>),
}

/// Inspect a single admitted ELF payload. Returned header has empty record
/// lists; every record and diagnostic is delivered through the sink before
/// returning. A payload the reading refuses gives one diagnostic, carrying
/// the refusal, and no records.
pub fn inspect_payload(
    bytes: &[u8],
    object: &ObjectId,
    control: &mut Work,
    sink: &mut dyn ElfSink,
) -> Result<Option<ElfInventory>> {
    control.phase(RunPhase::Elf)?;
    let meter = Meter::new(control);
    if !bytes.starts_with(b"\x7fELF") {
        emit(
            sink,
            &meter,
            &diagnostic(
                DiagnosticCode::UnsupportedFormat,
                "object",
                "payload is not a readable ELF32/ELF64 object; original bytes retained",
            ),
        )?;
        return meter.finish(Ok(None));
    }
    let read = match oer_tools_analysis_elf::File::read(bytes) {
        Ok(oer_tools_analysis_elf::File::Object(file)) => Read::Object(file),
        Ok(oer_tools_analysis_elf::File::Executable(file)) => Read::Executable(file),
        Ok(oer_tools_analysis_elf::File::Archive(_)) => {
            emit(
                sink,
                &meter,
                &diagnostic(
                    DiagnosticCode::UnsupportedFormat,
                    "object",
                    "an archive where an ELF object was expected",
                ),
            )?;
            return meter.finish(Ok(None));
        }
        Err(error) => {
            let code = match error {
                oer_tools_analysis_elf::Error::OtherKind(_) => DiagnosticCode::UnsupportedFormat,
                oer_tools_analysis_elf::Error::Refused(_) => DiagnosticCode::MalformedObject,
            };
            emit(sink, &meter, &diagnostic(code, "object", error))?;
            return meter.finish(Ok(None));
        }
    };
    let records = records(&read, object, sink, &meter);
    meter.finish(records).map(Some)
}

/// Every section and symbol of `read`, emitted; the inventory's header.
fn records(
    read: &Read<'_>,
    object: &ObjectId,
    sink: &mut dyn ElfSink,
    meter: &Meter<'_>,
) -> Result<ElfInventory> {
    let (contents, kind) = match read {
        Read::Object(file) => (file.contents(), ElfKind::Object),
        Read::Executable(file) => (file.contents(), ElfKind::Executable),
    };
    let header = contents.header();
    for section in contents.sections() {
        let mut position = meter.position();
        position.table = Some(section.index.get() as u64);
        position.entry = None;
        meter.set_position(position);
        meter.checkpoint(1)?;
        let address = match read {
            Read::Object(_) => None,
            Read::Executable(file) => Some(file.section(section.index).map_err(integrity)?.address),
        };
        emit_section(
            sink,
            meter,
            &SectionRecord {
                index: index(section.index)?,
                name: Some(meter.copy(section.name.as_bytes())?),
                section_type: section.kind.raw(),
                flags: section.flags,
                address,
                size: section.size,
            },
        )?;
    }
    for (table, kind, physical) in [
        (
            SymbolTable::Static,
            SymbolTableKind::Static,
            contents.symbol_table_section(),
        ),
        (
            SymbolTable::Dynamic,
            SymbolTableKind::Dynamic,
            contents.dynamic_symbol_table_section(),
        ),
    ] {
        let Some(physical) = physical else {
            continue;
        };
        symbols(contents, table, kind, index(physical)?, object, sink, meter)?;
    }
    Ok(ElfInventory {
        bits: header.bits,
        little_endian: header.little_endian,
        machine: header.machine,
        kind,
        sections: Vec::new(),
        symbols: Vec::new(),
    })
}

/// Every entry of `table`, whose section is `physical`, emitted.
fn symbols(
    contents: &Contents<'_>,
    table: SymbolTable,
    kind: SymbolTableKind,
    physical: u32,
    object: &ObjectId,
    sink: &mut dyn ElfSink,
    meter: &Meter<'_>,
) -> Result<()> {
    for symbol in contents.raw_symbols_of(table) {
        let mut position = meter.position();
        position.table = Some(u64::from(physical));
        position.entry = Some(symbol.index.get() as u64);
        meter.set_position(position);
        meter.checkpoint(1)?;
        let name = match symbol.name {
            Some(name) => Some(meter.copy(name)?),
            None => {
                emit(
                    sink,
                    meter,
                    &diagnostic(
                        DiagnosticCode::MalformedName,
                        format!("section {physical} symbol {}", symbol.index),
                        "symbol name unreadable",
                    ),
                )?;
                None
            }
        };
        emit_symbol(
            sink,
            meter,
            &SymbolRecord {
                id: SymbolId {
                    object: object.clone(),
                    table: kind,
                    table_section: physical,
                    index: symbol.index.get() as u64,
                },
                name,
                value: symbol.value,
                size: symbol.size,
                binding: symbol.binding,
                symbol_type: symbol.symbol_type,
                place: match symbol.place {
                    Place::InSection { section, .. } => SymbolPlace::InSection {
                        section: index(section)?,
                    },
                    Place::ThreadLocal { section, .. } => SymbolPlace::ThreadLocal {
                        section: index(section)?,
                    },
                    Place::Outside { section, .. } => SymbolPlace::Outside {
                        section: index(section)?,
                    },
                    Place::Absolute => SymbolPlace::Absolute,
                    Place::Common => SymbolPlace::Common,
                    Place::Undefined => SymbolPlace::Undefined,
                },
            },
        )?;
    }
    Ok(())
}

/// A section index as a record holds it: ELF's indices are at most 32 bits.
fn index(value: SectionIndex) -> Result<u32> {
    u32::try_from(value.get()).map_err(|_| integrity("section index beyond 32 bits"))
}

fn integrity(error: impl ToString) -> Error {
    Error::new(ErrorCode::Integrity, error.to_string())
}

fn emit(sink: &mut dyn ElfSink, meter: &Meter<'_>, value: &Diagnostic) -> Result<()> {
    meter.with_control(|control| sink.diagnostic(value, control))
}
fn emit_section(sink: &mut dyn ElfSink, meter: &Meter<'_>, value: &SectionRecord) -> Result<()> {
    meter.with_control(|control| sink.section(value, control))
}
fn emit_symbol(sink: &mut dyn ElfSink, meter: &Meter<'_>, value: &SymbolRecord) -> Result<()> {
    meter.with_control(|control| sink.symbol(value, control))
}
