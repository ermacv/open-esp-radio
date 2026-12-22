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
    let file = Object::read(&bytes).unwrap();
    let another = Object::read(&bytes).unwrap();
    assert_ne!(
        file.contents().capture_id(),
        another.contents().capture_id()
    );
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
    for (offset, r_type) in [
        (0, object::elf::R_RISCV_HI20),
        (4, object::elf::R_RISCV_LO12_I),
    ] {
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

/// Each member of the archive `bytes` as its index, its name and either
/// `None` for an object or the reason it is none.
fn items(bytes: &[u8]) -> Vec<(usize, String, Option<Reason<'_>>)> {
    Archive::read(bytes)
        .unwrap()
        .members()
        .map(|item| match item {
            Ok(member) => (member.index, member.name, None),
            Err(not) => (not.index, not.member, Some(not.reason)),
        })
        .collect()
}

#[test]
fn a_file_is_read_once_as_its_kind_and_text_is_not_binary() {
    let bytes = object();
    assert!(is_binary(&bytes));
    assert!(!is_binary(b"#include <stdint.h>\n"));
    assert!(matches!(File::read(&bytes), Ok(File::Object(_))));
    assert!(Object::read(&bytes).is_ok());
    let error = Executable::read(&bytes).err().unwrap().to_string();
    assert!(error.contains("no static executable"), "{error}");
    let image = executable();
    assert!(matches!(File::read(&image), Ok(File::Executable(_))));
    let error = Object::read(&image).err().unwrap().to_string();
    assert!(error.contains("no relocatable object"), "{error}");
    let archive = archive(b"!<arch>\n", &[("a.o", &bytes)]);
    assert!(matches!(File::read(&archive), Ok(File::Archive(_))));
}

#[test]
fn a_file_of_another_kind_or_no_elf_is_refused() {
    // A shared object: `e_type` 3.
    let mut shared = object();
    shared[16..18].copy_from_slice(&3u16.to_le_bytes());
    let error = File::read(&shared).err().unwrap().to_string();
    assert!(error.contains("type 3"), "{error}");
    assert!(File::read(b"#include <stdint.h>\n").is_err());
    assert!(File::read(b"\x7fELF\x01").is_err());
}

#[test]
fn an_archive_member_of_another_kind_is_no_object() {
    let image = executable();
    let bytes = archive(b"!<arch>\n", &[("image.elf", &image)]);
    assert_eq!(
        items(&bytes),
        [(
            0,
            "image.elf".to_owned(),
            Some(Reason::NotRelocatable(2, image.as_slice()))
        )]
    );
}

/// `bytes`, a relocatable object, as a linked executable at `base`: its
/// type `ET_EXEC`, every section's address `base`, and each symbol's value
/// and each relocation's offset moved by `base`, as a link writes them.
/// With `move_places` false, only the sections move.
fn linked(mut bytes: Vec<u8>, base: u32, move_places: bool) -> Vec<u8> {
    let (sections, symbols, relocations) = {
        let object = Object::read(&bytes).unwrap();
        let contents = object.contents();
        let sections: Vec<usize> = contents
            .sections()
            .filter(|s| s.allocated)
            .map(|s| s.index.get())
            .collect();
        let symbols = contents
            .sections()
            .find(|s| s.kind == SectionKind::SymbolTable)
            .map(|s| (usize::try_from(s.file_offset).unwrap(), s.data.len()))
            .unwrap();
        let relocations: Vec<(usize, usize)> = contents
            .sections()
            .filter(|s| s.kind == SectionKind::Rela)
            .map(|s| (usize::try_from(s.file_offset).unwrap(), s.data.len()))
            .collect();
        (sections, symbols, relocations)
    };
    let word = |bytes: &mut Vec<u8>, at: usize, add: u32| {
        let value = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        bytes[at..at + 4].copy_from_slice(&(value + add).to_le_bytes());
    };
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_addr at 0x0c.
    let table = u32::from_le_bytes(bytes[0x20..0x24].try_into().unwrap()) as usize;
    let entry = u16::from_le_bytes(bytes[0x2e..0x30].try_into().unwrap()) as usize;
    for &index in &sections {
        word(&mut bytes, table + index * entry + 0x0c, base);
    }
    if move_places {
        // Elf32_Sym: st_value at 4, st_shndx at 14, 16 bytes each.
        let (at, length) = symbols;
        for symbol in (at..at + length).step_by(16) {
            let shndx = u16::from_le_bytes(bytes[symbol + 14..symbol + 16].try_into().unwrap());
            if sections.contains(&usize::from(shndx)) {
                word(&mut bytes, symbol + 4, base);
            }
        }
        // Elf32_Rela: r_offset at 0, 12 bytes each.
        for (at, length) in relocations {
            for relocation in (at..at + length).step_by(12) {
                word(&mut bytes, relocation, base);
            }
        }
    }
    bytes
}

#[test]
fn contents_place_symbols_and_relocations_where_an_executable_has_addresses() {
    let relocatable = object();
    let object = Object::read(&relocatable).unwrap();
    let text = object.contents().section_by_name(".text").unwrap().index;
    let h = object.contents().symbol("h").unwrap();
    assert_eq!(
        h.place,
        Place::InSection {
            section: text,
            offset: 8
        }
    );
    let offsets = |contents: &Contents<'_>| {
        contents
            .relocations(text)
            .unwrap()
            .iter()
            .map(|r| r.offset)
            .collect::<Vec<_>>()
    };
    assert_eq!(offsets(object.contents()), [0, 4]);
    // The same object linked at 0x1000: the same places, and addresses.
    let bytes = linked(relocatable.clone(), 0x1000, true);
    let image = Executable::read(&bytes).unwrap();
    assert_eq!(image.contents().symbol("h").unwrap().place, h.place);
    assert_eq!(image.symbol("h").unwrap().address, 0x1008);
    assert_eq!(offsets(image.contents()), [0, 4]);
    let at: Vec<u64> = image.relocations(text).unwrap().map(|r| r.at).collect();
    assert_eq!(at, [0x1000, 0x1004]);
    // Each kept relocation's symbol index names the symbol it targets.
    let targets: Vec<&str> = image
        .relocations(text)
        .unwrap()
        .map(|r| match r.target {
            Target::Symbol(index) => image.symbol_at(index).unwrap().name,
            other => panic!("not a symbol: {other:?}"),
        })
        .collect();
    assert_eq!(targets, ["data", "data"]);
    assert_eq!(image.section(text).unwrap().address, 0x1000);
    // The undefined `data` has no place in a section.
    assert_eq!(
        image
            .contents()
            .symbols()
            .find(|s| s.name == "data")
            .unwrap()
            .place,
        Place::Undefined
    );
}

