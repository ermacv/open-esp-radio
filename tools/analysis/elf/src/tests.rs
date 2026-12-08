use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolScope};

#[test]
fn storage_extents_distinguish_empty_placement_from_a_stack_budget() {
    let bounds = StorageBounds::new(256, 512).unwrap();
    assert_eq!((bounds.start, bounds.end, bounds.capacity), (256, 512, 256));
    assert_eq!(bounds.nonempty().unwrap(), bounds);
    let empty = StorageBounds::new(512, 512).unwrap();
    assert_eq!(empty.capacity, 0);
    assert!(empty.nonempty().is_err());
    assert!(StorageBounds::new(512, 256).is_err());
    let bytes = object();
    let file = Elf::parse(&bytes).unwrap();
    let another = Elf::parse(&bytes).unwrap();
    assert_ne!(file.capture_id(), another.capture_id());
}

/// A relocatable RV32 object whose `.text` holds `f` and its alias `g` at
/// offset 0 (eight bytes: `lui a5, 0; lw a4, 0(a5)`, both relocated against
/// the external `data`) and `h` at offset 8 (`ret`, calling nothing).
fn object() -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    let code = [0x0000_07b7_u32, 0x0007_a703, 0x0000_8067]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect::<Vec<_>>();
    writer.append_section_data(text, &code, 4);
    let function = |name: &str, value: u64, size: u64| WriteSymbol {
        name: name.as_bytes().to_vec(),
        value,
        size,
        kind: object::SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    };
    writer.add_symbol(function("f", 0, 8));
    writer.add_symbol(function("g", 0, 8));
    writer.add_symbol(function("h", 8, 4));
    let data = writer.add_symbol(WriteSymbol {
        name: b"data".to_vec(),
        value: 0,
        size: 0,
        kind: object::SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    for (offset, r_type) in [(0, rv32::R_RISCV_HI20), (4, rv32::R_RISCV_LO12_I)] {
        writer
            .add_relocation(
                text,
                WriteRelocation {
                    offset,
                    symbol: data,
                    addend: 0,
                    flags: object::RelocationFlags::Elf { r_type },
                },
            )
            .unwrap();
    }
    writer.write().unwrap()
}

#[test]
fn symbols_at_one_address_are_one_function_with_every_name() {
    let bytes = object();
    let elf = Elf::parse(&bytes).unwrap();
    let functions = elf.functions().unwrap();
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0].names, ["f", "g"]);
    assert_eq!((functions[0].address, functions[0].size), (0, 8));
    assert_eq!(functions[1].names, ["h"]);
    assert_eq!(functions[1].label(), "h");
}

#[test]
fn relocatable_code_carries_its_relocation_sites() {
    let bytes = object();
    let elf = Elf::parse(&bytes).unwrap();
    let code = elf.code("a.o").unwrap();
    let f = code.iter().find(|c| c.name == "f").unwrap();
    assert_eq!(f.bytes.len(), 8);
    assert_eq!(
        f.sites,
        [
            Site {
                offset: 0,
                r_type: rv32::R_RISCV_HI20.0,
                reference: Reference::Symbol("data".into()),
            },
            Site {
                offset: 4,
                r_type: rv32::R_RISCV_LO12_I.0,
                reference: Reference::Symbol("data".into()),
            },
        ]
    );
    let h = code.iter().find(|c| c.name == "h").unwrap();
    assert!(h.sites.is_empty());
}

/// A GNU archive of `members` after `magic`, in memory; a thin archive's
/// headers carry their sizes and no data.
fn archive(magic: &[u8], members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = magic.to_vec();
    for (name, data) in members {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("{name}/"),
            0,
            0,
            0,
            644,
            data.len()
        );
        bytes.extend_from_slice(header.as_bytes());
        if magic == b"!<arch>\n" {
            bytes.extend_from_slice(data);
            if data.len() % 2 == 1 {
                bytes.push(b'\n');
            }
        }
    }
    bytes
}

