use super::*;
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, Symbol, SymbolSection},
};

/// An object that defines the function `entry` and the data `table`, and
/// references `imported`.
fn object() -> Executable {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text.entry".to_vec(), SectionKind::Text);
    object.append_section_data(text, &0x0000_8067_u32.to_le_bytes(), 4);
    let data = object.add_section(Vec::new(), b".data".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[0; 4], 4);
    for (name, kind, section, size) in [
        (
            &b"entry"[..],
            SymbolKind::Text,
            SymbolSection::Section(text),
            4,
        ),
        (b"table", SymbolKind::Data, SymbolSection::Section(data), 4),
        (b"imported", SymbolKind::Text, SymbolSection::Undefined, 0),
    ] {
        object.add_symbol(Symbol {
            name: name.to_vec(),
            value: 0,
            size,
            kind,
            scope: SymbolScope::Linkage,
            weak: false,
            section,
            flags: SymbolFlags::None,
        });
    }
    Executable::new(object.write().unwrap())
}

fn named(option: &'static str, held: Held, names: &[&str]) -> Named {
    Named {
        option,
        held,
        names: names.iter().map(|name| (*name).to_owned()).collect(),
    }
}

fn refuse(options: &[Named]) -> Result<()> {
    let memory = WorkingMemory::new(64 << 20)?;
    refuse_absent(&[object()], options, &memory, &mut || Ok(()))
}

#[test]
fn a_function_is_a_defined_text_symbol_and_a_symbol_any_entry() {
    refuse(&[
        named("--function", Held::Function, &["entry"]),
        named("--symbol", Held::Symbol, &["entry", "table", "imported"]),
    ])
    .expect("every name is held");
    for absent in ["table", "imported", "nothing"] {
        let error =
            refuse(&[named("--function", Held::Function, &["entry", absent])]).expect_err(absent);
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(
            error.message,
            format!("--function {absent}: no input holds these names")
        );
    }
}

#[test]
fn the_refusal_names_every_absent_name_by_its_option() {
    let error = refuse(&[
        named("--symbol", Held::Symbol, &["imported", "gone", "lost"]),
        named("--call-results", Held::Symbol, &["table"]),
        named("--function", Held::Function, &["imported"]),
    ])
    .expect_err("absent names");
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        error.message,
        "--symbol gone, lost; --function imported: no input holds these names"
    );
}

#[test]
fn without_names_no_input_is_read() {
    let memory = WorkingMemory::new(64 << 20).unwrap();
    let mut read = 0;
    refuse_absent(
        &[object()],
        &[named("--function", Held::Function, &[])],
        &memory,
        &mut || {
            read += 1;
            Ok(())
        },
    )
    .expect("nothing to refuse");
    assert_eq!(read, 0);
}

#[test]
fn a_name_absent_from_one_input_is_held_by_another() {
    let memory = WorkingMemory::new(64 << 20).unwrap();
    refuse_absent(
        &[Executable::new(b"not an object".to_vec()), object()],
        &[named("--function", Held::Function, &["entry"])],
        &memory,
        &mut || Ok(()),
    )
    .expect("the second input holds it");
}
