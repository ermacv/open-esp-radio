#![allow(
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]
use object::{
    Architecture, BinaryFormat, Endianness, LittleEndian, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope, elf,
    read::elf::{FileHeader, SectionHeader},
    write::{Object, Symbol, SymbolSection},
};
use oer_tools_analysis_blobray_domain::DiagnosticCode;
use oer_tools_analysis_riscv_model::SymbolTableKind;
use oer_tools_analysis_riscv_model::{RunPosition, Work};

fn fixture(architecture: Architecture, endian: Endianness) -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, architecture, endian);
    let section = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    object.append_section_data(section, &[0; 8], 4);
    object.add_symbol(Symbol {
        name: b"entry".to_vec(),
        value: 0,
        size: 8,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    object.write().unwrap()
}

fn inventory(bytes: &[u8]) -> oer_tools_analysis_blobray_domain::ObjectInventory {
    collect(bytes, &mut Work::new(u64::MAX)).unwrap()
}
fn collect(
    bytes: &[u8],
    control: &mut oer_tools_analysis_riscv_model::Work,
) -> oer_tools_analysis_riscv_model::Result<oer_tools_analysis_blobray_domain::ObjectInventory> {
    use oer_tools_analysis_blobray_domain::*;
    use oer_tools_analysis_riscv_model::*;
    #[derive(Default)]
    struct Records {
        sections: Vec<SectionRecord>,
        symbols: Vec<SymbolRecord>,
        relocations: Vec<RelocationRecord>,
        diagnostics: Vec<Diagnostic>,
    }
    impl ElfSink for Records {
        fn section(&mut self, record: &SectionRecord, _: &mut Work) -> Result<()> {
            self.sections.push(record.clone());
            Ok(())
        }
        fn symbol(&mut self, record: &SymbolRecord, _: &mut Work) -> Result<()> {
            self.symbols.push(record.clone());
            Ok(())
        }
        fn relocation(&mut self, record: &RelocationRecord, _: &mut Work) -> Result<()> {
            self.relocations.push(record.clone());
            Ok(())
        }
        fn diagnostic(&mut self, record: &Diagnostic, _: &mut Work) -> Result<()> {
            self.diagnostics.push(record.clone());
            Ok(())
        }
    }
    let id = ObjectId {
        artifact: ArtifactId::of_bytes(bytes),
        location: ObjectLocation::Standalone,
    };
    control.set_position(RunPosition {
        member: Some(0),
        ..Default::default()
    });
    let mut records = Records::default();
    let (content, mut elf) =
        oer_tools_analysis_blobray_artifacts::inspect_source(&bytes, &id, control, &mut records)?;
    if let Some(header) = &mut elf {
        header.sections = records.sections;
        header.symbols = records.symbols;
        header.relocations = records.relocations;
    }
    Ok(ObjectInventory {
        id,
        name: None,
        content: Some(content),
        elf,
        diagnostics: records.diagnostics,
    })
}

fn symbol_offsets(bytes: &[u8]) -> (usize, usize) {
    let header = elf::FileHeader32::<LittleEndian>::parse(bytes).unwrap();
    let sections = header.sections(LittleEndian, bytes).unwrap();
    let (index, section) = sections
        .enumerate()
        .find(|(_, s)| s.sh_type(LittleEndian) == elf::SHT_SYMTAB)
        .unwrap();
    (
        header.e_shoff(LittleEndian) as usize
            + index.0 * usize::from(header.e_shentsize(LittleEndian)),
        section.sh_offset(LittleEndian) as usize,
    )
}

#[test]
fn malformed_symbol_name_keeps_raw_entry_and_following_symbols() {
    let mut bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let (_, table) = symbol_offsets(&bytes);
    let before = inventory(&bytes);
    bytes[table + 16..table + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    bytes[table + 28] = 0xde; // Unknown binding/type must survive structural inventory.
    let after = inventory(&bytes);
    let symbols = &after.elf.as_ref().unwrap().symbols;
    assert_eq!(symbols.len(), before.elf.unwrap().symbols.len());
    assert_eq!(symbols[1].name, None);
    assert_eq!(symbols[1].name_offset, u32::MAX);
    assert_eq!((symbols[1].binding, symbols[1].symbol_type), (13, 14));
    assert!(
        after
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::MalformedName)
    );
}

#[test]
fn missing_string_table_keeps_raw_symbol_inventory() {
    let mut bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let (section, _) = symbol_offsets(&bytes);
    let before = inventory(&bytes).elf.unwrap().symbols.len();
    bytes[section + 24..section + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    let after = inventory(&bytes);
    assert_eq!(after.elf.as_ref().unwrap().symbols.len(), before);
    assert!(after.elf.unwrap().symbols.iter().all(|s| s.name.is_none()));
    assert!(
        after
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::MalformedTable)
    );
}

#[test]
fn dynamic_symbols_have_distinct_table_kind_and_null_entry() {
    let mut bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let (section, _) = symbol_offsets(&bytes);
    bytes[section + 4..section + 8].copy_from_slice(&elf::SHT_DYNSYM.0.to_le_bytes());
    let after = inventory(&bytes);
    assert!(after.diagnostics.is_empty(), "{:?}", after.diagnostics);
    let symbols = &after.elf.as_ref().unwrap().symbols;
    assert_eq!(symbols[0].id.index, 0);
    assert!(
        symbols
            .iter()
            .all(|s| s.id.table == SymbolTableKind::Dynamic)
    );
}

#[test]
fn elf64_big_endian_is_not_narrowed_to_selected_rv32_target() {
    let bytes = fixture(Architecture::PowerPc64, Endianness::Big);
    let object = inventory(&bytes);
    assert!(object.diagnostics.is_empty(), "{:?}", object.diagnostics);
    let elf = object.elf.unwrap();
    assert_eq!(elf.bits, 64);
    assert!(!elf.little_endian);
    assert_eq!(elf.machine, object::elf::EM_PPC64.0);
}

#[test]
fn malformed_table_stride_does_not_claim_complete_inventory() {
    let mut bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let (section, _) = symbol_offsets(&bytes);
    bytes[section + 36..section + 40].copy_from_slice(&1u32.to_le_bytes());
    let result = inventory(&bytes);
    assert!(!result.diagnostics.is_empty());
    assert!(result.elf.is_some());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::MalformedTable)
    );
}