/// Each item of [`objects`] as its index, its name and either `None` for an
/// object or the reason it is none.
fn items(bytes: &[u8]) -> Vec<(usize, String, Option<Reason<'_>>)> {
    objects(bytes)
        .unwrap()
        .map(|item| match item {
            Ok(object) => (object.index, object.member, None),
            Err(not) => (not.index, not.member, Some(not.reason)),
        })
        .collect()
}

#[test]
fn a_single_object_is_its_own_member_and_text_is_not_binary() {
    let bytes = object();
    assert!(is_binary(&bytes));
    assert!(!is_binary(b"#include <stdint.h>\n"));
    assert_eq!(items(&bytes), [(0, String::new(), None)]);
    assert!(
        Elf::executable(&bytes).is_err(),
        "a relocatable object is no image"
    );
}

#[test]
fn a_single_file_that_is_no_object_is_named_with_its_reason() {
    assert_eq!(
        items(b"#include <stdint.h>\n"),
        [(0, String::new(), Some(Reason::NotElf))]
    );
    let malformed = b"\x7fELF\x01";
    let Some(Reason::Malformed(_)) = items(malformed).remove(0).2 else {
        panic!("an ELF magic without an ELF file is malformed");
    };
}

#[test]
fn objects_reports_each_member_it_does_not_yield() {
    let good = object();
    let raw_bitcode: &[u8] = b"BC\xc0\xde\x35\x14\x00\x00";
    let wrapped_bitcode: &[u8] = &[0xde, 0xc0, 0x17, 0x0b, 0, 0, 0, 0];
    let bytes = archive(
        b"!<arch>\n",
        &[
            ("lib.rmeta", b"rust metadata"),
            ("raw.bc", raw_bitcode),
            ("broken.o", b"\x7fELF\x01\x01"),
            ("good.o", &good),
            ("wrapped.bc", wrapped_bitcode),
        ],
    );
    let items = items(&bytes);
    let names = items
        .iter()
        .map(|(index, name, _)| (*index, name.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            (0, "lib.rmeta"),
            (1, "raw.bc"),
            (2, "broken.o"),
            (3, "good.o"),
            (4, "wrapped.bc")
        ]
    );
    assert_eq!(items[0].2, Some(Reason::NotElf));
    assert_eq!(items[1].2, Some(Reason::Bitcode(raw_bitcode)));
    assert!(matches!(items[2].2, Some(Reason::Malformed(_))));
    assert_eq!(items[3].2, None);
    assert_eq!(items[4].2, Some(Reason::Bitcode(wrapped_bitcode)));
}

#[test]
fn a_thin_archive_names_each_member_it_cannot_read() {
    let good = object();
    let bytes = archive(b"!<thin>\n", &[("a.o", &good), ("b.o", &good)]);
    assert_eq!(
        items(&bytes),
        [
            (0, "a.o".to_owned(), Some(Reason::Thin)),
            (1, "b.o".to_owned(), Some(Reason::Thin))
        ]
    );
}

#[test]
fn an_unreadable_member_is_reported_and_ends_the_archive() {
    let good = object();
    let mut bytes = archive(b"!<arch>\n", &[("good.o", &good), ("cut.o", &good)]);
    bytes.truncate(bytes.len() - good.len() / 2);
    let items = items(&bytes);
    assert_eq!(items.len(), 2, "nothing after the unreadable member");
    assert_eq!(
        (items[0].0, items[0].1.as_str(), &items[0].2),
        (0, "good.o", &None)
    );
    assert_eq!(items[1].0, 1);
    assert!(matches!(items[1].2, Some(Reason::Unreadable(_))));
}

#[test]
fn an_archive_whose_header_cannot_be_read_is_refused() {
    assert!(objects(b"!<arch>\nnot a member header").is_err());
}