#[test]
fn a_symbol_below_its_section_is_outside_it_and_the_executable_is_read() {
    // The sections move, the symbols stay: each lies below its section, as
    // a linker script's length does.
    let relocatable = object();
    let text = Object::read(&relocatable)
        .unwrap()
        .contents()
        .section_by_name(".text")
        .unwrap()
        .index;
    let bytes = linked(relocatable, 0x1000, false);
    let image = Executable::read(&bytes).unwrap();
    let h = image.contents().symbol("h").unwrap();
    assert_eq!(
        h.place,
        Place::Outside {
            section: text,
            value: 8
        }
    );
    assert!(h.defined());
    assert_eq!(h.section(), Some(text));
    assert_eq!(image.symbol("h").unwrap().address, 8);
}

/// A relocatable RV32 object whose `.tbss` (at its place 0) holds the
/// thread-local `t` at 0x10.
fn thread_local() -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let tbss = writer.add_section(
        Vec::new(),
        b".tbss".to_vec(),
        object::SectionKind::UninitializedTls,
    );
    writer.append_section_bss(tbss, 0x20, 4);
    writer.add_symbol(WriteSymbol {
        name: b"t".to_vec(),
        value: 0x10,
        size: 4,
        kind: object::SymbolKind::Tls,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(tbss),
        flags: SymbolFlags::None,
    });
    writer.write().unwrap()
}

