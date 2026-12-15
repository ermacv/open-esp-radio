//! Symbol tables and read-only strings of captured inputs.
//!
//! These views replace extracting archive members and running `nm` or
//! `strings` on input objects: the bytes stay inside the process.
use crate::in_process::Executable;
use oer_portable_address_space::Offset;
use oer_tools_analysis_blobray_domain::{
    ArtifactInventory, ElfInventory, LibraryFunction, SectionRecord,
};
use oer_tools_analysis_elf::classify::SectionFlags;
use oer_tools_analysis_elf::{SectionKind, SymbolKind};
use oer_tools_analysis_riscv_model::{Error, ErrorCode, FunctionRecord, ObjectId, Result, Work};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

/// The shortest run `strings` reports, as binutils `strings` does by default.
pub const MIN_STRING: NonZeroUsize = match NonZeroUsize::new(4) {
    Some(minimum) => minimum,
    None => panic!("the shortest reported string has a byte"),
};

/// One defined function or data symbol.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolRow {
    /// Position of the input among the requested inputs.
    pub input: u64,
    /// The archive member, or `None` for a standalone ELF.
    pub member: Option<String>,
    /// The defining section's name, when the section table names it.
    pub section: Option<String>,
    pub address: u64,
    pub size: u64,
    /// `function` or `object`.
    pub kind: String,
    /// `local`, `global` or `weak`.
    pub binding: String,
    pub name: String,
    /// `ROLE[member]::name`, the form the provenance checks print when the
    /// input's role is the pinned artifact's id.
    pub citation: String,
}

/// Whether `name` matches `pattern`: a pattern with `*` matches the whole name
/// with `*` standing for any run of characters; one without `*` matches any
/// name containing it.
pub fn matches(pattern: &str, name: &str) -> bool {
    if !pattern.contains('*') {
        return name.contains(pattern);
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// Every defined, named function and data symbol of `inventory`, in container
/// and table order, that `pattern` selects (all without one).
pub fn rows(
    input: u64,
    role: &str,
    inventory: &ArtifactInventory,
    pattern: Option<&str>,
) -> Vec<SymbolRow> {
    let mut rows = Vec::new();
    for object in &inventory.objects {
        let Some(elf) = &object.elf else { continue };
        let member = object
            .name
            .as_deref()
            .map(|name| String::from_utf8_lossy(name).into_owned());
        for symbol in &elf.symbols {
            let kind = match SymbolKind::of_type(symbol.symbol_type) {
                SymbolKind::Text => "function",
                SymbolKind::Data => "object",
                _ => continue,
            };
            let Some(name) = symbol.name.as_deref().filter(|name| !name.is_empty()) else {
                continue;
            };
            if !symbol.place.is_defined() {
                continue;
            }
            let name = String::from_utf8_lossy(name).into_owned();
            if pattern.is_some_and(|pattern| !matches(pattern, &name)) {
                continue;
            }
            let binding = match symbol.binding {
                0 => "local",
                1 => "global",
                2 => "weak",
                _ => "other",
            };
            let section = symbol
                .place
                .section()
                .and_then(|index| elf.sections.iter().find(|section| section.index == index))
                .and_then(|section| section.name.as_deref())
                .map(|name| String::from_utf8_lossy(name).into_owned());
            rows.push(SymbolRow {
                input,
                citation: format!("{role}[{}]::{name}", member.as_deref().unwrap_or("")),
                member: member.clone(),
                section,
                address: symbol.value,
                size: symbol.size,
                kind: kind.into(),
                binding: binding.into(),
                name,
            });
        }
    }
    rows
}

/// The sections of `elf` that hold read-only, allocated, non-executable data.
pub fn read_only_data(elf: &ElfInventory) -> impl Iterator<Item = &SectionRecord> {
    elf.sections.iter().filter(|section| {
        SectionKind::of(section.section_type) == SectionKind::Program
            && SectionFlags(section.flags).allocated()
            && !SectionFlags(section.flags).writable()
            && !SectionFlags(section.flags).executable()
            && section.size != 0
    })
}

/// Whether `section`, of read-only data, is one the toolchain marked as
/// NUL-terminated strings (`SHF_STRINGS`), such as `.rodata.str1.4`.
pub fn holds_strings(section: &SectionRecord) -> bool {
    SectionFlags(section.flags).strings()
}

/// Every NUL-terminated run of at least `minimum` text bytes in `bytes`, with
/// its offset. Text is printable ASCII, tab, newline, carriage return and any
/// byte above 0x7f; the rendering escapes everything but printable ASCII, so
/// a non-UTF-8 string stays exact. A run without its terminating NUL at the end
/// of `bytes` is not reported.
pub fn strings(bytes: &[u8], minimum: NonZeroUsize) -> Vec<(u64, String)> {
    let text = |byte: u8| matches!(byte, 0x20..=0x7e | b'\t' | b'\n' | b'\r' | 0x80..=0xff);
    let mut found = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == 0 {
            let run = &bytes[start..index];
            if run.len() >= minimum.get() && run.iter().all(|byte| text(*byte)) {
                found.push((start as u64, escape(run)));
            }
            start = index + 1;
        }
    }
    found
}

/// `bytes` as printable ASCII with `\n`, `\t`, `\r`, `\\`, `\"` and `\xNN`
/// escapes.
pub fn escape(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for byte in bytes {
        match byte {
            b'\n' => text.push_str("\\n"),
            b'\t' => text.push_str("\\t"),
            b'\r' => text.push_str("\\r"),
            b'\\' => text.push_str("\\\\"),
            b'"' => text.push_str("\\\""),
            0x20..=0x7e => text.push(*byte as char),
            other => text.push_str(&format!("\\x{other:02x}")),
        }
    }
    text
}

/// The NUL-terminated text starting at `offset` of `bytes`, escaped, or `None`
/// when it is not text or has no terminator.
pub fn string_at(bytes: &[u8], offset: Offset) -> Option<String> {
    let tail = bytes.get(usize::try_from(offset.get()).ok()?..)?;
    let end = tail.iter().position(|byte| *byte == 0)?;
    let run = &tail[..end];
    run.iter()
        .all(|byte| matches!(byte, 0x20..=0x7e | b'\t' | b'\n' | b'\r' | 0x80..=0xff))
        .then(|| escape(run))
}

#[cfg(test)]
mod tests;

/// One string, by input, archive member, section and section offset.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringRow {
    pub input: u64,
    pub member: Option<String>,
    pub section: Option<String>,
    pub offset: u64,
    /// Escaped text: printable ASCII with `\\n`, `\\t`, `\\r`, `\\\\`, `\\"` and `\\xNN`.
    pub text: String,
}