#[test]
fn a_member_that_is_no_object_becomes_an_error_naming_it() {
    let bytes = archive(b"!<arch>\n", &[("script.ld", b"SECTIONS {}\n")]);
    let not = objects(&bytes).unwrap().next().unwrap().err().unwrap();
    assert_eq!(Error::from(not).to_string(), "script.ld: not an ELF object");
}

#[test]
fn rust_names_demangle_without_their_hash() {
    assert_eq!(
        demangle("_ZN4core3fmt5write17h0123456789abcdefE"),
        "core::fmt::write"
    );
    assert_eq!(demangle("memcpy"), "memcpy");
}

/// The table, pinned: a changed row changes every registered fingerprint and
/// must be a deliberate change of this test and of the registered
/// fingerprints together.
#[test]
fn the_relocation_table_is_pinned() {
    use rv32::{Field as F, Role as R};
    let rows: Vec<(u32, &str, F, R)> = (0..=66)
        .map(|r_type| {
            let kind = rv32::kind(r_type);
            (r_type, kind.name, kind.field, kind.role)
        })
        .filter(|row| row.1 != "unknown")
        .collect();
    let expected = [
        (0, "NONE", F::None, R::Hint),
        (1, "32", F::Data(4), R::Word),
        (2, "64", F::Data(8), R::Other),
        (3, "RELATIVE", F::Data(4), R::Other),
        (4, "COPY", F::None, R::Other),
        (5, "JUMP_SLOT", F::Data(4), R::Other),
        (6, "TLS_DTPMOD32", F::Data(4), R::Other),
        (7, "TLS_DTPMOD64", F::Data(8), R::Other),
        (8, "TLS_DTPREL32", F::Data(4), R::Other),
        (9, "TLS_DTPREL64", F::Data(8), R::Other),
        (10, "TLS_TPREL32", F::Data(4), R::Other),
        (11, "TLS_TPREL64", F::Data(8), R::Other),
        (12, "TLSDESC", F::Data(4), R::Other),
        (16, "BRANCH", F::Branch, R::Branch),
        (17, "JAL", F::Jump, R::Jump),
        (18, "CALL", F::Call, R::Call),
        (19, "CALL_PLT", F::Call, R::Call),
        (20, "GOT_HI20", F::Upper, R::Other),
        (21, "TLS_GOT_HI20", F::Upper, R::Other),
        (22, "TLS_GD_HI20", F::Upper, R::Other),
        (23, "PCREL_HI20", F::Upper, R::PcRelativeHigh),
        (24, "PCREL_LO12_I", F::Immediate, R::PcRelativeLow),
        (25, "PCREL_LO12_S", F::Store, R::PcRelativeLow),
        (26, "HI20", F::Upper, R::AbsoluteHigh),
        (27, "LO12_I", F::Immediate, R::AbsoluteLow),
        (28, "LO12_S", F::Store, R::AbsoluteLow),
        (29, "TPREL_HI20", F::Upper, R::Other),
        (30, "TPREL_LO12_I", F::Immediate, R::Other),
        (31, "TPREL_LO12_S", F::Store, R::Other),
        (32, "TPREL_ADD", F::None, R::Other),
        (33, "ADD8", F::Data(1), R::Other),
        (34, "ADD16", F::Data(2), R::Other),
        (35, "ADD32", F::Data(4), R::Other),
        (36, "ADD64", F::Data(8), R::Other),
        (37, "SUB8", F::Data(1), R::Other),
        (38, "SUB16", F::Data(2), R::Other),
        (39, "SUB32", F::Data(4), R::Other),
        (40, "SUB64", F::Data(8), R::Other),
        (41, "GOT32_PCREL", F::Data(4), R::Other),
        (43, "ALIGN", F::None, R::Hint),
        (44, "RVC_BRANCH", F::CompressedBranch, R::Branch),
        (45, "RVC_JUMP", F::CompressedJump, R::Jump),
        (46, "RVC_LUI", F::CompressedUpper, R::Other),
        (47, "GPREL_I", F::Immediate, R::Other),
        (48, "GPREL_S", F::Store, R::Other),
        (49, "TPREL_I", F::Immediate, R::Other),
        (50, "TPREL_S", F::Store, R::Other),
        (51, "RELAX", F::None, R::Hint),
        (52, "SUB6", F::Low6, R::Other),
        (53, "SET6", F::Low6, R::Other),
        (54, "SET8", F::Data(1), R::Other),
        (55, "SET16", F::Data(2), R::Other),
        (56, "SET32", F::Data(4), R::Other),
        (57, "32_PCREL", F::Data(4), R::Other),
        (58, "IRELATIVE", F::Data(4), R::Other),
        (59, "PLT32", F::Data(4), R::Other),
        (60, "SET_ULEB128", F::Uleb128, R::Other),
        (61, "SUB_ULEB128", F::Uleb128, R::Other),
        (62, "TLSDESC_HI20", F::Upper, R::Other),
        (63, "TLSDESC_LOAD_LO12", F::Immediate, R::Other),
        (64, "TLSDESC_ADD_LO12", F::Immediate, R::Other),
        (65, "TLSDESC_CALL", F::None, R::Other),
    ];
    assert_eq!(rows, expected);
    assert_eq!(rv32::kind(42).field, F::Unknown);
    assert_eq!(rv32::kind(255).role, R::Other);
}

