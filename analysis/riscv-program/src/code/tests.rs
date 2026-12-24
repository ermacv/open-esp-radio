use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolScope};
use oer_analysis_elf::Object;
use oer_portable_values_address_space::Offset;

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

#[test]
fn symbols_at_one_address_are_one_function_with_every_name() {
    let bytes = object();
    let linked = linked(bytes, 0);
    let elf = Executable::read(&linked).unwrap();
    let functions = functions(&elf).unwrap();
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0].names, ["f", "g"]);
    assert_eq!(
        (functions[0].address.get(), functions[0].size.get()),
        (0, 8)
    );
    assert_eq!(functions[1].names, ["h"]);
    assert_eq!(functions[1].label(), "h");
}

#[test]
fn relocatable_code_carries_its_relocation_sites() {
    let bytes = object();
    let elf = Object::read(&bytes).unwrap();
    let code = code(elf.contents(), "a.o").unwrap();
    let f = code.iter().find(|c| c.name == "f").unwrap();
    assert_eq!(f.bytes.len(), 8);
    assert_eq!(
        f.sites,
        [
            Site {
                offset: Offset::of_field("test", 0).unwrap(),
                r_type: object::elf::R_RISCV_HI20.0,
                reference: Reference::Symbol("data".into()),
            },
            Site {
                offset: Offset::of_field("test", 4).unwrap(),
                r_type: object::elf::R_RISCV_LO12_I.0,
                reference: Reference::Symbol("data".into()),
            },
        ]
    );
    let h = code.iter().find(|c| c.name == "h").unwrap();
    assert!(h.sites.is_empty());
}

/// `bytes` with the address of its section `name` set to `address`: what a
/// file may say that no linker writes.
fn at_address(mut bytes: Vec<u8>, name: &str, address: u64) -> Vec<u8> {
    let index = Object::read(&bytes)
        .unwrap()
        .contents()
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
    let at = table + index.get() * entry + sh_addr;
    bytes[at..at + width].copy_from_slice(&address.to_le_bytes()[..width]);
    bytes
}

/// `bytes`, a relocatable object of either class, as a linked executable
/// at `base`: its type `ET_EXEC`, every allocated section's address `base`
/// and each of their symbols' values moved by `base`, as a link writes
/// them.
fn linked(mut bytes: Vec<u8>, base: u64) -> Vec<u8> {
    let (sections, symbols) = {
        let object = Object::read(&bytes).unwrap();
        let contents = object.contents();
        let sections: Vec<usize> = contents
            .sections()
            .filter(|s| s.allocated)
            .map(|s| s.index.get())
            .collect();
        let symbols = contents
            .sections()
            .find(|s| s.kind == oer_analysis_elf::SectionKind::SymbolTable)
            .map(|s| (s.file_offset as usize, s.data.len()))
            .unwrap();
        (sections, symbols)
    };
    let wide = bytes[4] == 2;
    let field = |bytes: &[u8], at: usize, width: usize| {
        let mut value = [0; 8];
        value[..width].copy_from_slice(&bytes[at..at + width]);
        u64::from_le_bytes(value)
    };
    let add = |bytes: &mut Vec<u8>, at: usize, width: usize| {
        let value = field(bytes, at, width).wrapping_add(base);
        bytes[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
    };
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    // e_shoff, e_shentsize and sh_addr, and a symbol's st_shndx, st_value
    // and size, by class.
    let (table, entry, sh_addr, width) = if wide {
        (field(&bytes, 0x28, 8), field(&bytes, 0x3a, 2), 0x10, 8)
    } else {
        (field(&bytes, 0x20, 4), field(&bytes, 0x2e, 2), 0x0c, 4)
    };
    let (table, entry) = (table as usize, entry as usize);
    for &index in &sections {
        add(&mut bytes, table + index * entry + sh_addr, width);
    }
    let (shndx, value, size) = if wide { (6, 8, 24) } else { (14, 4, 16) };
    let (at, length) = symbols;
    for symbol in (at..at + length).step_by(size) {
        if sections.contains(&(field(&bytes, symbol + shndx, 2) as usize)) {
            add(&mut bytes, symbol + value, width);
        }
    }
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
        functions(&Executable::read(&linked(bytes, 0)).unwrap())
            .unwrap_err()
            .to_string(),
        "function symbol far: its address 0xfffffffffffffffe and size 0x4 pass the address space"
    );
    // Without it the image's functions are read.
    let bytes = linked(wide_object(|_, _| {}), 0);
    let functions = functions(&Executable::read(&bytes).unwrap()).unwrap();
    assert_eq!(
        functions
            .iter()
            .map(|function| (
                function.label(),
                function.address.get(),
                function.size.get()
            ))
            .collect::<Vec<_>>(),
        [("entry".to_owned(), 0, 8), ("f".to_owned(), 8, 8)]
    );
}

