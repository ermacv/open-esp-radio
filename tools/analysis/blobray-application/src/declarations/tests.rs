use super::*;
use oer_tools_analysis_riscv_model::{
    AbstractValue, ArtifactId, Expression, ObjectId, ObjectLocation, RecordPolicy, SymbolId,
    SymbolTableKind,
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
    let c = &mut Work::new(u64::MAX);
    let facts = FunctionIndex::<oer_tools_analysis_riscv_decode::Section>::new(
        records,
        RecordPolicy::Dictionary,
        c,
    )?;
    let mut checks = Checks::new(declarations);
    checks.function(&function("writer"), records, &facts, c)?;
    checks.finish()
}

/// A store of `value` (an analysis value) at `address`.
fn store_of(offset: u64, address: u32, value: AbstractValue) -> FunctionRecord {
    FunctionRecord::MemoryAccess {
        offset,
        access: MemoryKind::Store,
        width: 4,
        address: AbstractValue::ImageAddress { address },
        value: Some(value),
        relocation: None,
    }
}

#[test]
fn a_store_of_the_declared_value_agrees_and_is_listed() {
    let found = checked(&[word(0x100, 7)], &[store(0x10, 4, 0x100, Some(7))]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].agreeing.len(), 1);
    assert_eq!(found[0].agreeing[0].offset, 0x10);
}

#[test]
fn a_store_of_another_known_value_or_part_of_the_word_refuses_it_naming_the_store() {
    let alternatives = |values: &[u32]| AbstractValue::Alternatives {
        values: oer_tools_analysis_riscv_model::ValueAlternatives::new(
            values
                .iter()
                .map(|&value| oer_tools_analysis_riscv_model::ValueAlternative::Constant { value })
                .collect(),
        )
        .unwrap(),
    };
    // One alternative another known value, the other one the analysis does
    // not know: it may write the other value.
    let partly = AbstractValue::Alternatives {
        values: oer_tools_analysis_riscv_model::ValueAlternatives::new(vec![
            oer_tools_analysis_riscv_model::ValueAlternative::Constant { value: 8 },
            oer_tools_analysis_riscv_model::ValueAlternative::EntryStack { offset: -8 },
        ])
        .unwrap(),
    };
    for records in [
        vec![store(0x14, 4, 0x100, Some(8))],
        vec![store_of(0x14, 0x100, alternatives(&[7, 8]))],
        vec![store_of(0x14, 0x100, partly)],
        vec![store(0x14, 1, 0x102, Some(7))],
        vec![store(0x14, 1, 0x102, None)],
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
fn a_store_of_the_whole_word_of_an_unknown_value_is_listed_unchecked_and_refuses_nothing() {
    // `writer`'s own a0, and a value the analysis holds nothing of.
    let records = [
        FunctionRecord::Expression {
            id: 0,
            offset: u64::MAX,
            expression: Expression::EntryRegister { register: 10 },
        },
        store_of(0x20, 0x100, AbstractValue::Expression { id: 0 }),
        store(0x24, 4, 0x100, None),
    ];
    let found = checked(&[word(0x100, 7)], &records).unwrap();
    assert!(found[0].agreeing.is_empty());
    let unchecked: Vec<_> = found[0]
        .unchecked
        .iter()
        .map(|store| (store.offset, store.value.clone()))
        .collect();
    assert_eq!(
        unchecked,
        [
            (0x20, Term::EntryArgument { index: 0 }),
            (0x24, Term::Unknown)
        ]
    );
    // Into a range, the same store refuses it.
    let error = checked(&[bytes(0x100, 4)], &records).unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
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
    assert_eq!(
        read(&records, &mut Work::new(u64::MAX)).unwrap(),
        [DeclarationIndex::new(0), DeclarationIndex::new(1)]
    );
}