/// A relocation that may enter another function is a call or a jump of
/// either length; a conditional branch of either length only transfers.
#[test]
fn every_jump_enters_and_a_conditional_branch_only_transfers() {
    for r_type in [
        rv32::R_RISCV_CALL,
        rv32::R_RISCV_CALL_PLT,
        rv32::R_RISCV_JAL,
        rv32::R_RISCV_RVC_JUMP,
    ] {
        assert!(rv32::enters(r_type.0), "{r_type:?}");
        assert!(rv32::transfers(r_type.0), "{r_type:?}");
    }
    for r_type in [rv32::R_RISCV_BRANCH, rv32::R_RISCV_RVC_BRANCH] {
        assert!(!rv32::enters(r_type.0), "{r_type:?}");
        assert!(rv32::transfers(r_type.0), "{r_type:?}");
    }
    for r_type in [rv32::R_RISCV_32, rv32::R_RISCV_HI20, rv32::R_RISCV_RELAX] {
        assert!(!rv32::enters(r_type.0), "{r_type:?}");
        assert!(!rv32::transfers(r_type.0), "{r_type:?}");
    }
}

/// The masks, pinned per field on an all-ones location.
#[test]
fn each_field_masks_exactly_its_immediate_bits() {
    let masked = |r_type: u32, length: usize| {
        let mut bytes = vec![0xff; length];
        rv32::mask(&mut bytes, 0, r_type);
        bytes
    };
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let half = |bytes: &[u8]| u16::from_le_bytes(bytes[..2].try_into().unwrap());
    assert_eq!(word(&masked(rv32::R_RISCV_HI20.0, 4)), 0x0000_0fff);
    assert_eq!(word(&masked(rv32::R_RISCV_JAL.0, 4)), 0x0000_0fff);
    assert_eq!(word(&masked(rv32::R_RISCV_LO12_I.0, 4)), 0x000f_ffff);
    assert_eq!(word(&masked(rv32::R_RISCV_LO12_S.0, 4)), 0x01ff_f07f);
    assert_eq!(word(&masked(rv32::R_RISCV_BRANCH.0, 4)), 0x01ff_f07f);
    let call = masked(rv32::R_RISCV_CALL.0, 8);
    assert_eq!((word(&call), word(&call[4..])), (0x0000_0fff, 0x000f_ffff));
    assert_eq!(half(&masked(rv32::R_RISCV_RVC_BRANCH.0, 2)), 0xe383);
    assert_eq!(half(&masked(rv32::R_RISCV_RVC_JUMP.0, 2)), 0xe003);
    assert_eq!(half(&masked(rv32::R_RISCV_RVC_LUI.0, 2)), 0xef83);
    assert_eq!(masked(rv32::R_RISCV_SET6.0, 2), [0xc0, 0xff]);
    assert_eq!(masked(rv32::R_RISCV_ADD16.0, 4), [0, 0, 0xff, 0xff]);
    assert_eq!(masked(rv32::R_RISCV_32.0, 4), [0; 4]);
    assert_eq!(masked(rv32::R_RISCV_RELAX.0, 4), [0xff; 4]);
    assert_eq!(masked(42, 4), [0; 4], "an unknown type masks its word");
    let mut leb = vec![0xff, 0xff, 0x7f, 0xff];
    rv32::mask(&mut leb, 0, rv32::R_RISCV_SET_ULEB128.0);
    assert_eq!(leb, [0x80, 0x80, 0x00, 0xff]);
    let mut short = vec![0xff; 3];
    rv32::mask(&mut short, 0, rv32::R_RISCV_HI20.0);
    assert_eq!(short, [0xff; 3], "a part past the end is left alone");
}