#[test]
fn a_function_at_an_address_beyond_rv32_is_refused() {
    // A sizeless `entry` at the start of a section the file puts at the last
    // sixteen bytes but eight: an executable's symbol lies in its section,
    // so its address is past RV32's before the section's end is.
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv64, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 16], 4);
    writer.add_symbol(WriteSymbol {
        name: b"entry".to_vec(),
        value: 0,
        size: 0,
        kind: object::SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    let bytes = linked(writer.write().unwrap(), u64::MAX - 7);
    assert_eq!(
        functions(&Executable::read(&bytes).unwrap())
            .unwrap_err()
            .to_string(),
        "symbol value 0xfffffffffffffff8 lies beyond RV32's 32 bits"
    );
}

#[test]
fn an_object_s_function_is_at_its_place_whatever_its_section_s_address() {
    // A relocatable object's values are places in their sections: an
    // address the file gives its `.text` moves nothing.
    let bytes = at_address(object(), ".text", 0x1000);
    let object = Object::read(&bytes).unwrap();
    let code = code(object.contents(), "a.o").unwrap();
    let f = code.iter().find(|c| c.name == "f").unwrap();
    assert_eq!(
        f.bytes,
        &object.contents().section_by_name(".text").unwrap().data[..8]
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
                            r_type: object::elf::R_RISCV_32,
                        },
                    },
                )
                .unwrap();
        });
        let elf = Object::read(&bytes).unwrap();
        code(elf.contents(), "a.o").map(|code| {
            let f = code.iter().find(|code| code.name == "f").unwrap();
            f.sites.clone()
        })
    };
    let site = |local| Site {
        offset: Offset::of_field("test", 4).unwrap(),
        r_type: object::elf::R_RISCV_32.0,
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
                        r_type: object::elf::R_RISCV_32,
                    },
                },
            )
            .unwrap();
    });
    assert_eq!(
        code(Object::read(&bytes).unwrap().contents(), "a.o")
            .unwrap_err()
            .to_string(),
        "a.o: f: the relocation at 0xc names a position outside the address space"
    );
}

#[test]
fn a_sized_function_below_its_section_is_refused_by_name_where_its_code_is_taken() {
    // `f`, a `ret`, alone in `.text`; then `.text` at 0x1000 with `f`'s
    // value kept, below it.
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &0x0000_8067_u32.to_le_bytes(), 4);
    writer.add_symbol(WriteSymbol {
        name: b"f".to_vec(),
        value: 0,
        size: 4,
        kind: object::SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    let mut bytes = at_address(writer.write().unwrap(), ".text", 0x1000);
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    let image = oer_analysis_elf::Executable::read(&bytes).unwrap();
    let error = code(image.contents(), "image").unwrap_err().to_string();
    assert!(
        error.contains("function f at 0x0 lies below its section"),
        "{error}"
    );
}

#[test]
fn a_mapping_symbol_is_no_function_and_another_name_with_a_dollar_is_one() {
    let bytes = wide_object(|writer, text| {
        for name in [&b"$x"[..], b"$xrv32i2p1", b"$d.4", b"$custom"] {
            writer.add_symbol(WriteSymbol {
                name: name.to_vec(),
                value: 4,
                size: 4,
                kind: object::SymbolKind::Text,
                scope: SymbolScope::Compilation,
                weak: false,
                section: SymbolSection::Section(text),
                flags: SymbolFlags::None,
            });
        }
    });
    let functions = functions(&Executable::read(&linked(bytes, 0)).unwrap()).unwrap();
    let names: Vec<String> = functions
        .iter()
        .flat_map(|function| function.names.clone())
        .collect();
    assert!(names.contains(&"$custom".to_owned()), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("$x") || name.starts_with("$d")),
        "{names:?}"
    );
}

/// A static table whose symbol the archive lost is its section's; a table with its
/// symbol is the symbol's alone; zeros the file does not hold are an object without
/// bytes; a file's texts are none.
#[test]
fn a_data_object_is_its_symbol_s_or_its_section_s() {
    use object::SectionKind as Kind;
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let mut section = |name: &str, kind, bytes: &[u8]| {
        let id = writer.add_section(vec![], name.into(), kind);
        writer.append_section_data(id, bytes, 4);
        id
    };
    section(".rodata.table.5", Kind::ReadOnlyData, &[1, 2, 3, 4]);
    section(".rodata_log.12", Kind::ReadOnlyData, &[7]);
    let named = section(".rodata.kept", Kind::ReadOnlyData, &[5; 8]);
    section(".rodata.str1.4", Kind::ReadOnlyString, b"text\0");
    let zeroed = writer.add_section(vec![], b".bss.state".to_vec(), Kind::UninitializedData);
    writer.append_section_bss(zeroed, 16, 4);
    writer.add_symbol(WriteSymbol {
        name: b"kept".to_vec(),
        value: 4,
        size: 4,
        kind: object::SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(named),
        flags: SymbolFlags::None,
    });
    let bytes = writer.write().unwrap();
    let file = Object::read(&bytes).unwrap();
    let mut found: Vec<_> = objects(file.contents(), "a.o")
        .unwrap()
        .into_iter()
        .map(|object| (object.name, object.size.get(), object.bytes.to_vec()))
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            (".rodata_log.12", 1, vec![7]),
            ("kept", 4, vec![5; 4]),
            ("state", 16, vec![]),
            ("table.5", 4, vec![1, 2, 3, 4]),
        ]
    );
}
