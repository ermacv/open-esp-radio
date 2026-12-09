use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolScope};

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
    let elf = Elf::parse(&bytes).unwrap();
    let functions = functions(&elf).unwrap();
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
    let code = code(&elf, "a.o").unwrap();
    let f = code.iter().find(|c| c.name == "f").unwrap();
    assert_eq!(f.bytes.len(), 8);
    assert_eq!(
        f.sites,
        [
            Site {
                offset: 0,
                r_type: object::elf::R_RISCV_HI20.0,
                reference: Reference::Symbol("data".into()),
            },
            Site {
                offset: 4,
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
        functions(&Elf::parse(&bytes).unwrap())
            .unwrap_err()
            .to_string(),
        "function symbol far: its address 0xfffffffffffffffe and size 0x4 pass the address space"
    );
    // Without it the object's functions are read.
    let bytes = wide_object(|_, _| {});
    let functions = functions(&Elf::parse(&bytes).unwrap()).unwrap();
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
        functions(&Elf::parse(&bytes).unwrap())
            .unwrap_err()
            .to_string(),
        "section .text: its address 0xfffffffffffffff8 and size 0x10 pass the address space"
    );
}

#[test]
fn a_function_below_its_section_is_refused_by_both_names() {
    let bytes = at_address(object(), ".text", 0x1000);
    assert_eq!(
        code(&Elf::parse(&bytes).unwrap(), "a.o")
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
                            r_type: object::elf::R_RISCV_32,
                        },
                    },
                )
                .unwrap();
        });
        let elf = Elf::parse(&bytes).unwrap();
        code(&elf, "a.o").map(|code| {
            let f = code.iter().find(|code| code.name == "f").unwrap();
            f.sites.clone()
        })
    };
    let site = |local| Site {
        offset: 4,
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
        code(&Elf::parse(&bytes).unwrap(), "a.o")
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