/// A hand-built ELF32 RV32 executable: a readable `PT_LOAD` of 16 bytes
/// (four in the file at offset 116), a `PT_TLS`, `e_flags` declaring the
/// single-float ABI and RV32E, and a writable `.dat` `PROGBITS` section over
/// the file bytes.
fn executable() -> Vec<u8> {
    let mut b = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0];
    b.resize(16, 0);
    let half = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let word = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    half(&mut b, 2); // ET_EXEC
    half(&mut b, 243); // EM_RISCV
    word(&mut b, 1);
    word(&mut b, 0x2000); // entry
    word(&mut b, 52); // phoff
    word(&mut b, 132); // shoff
    word(&mut b, 0x2 | 0x8); // EF_RISCV_FLOAT_ABI_SINGLE | EF_RISCV_RVE
    half(&mut b, 52);
    half(&mut b, 32);
    half(&mut b, 2);
    half(&mut b, 40);
    half(&mut b, 3);
    half(&mut b, 2);
    for v in [1, 116, 0x2000, 0x2000, 4, 16, 4, 4] {
        word(&mut b, v); // PT_LOAD, PF_R
    }
    for v in [7, 116, 0x2000, 0x2000, 0, 0, 4, 4] {
        word(&mut b, v); // PT_TLS
    }
    b.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]); // offset 116
    b.extend_from_slice(b"\0.dat\0.shs\0\0"); // offset 120
    b.resize(132, 0);
    b.extend_from_slice(&[0; 40]);
    for v in [1, 1, 3, 0x2000, 116, 4, 0, 0, 4, 0] {
        word(&mut b, v); // .dat: PROGBITS, SHF_WRITE | SHF_ALLOC
    }
    for v in [6, 3, 0, 0, 120, 12, 0, 0, 1, 0] {
        word(&mut b, v); // .shs: STRTAB
    }
    b
}

#[test]
fn program_headers_section_kinds_and_header_flags_are_typed() {
    let bytes = executable();
    let elf = Elf::executable(&bytes).unwrap();
    let headers = elf.program_headers();
    assert_eq!(headers.len(), 2);
    assert_eq!(headers[0].kind, ProgramHeaderKind::Load);
    assert_eq!(
        (
            headers[0].address,
            headers[0].file_offset,
            headers[0].file_size,
            headers[0].memory_size
        ),
        (0x2000, 116, 4, 16)
    );
    assert!(headers[0].readable() && !headers[0].writable() && !headers[0].executable());
    assert_eq!(headers[1].kind, ProgramHeaderKind::Tls);
    let flags = rv32::header_flags(elf.header_flags());
    assert_eq!(flags.float_abi, rv32::FloatAbi::Single);
    assert!(flags.rve);
    let data = elf.section_by_name(".dat").unwrap();
    assert_eq!((data.kind, data.file_offset), (SectionKind::Program, 116));
    assert!(data.writable && data.allocated && !data.executable);
    assert_eq!(
        elf.section_by_name(".shs").unwrap().kind,
        SectionKind::Other(3)
    );
    // No symbol table at all.
    assert_eq!(elf.symbol_table_section(), None);
    assert_eq!(elf.dynamic_symbols().count(), 0);
}