#[test]
fn a_thread_local_symbol_of_an_executable_is_its_offset_in_the_block() {
    let relocatable = thread_local();
    let object = Object::read(&relocatable).unwrap();
    let tbss = object.contents().section_by_name(".tbss").unwrap().index;
    // In an object: its place in `.tbss`.
    assert_eq!(
        object.contents().symbol("t").unwrap().place,
        Place::InSection {
            section: tbss,
            offset: 0x10
        }
    );
    // Linked with `.tbss` above the value, and at 8, below it: a
    // thread-local offset either way, by the symbol's type.
    for base in [0x4080_0000, 8] {
        let bytes = linked(relocatable.clone(), base, false);
        let image = Executable::read(&bytes).unwrap();
        let t = image.contents().symbol("t").unwrap();
        assert_eq!(
            t.place,
            Place::ThreadLocal {
                section: tbss,
                offset: 0x10
            },
            "{base:#x}"
        );
        assert_eq!(t.section(), Some(tbss));
    }
}

#[test]
fn a_common_symbols_value_is_its_alignment() {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    writer.add_symbol(WriteSymbol {
        name: b"c".to_vec(),
        value: 8,
        size: 4,
        kind: object::SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Common,
        flags: SymbolFlags::None,
    });
    let bytes = writer.write().unwrap();
    let object = Object::read(&bytes).unwrap();
    let c = object
        .contents()
        .raw_symbols()
        .find(|s| s.name == Some(b"c".as_slice()))
        .unwrap();
    assert_eq!((c.place, c.value), (Place::Common, 8));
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
    assert!(matches!(items[0].2, Some(Reason::NotElf(_))));
    assert_eq!(items[1].2, Some(Reason::Bitcode(raw_bitcode)));
    assert!(matches!(items[2].2, Some(Reason::Malformed(..))));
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
    assert!(Archive::read(b"!<arch>\nnot a member header").is_err());
}

#[test]
fn a_member_that_is_no_object_becomes_an_error_naming_it() {
    let bytes = archive(b"!<arch>\n", &[("script.ld", b"SECTIONS {}\n")]);
    let not = Archive::read(&bytes)
        .unwrap()
        .members()
        .next()
        .unwrap()
        .err()
        .unwrap();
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
    let elf = Executable::read(&bytes).unwrap();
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
    // `EF_RISCV_FLOAT_ABI_SINGLE | EF_RISCV_RVE`, as the file holds it.
    assert_eq!(elf.contents().header_flags(), 0x2 | 0x8);
    assert_eq!(elf.header().machine, 243);
    let data = elf.section_by_name(".dat").unwrap();
    assert_eq!((data.kind, data.file_offset), (SectionKind::Program, 116));
    assert!(data.writable && data.allocated && !data.executable);
    assert_eq!(
        elf.section_by_name(".shs").unwrap().kind,
        SectionKind::Other(3)
    );
    // No symbol table at all.
    assert_eq!(elf.contents().symbol_table_section(), None);
    assert_eq!(elf.contents().dynamic_symbols().count(), 0);
}

#[test]
fn a_relocatable_object_names_its_symbol_table_section() {
    let bytes = object();
    let object = Object::read(&bytes).unwrap();
    let elf = object.contents();
    let table = elf.symbol_table_section().unwrap();
    assert_eq!(elf.section(table).unwrap().kind, SectionKind::SymbolTable);
    assert_eq!(elf.header_flags(), 0);
}

#[test]
fn section_views_share_raw_flags_including_tls() {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 4], 4);
    let data = writer.section_id(StandardSection::Tls);
    writer.append_section_data(data, &[0; 4], 4);
    let bytes = writer.write().unwrap();
    let object = Object::read(&bytes).unwrap();
    let elf = object.contents();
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
    let object = Object::read(&bytes).unwrap();
    let elf = object.contents();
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

#[test]
fn a_section_holds_the_addresses_and_words_of_its_range_alone() {
    let bytes = executable();
    let elf = Executable::read(&bytes).unwrap();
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
    let file = Executable::read(&header).unwrap();
    assert_eq!(file.entry(), 0x2f00_0000);
}