#[test]
fn invalid_symbol_section_remains_raw_and_marks_inventory_incomplete() {
    let mut bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let (_, table) = symbol_offsets(&bytes);
    bytes[table + 30..table + 32].copy_from_slice(&100u16.to_le_bytes());
    let result = inventory(&bytes);
    assert!(!result.diagnostics.is_empty());
    let object = &result;
    assert_eq!(object.elf.as_ref().unwrap().symbols[1].raw_section, 100);
    assert!(
        object
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::MalformedTable)
    );
}

/// The positions at which `bytes`' inventory stops, one a limit of work
/// below what the whole inventory spends. A stop is never a malformed or
/// partial inventory.
fn stops(bytes: &[u8]) -> Vec<RunPosition> {
    let mut measured = Work::new(u64::MAX);
    collect(bytes, &mut measured).unwrap();
    (0..measured.spent())
        .map(|limit| {
            let mut control = Work::new(limit);
            let error = collect(bytes, &mut control).unwrap_err();
            assert_eq!(
                error.code,
                oer_tools_analysis_riscv_model::ErrorCode::ResourceLimited
            );
            control.position()
        })
        .collect()
}
#[test]
fn work_stop_in_symbol_table_is_not_a_malformed_object() {
    let bytes = fixture(Architecture::Riscv32, Endianness::Little);
    assert!(
        stops(&bytes)
            .iter()
            .any(|position| position.entry == Some(1) && position.table.is_some())
    );
}
#[test]
fn long_symbol_name_is_interruptible_inside_the_scan() {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    object.add_symbol(Symbol {
        name: vec![b'x'; 8 * oer_tools_analysis_riscv_model::WORK_BLOCK],
        value: 0,
        size: 0,
        kind: SymbolKind::Unknown,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    let bytes = object.write().unwrap();
    // The name's eight blocks are charged one at a time: each is a stop
    // inside the symbol's entry.
    let inside = stops(&bytes)
        .iter()
        .filter(|position| position.entry == Some(1))
        .count();
    assert!(inside >= 8, "{inside} stops inside the entry");
}
#[test]
fn stopping_member_enumeration_never_returns_partial_success() {
    let mut bytes = b"!<arch>\n".to_vec();
    for name in ["one/", "two/"] {
        bytes.extend_from_slice(
            format!(
                "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                "0", "0", "0", "644", "0"
            )
            .as_bytes(),
        );
    }
    let source = bytes.as_slice();
    // The work of opening the archive and reading its first member.
    let mut measured = Work::new(u64::MAX);
    let mut cursor =
        oer_tools_analysis_blobray_artifacts::MemberCursor::new(&source, &mut measured).unwrap();
    assert!(cursor.next(&mut measured).unwrap().is_some());
    let mut control = Work::new(measured.spent());
    let mut cursor =
        oer_tools_analysis_blobray_artifacts::MemberCursor::new(&source, &mut control).unwrap();
    assert!(cursor.next(&mut control).unwrap().is_some());
    assert!(matches!(
        cursor.next(&mut control),
        Err(oer_tools_analysis_riscv_model::Error {
            code: oer_tools_analysis_riscv_model::ErrorCode::ResourceLimited,
            ..
        })
    ));
    assert_eq!(control.position().member, Some(1));
}

#[test]
fn stream_consumer_failure_is_not_malformed_elf_coverage() {
    use oer_tools_analysis_blobray_domain::*;
    use oer_tools_analysis_riscv_model::*;
    struct Reject;
    impl ElfSink for Reject {
        fn section(&mut self, _: &SectionRecord, _: &mut Work) -> Result<()> {
            Err(Error::new(
                ErrorCode::Integrity,
                "consumer rejected a record",
            ))
        }
        fn symbol(&mut self, _: &SymbolRecord, _: &mut Work) -> Result<()> {
            Ok(())
        }
        fn relocation(&mut self, _: &RelocationRecord, _: &mut Work) -> Result<()> {
            Ok(())
        }
        fn diagnostic(&mut self, _: &Diagnostic, _: &mut Work) -> Result<()> {
            Ok(())
        }
    }
    let bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let id = ObjectId {
        artifact: ArtifactId::of_bytes(&bytes),
        location: ObjectLocation::Standalone,
    };
    let error = oer_tools_analysis_blobray_artifacts::inspect_payload(
        &bytes,
        &id,
        &mut Work::new(u64::MAX),
        &mut Reject,
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
    assert_eq!(error.message, "consumer rejected a record");
}

#[test]
fn captured_preparation_verifies_identity_and_reuses_metadata() {
    use oer_tools_analysis_blobray_artifacts::prepare_captured;
    use oer_tools_analysis_riscv_model::*;
    let bytes = fixture(Architecture::Riscv32, Endianness::Little);
    let inventory = inventory(&bytes);
    let symbol = inventory
        .elf
        .as_ref()
        .expect("ELF")
        .symbols
        .iter()
        .find(|s| s.name.as_deref() == Some(b"entry"))
        .expect("entry")
        .id
        .clone();
    let payload = ArtifactId::of_bytes(&bytes);
    let error = prepare_captured(
        &bytes,
        &ArtifactId::of_bytes(b"different"),
        ConstantMemory::default(),
        &mut Work::new(u64::MAX),
    )
    .err()
    .expect("identity mismatch");
    assert_eq!(error.code, ErrorCode::Invariant);
    let mut prepared = prepare_captured(
        &bytes,
        &payload,
        ConstantMemory::default(),
        &mut Work::new(u64::MAX),
    )
    .expect("captured metadata")
    .expect("inside the profile");
    let mut first = None;
    for _ in 0..2 {
        prepared
            .with_function(&symbol, &mut Work::new(u64::MAX), |view, _| {
                assert!(view.code.as_ptr() >= bytes.as_ptr());
                assert!(
                    (view.code.as_ptr() as usize) + view.code.len()
                        <= bytes.as_ptr() as usize + bytes.len()
                );
                let current = view.code.to_vec();
                if let Some(previous) = &first {
                    assert_eq!(previous, &current);
                } else {
                    first = Some(current);
                }
                Ok(())
            })
            .expect("reused function view")
            .expect("not blocked");
    }
    drop(prepared);
}

/// A `.data` section of three words: `R_RISCV_32` at 0, `R_RISCV_ADD32` at
/// 4, `R_RISCV_SET8` at 5, and `R_RISCV_NONE` and `R_RISCV_RELAX` at 8.
#[test]
fn a_data_span_takes_the_width_of_every_data_relocation() {
    use oer_tools_analysis_blobray_artifacts::prepare_captured;
    use oer_tools_analysis_blobray_domain::DataSelector;
    use oer_tools_analysis_riscv_model::*;
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let data = object.add_section(Vec::new(), b".data".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[0; 12], 4);
    let target = object.add_symbol(Symbol {
        name: b"target".to_vec(),
        value: 0,
        size: 0,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    for (offset, r_type) in [
        (0, elf::R_RISCV_32),
        (4, elf::R_RISCV_ADD32),
        (5, elf::R_RISCV_SET8),
        (8, elf::R_RISCV_NONE),
        (8, elf::R_RISCV_RELAX),
    ] {
        object
            .add_relocation(
                data,
                object::write::Relocation {
                    offset,
                    symbol: target,
                    addend: 0,
                    flags: object::RelocationFlags::Elf { r_type },
                },
            )
            .unwrap();
    }
    let bytes = object.write().unwrap();
    let inventory = inventory(&bytes);
    let section = inventory
        .elf
        .as_ref()
        .expect("ELF")
        .sections
        .iter()
        .find(|s| s.name.as_deref() == Some(b".data"))
        .expect(".data")
        .index;
    let mut prepared = prepare_captured(
        &bytes,
        &ArtifactId::of_bytes(&bytes),
        ConstantMemory::default(),
        &mut Work::new(u64::MAX),
    )
    .expect("captured metadata")
    .expect("inside the profile");
    let span =
        |offset: u64, prepared: &mut oer_tools_analysis_blobray_artifacts::PreparedObject<'_>| {
            prepared
                .with_data(
                    &inventory.id,
                    &DataSelector::Section {
                        section,
                        offset,
                        length: 4,
                    },
                    &mut Work::new(u64::MAX),
                    |view, _| {
                        Ok((
                            view.max_relocation_width,
                            view.span.overlapping_relocations,
                            view.span.unknown_relocation_extents,
                        ))
                    },
                )
                .expect("data view")
        };
    // `32` and `ADD32` are four bytes wide, `SET8` one, `NONE` nothing;
    // `RELAX` has no extent.
    assert_eq!(span(0, &mut prepared), (4, 1, 1));
    assert_eq!(span(4, &mut prepared), (4, 2, 1));
    assert_eq!(span(8, &mut prepared), (4, 0, 1));
}

#[test]
fn a_compressed_data_section_is_refused() {
    use oer_tools_analysis_blobray_artifacts::prepare_captured;
    use oer_tools_analysis_blobray_domain::DataSelector;
    use oer_tools_analysis_riscv_model::*;
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let data = object.add_section(Vec::new(), b".data".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[0; 16], 4);
    let mut bytes = object.write().unwrap();
    let inventory = inventory(&bytes);
    let section = inventory
        .elf
        .as_ref()
        .expect("ELF")
        .sections
        .iter()
        .find(|s| s.name.as_deref() == Some(b".data"))
        .expect(".data")
        .index;
    // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_flags at 0x08.
    let table = u32::from_le_bytes(bytes[0x20..0x24].try_into().unwrap()) as usize;
    let entry = u16::from_le_bytes(bytes[0x2e..0x30].try_into().unwrap()) as usize;
    let at = table + section as usize * entry + 0x08;
    let flags = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let compressed = u32::try_from(elf::SHF_COMPRESSED.0).unwrap();
    bytes[at..at + 4].copy_from_slice(&(flags | compressed).to_le_bytes());
    let id = self::inventory(&bytes).id;
    let mut prepared = prepare_captured(
        &bytes,
        &ArtifactId::of_bytes(&bytes),
        ConstantMemory::default(),
        &mut Work::new(u64::MAX),
    )
    .expect("captured metadata")
    .expect("inside the profile");
    let error = prepared
        .data_location(
            &id,
            &DataSelector::Section {
                section,
                offset: 0,
                length: 4,
            },
            &mut Work::new(u64::MAX),
        )
        .expect_err("refused");
    assert_eq!(error.code, ErrorCode::Incompatible);
    assert!(error.message.contains("compressed"), "{}", error.message);
}