#[test]
fn a_relocatable_object_names_its_symbol_table_section() {
    let bytes = object();
    let elf = Elf::parse(&bytes).unwrap();
    let table = elf.symbol_table_section().unwrap();
    assert_eq!(elf.section(table).unwrap().kind, SectionKind::SymbolTable);
    assert!(elf.program_headers().is_empty());
    assert_eq!(rv32::header_flags(0).float_abi, rv32::FloatAbi::Soft);
}

#[test]
fn section_views_share_raw_flags_including_tls() {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 4], 4);
    let data = writer.section_id(StandardSection::Tls);
    writer.append_section_data(data, &[0; 4], 4);
    let bytes = writer.write().unwrap();
    let elf = Elf::parse(&bytes).unwrap();
    let text = elf.section_by_name(".text").unwrap();
    assert!(text.allocated && text.executable && !text.writable && !text.tls);
    let data = elf.section_by_name(".tdata").unwrap();
    assert!(data.allocated && data.writable && data.tls && !data.executable);
    assert_eq!(data.kind, SectionKind::Program);
}

#[test]
fn every_symbol_type_matches_the_object_reader_and_both_symbol_views() {
    let expected = [
        SymbolKind::Unknown,
        SymbolKind::Data,
        SymbolKind::Text,
        SymbolKind::Section,
        SymbolKind::File,
        SymbolKind::Data,
        SymbolKind::Tls,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
        SymbolKind::Text,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
        SymbolKind::Unknown,
    ];
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 4], 4);
    for st_type in 0..=15 {
        writer.add_symbol(WriteSymbol {
            name: format!("type_{st_type}").into_bytes(),
            value: 0,
            size: 4,
            kind: object::SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::Elf {
                st_info: object::elf::SymbolInfo::new(
                    object::elf::STB_GLOBAL,
                    object::elf::SymbolType(st_type),
                ),
                st_other: object::elf::STV_DEFAULT.into(),
            },
        });
    }
    let bytes = writer.write().unwrap();
    let file = object::File::parse(bytes.as_slice()).unwrap();
    let elf = Elf::parse(&bytes).unwrap();
    for (st_type, expected) in (0_u8..).zip(expected) {
        let name = format!("type_{st_type}");
        assert_eq!(SymbolKind::of_type(st_type), expected, "{name}");
        let parsed = file.symbols().find(|s| s.name() == Ok(&*name)).unwrap();
        let from_object = match parsed.kind() {
            object::SymbolKind::Text => SymbolKind::Text,
            object::SymbolKind::Data => SymbolKind::Data,
            object::SymbolKind::Section => SymbolKind::Section,
            object::SymbolKind::File => SymbolKind::File,
            object::SymbolKind::Tls => SymbolKind::Tls,
            _ => SymbolKind::Unknown,
        };
        assert_eq!(expected, from_object, "object reader: {name}");
        assert_eq!(elf.symbol(&name).unwrap().kind, expected, "symbol: {name}");
        assert_eq!(
            elf.raw_symbols()
                .find(|s| s.name == Some(name.as_bytes()))
                .unwrap()
                .kind,
            expected,
            "raw symbol: {name}",
        );
    }
}

