use super::*;
use object::write::{Object, StandardSection, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolScope};

/// A static executable at address zero with `functions`, each a name, a start
/// and a size, and without debug information.
fn executable(functions: &[(&str, u64, u64)]) -> Vec<u8> {
    let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &[0; 0x100], 4);
    for (name, value, size) in functions {
        writer.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: *value,
            size: *size,
            kind: object::SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    }
    let mut bytes = writer.write().unwrap();
    // `e_type`: ET_EXEC in place of the relocatable object's.
    bytes[16..18].copy_from_slice(&2_u16.to_le_bytes());
    bytes
}

fn name(images: &Images, address: u32) -> Option<String> {
    images
        .at(Address::new(address))
        .unwrap()
        .map(|site| site.function)
}

#[test]
fn an_address_is_of_the_function_that_holds_it() {
    let elf = executable(&[
        ("entry", 0x00, 0),
        ("part", 0x10, 4),
        ("whole", 0x10, 0x20),
        ("last", 0x40, 8),
    ]);
    let images = Images::read(&[NamedImage {
        name: "",
        elf: &elf,
    }])
    .unwrap();
    let whole = Some("whole".to_owned());
    // Assembly without a size lasts to the next symbol; of two names of one
    // address the longer is the function's.
    assert_eq!(name(&images, 0x0e), Some("entry".to_owned()));
    assert_eq!(name(&images, 0x10), whole);
    assert_eq!(name(&images, 0x2f), whole);
    assert_eq!(name(&images, 0x30), None, "between two functions");
    assert_eq!(name(&images, 0x47), Some("last".to_owned()));
    assert_eq!(name(&images, 0x48), None);
}

#[test]
fn a_second_image_names_what_the_first_does_not_and_marks_it() {
    let image = executable(&[("send", 0x00, 0x20)]);
    let rom = executable(&[("memcpy", 0x00, 0x40)]);
    let images = Images::read(&[
        NamedImage {
            name: "",
            elf: &image,
        },
        NamedImage {
            name: "rom",
            elf: &rom,
        },
    ])
    .unwrap();
    assert_eq!(name(&images, 0x04), Some("send".to_owned()));
    assert_eq!(name(&images, 0x24), Some("[rom] memcpy".to_owned()));
}

#[test]
fn a_file_that_is_no_executable_is_refused() {
    let mut object = executable(&[("send", 0x00, 0x20)]);
    object[16..18].copy_from_slice(&1_u16.to_le_bytes());
    let file = |elf| [NamedImage { name: "", elf }];
    assert!(Images::read(&file(&object)).is_err());
    assert!(Images::read(&file(b"no ELF")).is_err());
}
