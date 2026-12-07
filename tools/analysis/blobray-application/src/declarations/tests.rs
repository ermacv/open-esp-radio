use super::*;
use oer_tools_analysis_riscv_model::{
    ArtifactId, ObjectId, ObjectLocation, SymbolId, SymbolTableKind,
};

fn function(name: &str) -> LibraryFunction {
    LibraryFunction {
        input: 0,
        symbol: SymbolId {
            object: ObjectId {
                artifact: ArtifactId::of_bytes(b"library"),
                location: ObjectLocation::Standalone,
            },
            table: SymbolTableKind::Static,
            table_section: 1,
            index: 1,
        },
        name: Some(name.as_bytes().to_vec()),
    }
}

fn store(offset: u64, width: u8, address: u32, value: Option<u32>) -> FunctionRecord {
    FunctionRecord::MemoryAccess {
        offset,
        access: MemoryKind::Store,
        width,
        address: AbstractValue::ImageAddress { address },
        value: Some(
            value.map_or(AbstractValue::Unknown, |value| AbstractValue::Constant {
                value,
            }),
        ),
        relocation: None,
    }
}

fn word(address: u32, value: u32) -> Declaration {
    Declaration {
        declared: Declared::Word { address, value },
        source: "word".into(),
    }
}

fn bytes(start: u32, length: u32) -> Declaration {
    Declaration {
        declared: Declared::Bytes { start, length },
        source: "range".into(),
    }
}

fn checked(declarations: &[Declaration], records: &[FunctionRecord]) -> Result<Vec<Checked>> {
    let mut checks = Checks::new(declarations);
    checks.function(&function("writer"), records, &mut Work::new(u64::MAX))?;
    checks.finish()
}

#[test]
fn a_store_of_the_declared_value_agrees_and_is_listed() {
    let found = checked(&[word(0x100, 7)], &[store(0x10, 4, 0x100, Some(7))]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].agreeing.len(), 1);
    assert_eq!(found[0].agreeing[0].offset, 0x10);
}

#[test]
fn a_store_of_another_value_or_part_of_the_word_refuses_it_naming_the_store() {
    for records in [
        vec![store(0x14, 4, 0x100, Some(8))],
        vec![store(0x14, 4, 0x100, None)],
        vec![store(0x14, 1, 0x102, Some(7))],
    ] {
        let error = checked(&[word(0x100, 7)], &records).unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict);
        assert!(error.message.contains("`word`"), "{}", error.message);
        assert!(
            error.message.contains("0x14 in writer"),
            "{}",
            error.message
        );
    }
}

#[test]
fn any_store_into_a_declared_range_refuses_it() {
    let error = checked(&[bytes(0x200, 16)], &[store(0x18, 4, 0x20c, Some(0))]).unwrap_err();
    assert!(error.message.contains("`range`") && error.message.contains("0x18 in writer"));
    // Next to the range, and at an unknown address: no refusal.
    let unplaced = FunctionRecord::MemoryAccess {
        offset: 0x1c,
        access: MemoryKind::Store,
        width: 4,
        address: AbstractValue::Unknown,
        value: None,
        relocation: None,
    };
    let found = checked(
        &[bytes(0x200, 16)],
        &[store(0x18, 4, 0x210, Some(0)), unplaced],
    )
    .unwrap();
    assert!(found[0].agreeing.is_empty());
}

#[test]
fn the_declarations_a_function_read_are_named_once_each() {
    let records = [
        FunctionRecord::DeclaredRead {
            offset: 4,
            declaration: 1,
        },
        FunctionRecord::DeclaredRead {
            offset: 8,
            declaration: 0,
        },
        FunctionRecord::DeclaredRead {
            offset: 12,
            declaration: 1,
        },
    ];
    assert_eq!(read(&records, &mut Work::new(u64::MAX)).unwrap(), [0, 1]);
}