/// Captured string-section bytes keyed by physical object and section.
pub type StringSections = BTreeMap<(ObjectId, u32), Vec<u8>>;

/// The bytes of every read-only string section (`SHF_STRINGS`) of the
/// objects that define a function `names` names, by object and section.
pub fn string_sections(
    executables: &[Executable],
    names: &[String],
    control: &mut Work,
) -> Result<StringSections> {
    let mut sections = std::collections::BTreeMap::new();
    for executable in executables {
        let inventory = crate::captured::inventory(executable, control)?;
        for object in &inventory.objects {
            let Some(elf) = &object.elf else { continue };
            let defines = elf.symbols.iter().any(|symbol| {
                symbol.place.is_defined()
                    && symbol
                        .name
                        .as_deref()
                        .is_some_and(|name| names.iter().any(|wanted| wanted.as_bytes() == name))
            });
            if !defines {
                continue;
            }
            for section in read_only_data(elf) {
                if holds_strings(section) {
                    let bytes = section_bytes(&object.id, section, executables, control)?;
                    sections.insert((object.id.clone(), section.index), bytes);
                }
            }
        }
    }
    Ok(sections)
}

/// Read-only strings named by this function's local-label relocations, by
/// instruction offset. PCREL low references retain their high label/addend.
pub fn referenced_strings(
    function: &LibraryFunction,
    records: &[FunctionRecord],
    sections: &StringSections,
) -> BTreeMap<u64, Vec<String>> {
    let mut texts: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for record in records {
        let oer_tools_analysis_riscv_model::FunctionRecord::Reference {
            raw,
            target,
            addend,
            ..
        } = record
        else {
            continue;
        };
        let (Some(section), true) = (target.section, target.name.starts_with(b".L")) else {
            continue;
        };
        let Some(bytes) = sections.get(&(function.symbol.object.clone(), section)) else {
            continue;
        };
        // The record's numbers, one step inside: a string past 32 bits is
        // no string of the image.
        let Some(offset) = target
            .offset
            .checked_add_signed(addend.unwrap_or(0))
            .and_then(|offset| Offset::of_field("string offset", offset).ok())
        else {
            continue;
        };
        if let Some(text) = string_at(bytes, offset).filter(|text| !text.is_empty()) {
            texts.entry(raw.offset).or_default().push(text);
        }
    }
    texts
}