#[test]
fn a_relocation_section_is_read_as_its_own_table() {
    let relocatable = object();
    let object = Object::read(&relocatable).unwrap();
    let contents = object.contents();
    let text = contents.section_by_name(".text").unwrap().index;
    let rela = contents
        .sections()
        .find(|s| s.relocates == Some(text))
        .unwrap();
    assert_eq!(
        Some(SectionIndex::new(rela.links)),
        contents.symbol_table_section()
    );
    let data = contents.symbols().find(|s| s.name == "data").unwrap().index;
    let records = |contents: &Contents<'_>| {
        contents
            .relocation_records(rela.index)
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r.index,
                    r.relocation.offset,
                    r.relocation.r_type,
                    r.relocation.target,
                )
            })
            .collect::<Vec<_>>()
    };
    let expected = [
        (0, 0, object::elf::R_RISCV_HI20.0, Target::Symbol(data)),
        (1, 4, object::elf::R_RISCV_LO12_I.0, Target::Symbol(data)),
    ];
    assert_eq!(records(contents), expected);
    assert!(
        contents
            .relocation_records(rela.index)
            .unwrap()
            .iter()
            .all(|r| r.relocation.section == text && !r.relocation.implicit_addend)
    );
    // Linked at 0x1000: the same records at the same places.
    let bytes = linked(relocatable.clone(), 0x1000, true);
    let image = Executable::read(&bytes).unwrap();
    assert_eq!(records(image.contents()), expected);
    // A section of another type has no records.
    assert!(contents.relocation_records(text).is_err());
}

#[test]
fn raw_symbols_keep_their_value_binding_and_type() {
    let bytes = object();
    let object = Object::read(&bytes).unwrap();
    let contents = object.contents();
    let raw = |name: &[u8]| {
        contents
            .raw_symbols()
            .find(|s| s.name == Some(name))
            .unwrap()
    };
    let h = raw(b"h");
    assert_eq!(
        (h.value, h.binding, h.symbol_type),
        (8, object::elf::STB_GLOBAL.0, object::elf::STT_FUNC.0)
    );
    let data = raw(b"data");
    assert_eq!(
        (data.binding, data.symbol_type),
        // The writer gives an undefined symbol no type.
        (object::elf::STB_GLOBAL.0, object::elf::STT_NOTYPE.0)
    );
    let last = contents.raw_symbols().map(|s| s.index).max().unwrap();
    assert_eq!(contents.symbol_count(), last.get() + 1);
    assert_eq!(contents.raw_symbol_at(h.index).unwrap(), h);
    // No dynamic symbol table, no entry of one.
    assert_eq!(contents.dynamic_symbol_table_section(), None);
    assert!(contents.raw_dynamic_symbol_at(SymbolIndex::new(1)).is_err());
}

#[test]
fn a_compressed_section_says_so() {
    let mut bytes = object();
    let text = Object::read(&bytes)
        .unwrap()
        .contents()
        .section_by_name(".text")
        .unwrap()
        .index;
    assert!(
        !Object::read(&bytes)
            .unwrap()
            .contents()
            .section(text)
            .unwrap()
            .compressed
    );
    // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_flags at 0x08.
    let table = u32::from_le_bytes(bytes[0x20..0x24].try_into().unwrap()) as usize;
    let entry = u16::from_le_bytes(bytes[0x2e..0x30].try_into().unwrap()) as usize;
    let at = table + text.get() * entry + 0x08;
    let flags = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    bytes[at..at + 4].copy_from_slice(
        &(flags | u32::try_from(object::elf::SHF_COMPRESSED.0).unwrap()).to_le_bytes(),
    );
    let object = Object::read(&bytes).unwrap();
    let section = object.contents().section(text).unwrap();
    assert!(section.compressed && section.executable);
}

#[test]
fn a_symbol_table_whose_entry_0_is_not_null_is_refused() {
    let bytes = object();
    let symbols = Object::read(&bytes)
        .unwrap()
        .contents()
        .sections()
        .find(|s| s.kind == SectionKind::SymbolTable)
        .map(|s| usize::try_from(s.file_offset).unwrap())
        .unwrap();
    // Elf32_Sym: st_name at 0, st_value at 4, st_size at 8, st_info at 12,
    // st_other at 13, st_shndx at 14: each made nonzero on its own.
    for field in [0, 4, 8, 12, 13, 14] {
        let mut bytes = bytes.clone();
        bytes[symbols + field] = 1;
        for error in [
            File::read(&bytes).err().unwrap(),
            Object::read(&bytes).err().unwrap(),
        ] {
            assert!(
                error.to_string().contains("null symbol"),
                "{field}: {error}"
            );
        }
        let archive = archive(b"!<arch>\n", &[("bad.o", &bytes)]);
        assert!(
            matches!(
                items(&archive).as_slice(),
                [(0, _, Some(Reason::Malformed(..)))]
            ),
            "{field}"
        );
    }
    // The executable: the same rule.
    let mut image = linked(bytes, 0x1000, true);
    image[symbols + 4] = 1;
    let error = Executable::read(&image).err().unwrap().to_string();
    assert!(error.contains("null symbol"), "{error}");
}