/// `bytes` with the address of its section `name` set to `address`: what a
/// file may say that no linker writes.
fn at_address(mut bytes: Vec<u8>, name: &str, address: u64) -> Vec<u8> {
    let index = Elf::parse(&bytes)
        .unwrap()
        .section_by_name(name)
        .unwrap()
        .index;
    let field = |bytes: &[u8], at: usize, width: usize| {
        let mut value = [0; 8];
        value[..width].copy_from_slice(&bytes[at..at + width]);
        usize::try_from(u64::from_le_bytes(value)).unwrap()
    };
    // ELF32 and ELF64: e_shoff, e_shentsize, sh_addr and its width.
    let (table, entry, sh_addr, width) = match bytes[4] {
        1 => (field(&bytes, 0x20, 4), field(&bytes, 0x2e, 2), 0x0c, 4),
        _ => (field(&bytes, 0x28, 8), field(&bytes, 0x3a, 2), 0x10, 8),
    };
    let at = table + index * entry + sh_addr;
    bytes[at..at + width].copy_from_slice(&address.to_le_bytes()[..width]);
    bytes
}

/// A relocatable 64-bit object whose `.text` (sixteen bytes) holds `f` at
/// offset 8, eight bytes long, a sizeless `entry` at 0, and what `more` adds.
fn wide_object(more: impl FnOnce(&mut Writer<'_>, object::write::SectionId)) -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv64, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 16], 4);
    for (name, value, size) in [("f", 8, 8), ("entry", 0, 0)] {
        writer.add_symbol(WriteSymbol {
            name: name.as_bytes().to_vec(),
            value,
            size,
            kind: object::SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    }
    more(&mut writer, text);
    writer.write().unwrap()
}

#[test]
fn a_section_holds_the_addresses_and_words_of_its_range_alone() {
    let bytes = executable();
    let elf = Elf::parse(&bytes).unwrap();
    let data = elf.section_by_name(".dat").unwrap();
    assert_eq!((data.address, data.size), (0x2000, 4));
    for (address, inside) in [
        (0x1fff, false),
        (0x2000, true),
        (0x2003, true),
        (0x2004, false),
        (0, false),
        (u64::MAX, false),
    ] {
        assert_eq!(data.contains(address), inside, "{address:#x}");
    }
    assert_eq!(data.word(0x2000), Some(0x4433_2211));
    // A word that starts before the section, or ends past its bytes, is not held.
    for address in [0x1fff, 0x2001, 0x2004, u64::MAX] {
        assert_eq!(data.word(address), None, "{address:#x}");
    }
}

#[test]
fn a_function_whose_extent_passes_the_address_space_is_refused_by_name() {
    let bytes = wide_object(|writer, text| {
        writer.add_symbol(WriteSymbol {
            name: b"far".to_vec(),
            value: u64::MAX - 1,
            size: 4,
            kind: object::SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    });
    assert_eq!(
        Elf::parse(&bytes)
            .unwrap()
            .functions()
            .unwrap_err()
            .to_string(),
        "function symbol far: its address 0xfffffffffffffffe and size 0x4 pass the address space"
    );
    // Without it the object's functions are read.
    let bytes = wide_object(|_, _| {});
    let functions = Elf::parse(&bytes).unwrap().functions().unwrap();
    assert_eq!(
        functions
            .iter()
            .map(|function| (function.label(), function.address, function.size))
            .collect::<Vec<_>>(),
        [("entry".to_owned(), 0, 8), ("f".to_owned(), 8, 8)]
    );
}

#[test]
fn a_section_whose_extent_passes_the_address_space_is_refused_by_name() {
    // The sizeless `entry` extends to its section's end, which the file puts
    // past the last address.
    let bytes = at_address(wide_object(|_, _| {}), ".text", u64::MAX - 7);
    assert_eq!(
        Elf::parse(&bytes)
            .unwrap()
            .functions()
            .unwrap_err()
            .to_string(),
        "section .text: its address 0xfffffffffffffff8 and size 0x10 pass the address space"
    );
}

#[test]
fn a_function_below_its_section_is_refused_by_both_names() {
    let bytes = at_address(object(), ".text", 0x1000);
    assert_eq!(
        Elf::parse(&bytes)
            .unwrap()
            .code("a.o")
            .unwrap_err()
            .to_string(),
        "a.o: f at 0x0 lies below its section .text at 0x1000"
    );
}

#[test]
fn a_local_reference_is_its_offset_from_the_function_or_a_refusal() {
    // A relocation in `f` (at 8) against its own section's symbol.
    let reference = |addend: i64| {
        let bytes = wide_object(|writer, text| {
            let section = writer.section_symbol(text);
            writer
                .add_relocation(
                    text,
                    WriteRelocation {
                        offset: 12,
                        symbol: section,
                        addend,
                        flags: object::RelocationFlags::Elf {
                            r_type: rv32::R_RISCV_32,
                        },
                    },
                )
                .unwrap();
        });
        let elf = Elf::parse(&bytes).unwrap();
        elf.code("a.o").map(|code| {
            let f = code.iter().find(|code| code.name == "f").unwrap();
            f.sites.clone()
        })
    };
    let site = |local| Site {
        offset: 4,
        r_type: rv32::R_RISCV_32.0,
        reference: Reference::Local(local),
    };
    // The section's start is eight bytes before the function.
    assert_eq!(reference(0).unwrap(), [site(-8)]);
    assert_eq!(reference(12).unwrap(), [site(4)]);
    assert_eq!(reference(i64::MIN + 8).unwrap(), [site(i64::MIN)]);
    assert_eq!(
        reference(i64::MIN).unwrap_err().to_string(),
        "a.o: f: the relocation at 0xc names a position outside the address space"
    );
    // A local symbol twelve bytes into the section: its position with the
    // greatest addend passes an `i64` before the function's start is taken.
    let bytes = wide_object(|writer, text| {
        let local = writer.add_symbol(WriteSymbol {
            name: b"local".to_vec(),
            value: 12,
            size: 0,
            kind: object::SymbolKind::Data,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        writer
            .add_relocation(
                text,
                WriteRelocation {
                    offset: 12,
                    symbol: local,
                    addend: i64::MAX,
                    flags: object::RelocationFlags::Elf {
                        r_type: rv32::R_RISCV_32,
                    },
                },
            )
            .unwrap();
    });
    assert_eq!(
        Elf::parse(&bytes)
            .unwrap()
            .code("a.o")
            .unwrap_err()
            .to_string(),
        "a.o: f: the relocation at 0xc names a position outside the address space"
    );
}

#[test]
fn addresses_differ_by_what_an_i64_holds_or_by_nothing() {
    assert_eq!(signed_difference(8, 3), Some(5));
    assert_eq!(signed_difference(3, 8), Some(-5));
    assert_eq!(signed_difference(u64::MAX, u64::MAX - 1), Some(1));
    assert_eq!(signed_difference(0, 1 << 63), Some(i64::MIN));
    assert_eq!(signed_difference(1 << 63, 0), None);
    assert_eq!(signed_difference(0, u64::MAX), None);
}

#[test]
fn the_entry_point_is_the_headers() {
    // An RV32 executable's 52-byte ELF header alone: no program or section
    // headers, `e_entry` at offset 24.
    let mut header = vec![0u8; 52];
    header[..7].copy_from_slice(&[0x7f, b'E', b'L', b'F', 1, 1, 1]);
    header[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    header[18..20].copy_from_slice(&0xf3u16.to_le_bytes()); // EM_RISCV
    header[20..24].copy_from_slice(&1u32.to_le_bytes());
    header[24..28].copy_from_slice(&0x2f00_0000u32.to_le_bytes());
    header[40..42].copy_from_slice(&52u16.to_le_bytes());
    header[46..48].copy_from_slice(&40u16.to_le_bytes());
    let file = Elf::parse(&header).unwrap();
    assert_eq!(file.entry(), 0x2f00_0000);
}