/// The complete bytes of `section` of `object`, as its inventory record
/// sizes it, without another inventory pass.
pub fn section_bytes(
    object: &ObjectId,
    section: &oer_tools_analysis_blobray_domain::SectionRecord,
    executables: &[Executable],
    control: &mut Work,
) -> Result<Vec<u8>> {
    let request = oer_tools_analysis_blobray_domain::DataRequest {
        object: object.clone(),
        symbol: None,
        ranges: vec![oer_tools_analysis_blobray_domain::DataSelector::Section {
            section: section.index,
            offset: 0,
            length: section.size,
        }],
    };
    Ok(crate::data::export(&request, executables, control)?.bytes)
}

/// Sized, named function entries for a listing renderer.
pub type ImageFunctions = Vec<(u64, u64, String)>;

/// The sized function symbols of `executable` when it is one little-endian
/// executable image (ET_EXEC), whose transfers carry no relocations to name
/// them. Other inputs are read as their kind and inventoried no further.
pub fn image_symbols(
    executable: &Executable,
    control: &mut Work,
) -> Result<Option<ImageFunctions>> {
    // Decide by reading the input as its kind, so an archive or a
    // relocatable object costs no second inventory pass against the
    // analysis' shared budget.
    match oer_tools_analysis_elf::File::read(executable.bytes()) {
        Ok(oer_tools_analysis_elf::File::Executable(_)) => {}
        Ok(oer_tools_analysis_elf::File::Archive(_) | oer_tools_analysis_elf::File::Object(_)) => {
            return Ok(None);
        }
        // Names are presentation: an input the reader refuses has none, and
        // the analysis that follows reports its refusal.
        Err(_) => return Ok(None),
    }
    let inventory = crate::captured::inventory(executable, control)?;
    let [object] = inventory.objects.as_slice() else {
        return Ok(None);
    };
    let Some(elf) = object.executable() else {
        return Ok(None);
    };
    Ok(Some(
        elf.symbols
            .iter()
            .filter(|symbol| SymbolKind::of_type(symbol.symbol_type) == SymbolKind::Text)
            .filter_map(|symbol| {
                let name = symbol.name.as_deref()?;
                Some((
                    symbol.value,
                    symbol.size,
                    String::from_utf8_lossy(name).into_owned(),
                ))
            })
            .filter(|(_, size, name)| *size != 0 && !name.is_empty())
            .collect(),
    ))
}

/// Strings in the requested read-only sections, in input/member/section order.
pub fn string_rows(
    executables: &[Executable],
    member: Option<&str>,
    minimum: NonZeroUsize,
    control: &mut Work,
) -> Result<Vec<StringRow>> {
    let mut rows = Vec::new();
    let mut member_found = false;
    for (index, executable) in executables.iter().enumerate() {
        let inventory = crate::captured::inventory(executable, control)?;
        for object in &inventory.objects {
            let name = object
                .name
                .as_deref()
                .map(|name| String::from_utf8_lossy(name).into_owned());
            if member
                .as_ref()
                .is_some_and(|wanted| name.as_deref() != Some(*wanted))
            {
                continue;
            }
            member_found = true;
            let Some(elf) = &object.elf else { continue };
            for section in read_only_data(elf) {
                let bytes = section_bytes(&object.id, section, executables, control)?;
                for (offset, text) in strings(&bytes, minimum) {
                    rows.push(StringRow {
                        input: index as u64,
                        member: name.clone(),
                        section: section
                            .name
                            .as_deref()
                            .map(|name| String::from_utf8_lossy(name).into_owned()),
                        offset,
                        text,
                    });
                }
            }
        }
    }
    if let Some(member) = member
        && !member_found
    {
        return Err(Error::new(
            ErrorCode::NotFound,
            format!("--object {member}: no input holds this member"),
        ));
    }
    Ok(rows)
}