/// `bytes` with the 32-bit word at `at` set to `value`.
fn patched(mut bytes: Vec<u8>, at: usize, value: u32) -> Vec<u8> {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    bytes
}

#[test]
fn a_section_or_segment_past_the_end_of_the_file_is_refused() {
    let relocatable = object();
    let text = Object::read(&relocatable)
        .unwrap()
        .contents()
        .section_by_name(".text")
        .unwrap()
        .index;
    // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_name at 0x00,
    // sh_offset at 0x10.
    let table = u32::from_le_bytes(relocatable[0x20..0x24].try_into().unwrap()) as usize;
    let entry = u16::from_le_bytes(relocatable[0x2e..0x30].try_into().unwrap()) as usize;
    let header = table + text.get() * entry;
    let image = linked(relocatable.clone(), 0x1000, true);
    for (at, expected) in [
        (header + 0x10, "past the end"),
        (header, "no readable name"),
    ] {
        let bytes = patched(relocatable.clone(), at, 0x00ff_ffff);
        for error in [
            File::read(&bytes).err().unwrap(),
            Object::read(&bytes).err().unwrap(),
        ] {
            assert!(error.to_string().contains(expected), "{error}");
        }
        let error = Executable::read(&patched(image.clone(), at, 0x00ff_ffff))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains(expected), "{error}");
        let archive = archive(b"!<arch>\n", &[("bad.o", &bytes)]);
        assert!(matches!(
            items(&archive).as_slice(),
            [(0, _, Some(Reason::Malformed(..)))]
        ));
    }
    // The executable's `PT_LOAD`: p_offset at 52 + 4.
    let image = patched(executable(), 56, 0x00ff_ffff);
    for error in [
        File::read(&image).err().unwrap(),
        Executable::read(&image).err().unwrap(),
    ] {
        assert!(error.to_string().contains("segment"), "{error}");
    }
}

#[test]
fn a_symbol_of_a_missing_section_or_a_wrong_table_stride_is_refused() {
    let bytes = object();
    let symbols = Object::read(&bytes)
        .unwrap()
        .contents()
        .sections()
        .find(|s| s.kind == SectionKind::SymbolTable)
        .unwrap();
    // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_entsize at 0x24.
    let table = u32::from_le_bytes(bytes[0x20..0x24].try_into().unwrap()) as usize;
    let entry = u16::from_le_bytes(bytes[0x2e..0x30].try_into().unwrap()) as usize;
    let stride = table + symbols.index.get() * entry + 0x24;
    // Elf32_Sym of entry 1: st_shndx at 16 + 14.
    let first = usize::try_from(symbols.file_offset).unwrap() + 16 + 14;
    for (bytes, expected) in [
        (patched(bytes.clone(), stride, 1), "entries of 1 bytes"),
        (
            {
                let mut bytes = bytes.clone();
                bytes[first..first + 2].copy_from_slice(&100u16.to_le_bytes());
                bytes
            },
            "names section 100",
        ),
    ] {
        for error in [
            File::read(&bytes).err().unwrap(),
            Object::read(&bytes).err().unwrap(),
        ] {
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}

#[test]
fn a_linked_section_reads_its_own_alignment() {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    for (name, align) in [(".one", 1), (".four", 4), (".sixty_four", 64)] {
        let section = writer.add_section(
            Vec::new(),
            name.as_bytes().to_vec(),
            object::SectionKind::ReadOnlyData,
        );
        writer.append_section_data(section, &[0; 8], align);
    }
    let bytes = linked(writer.write().unwrap(), 0x1000, false);
    let elf = Executable::read(&bytes).unwrap();
    for (name, align) in [(".one", 1), (".four", 4), (".sixty_four", 64)] {
        let section = elf.sections().find(|s| s.name == name).unwrap();
        assert_eq!(section.align, align, "{name}");
    }
}
