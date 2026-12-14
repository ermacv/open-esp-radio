use oer_tools_analysis_riscv_model::Work;
use std::sync::Arc;

use oer_tools_analysis_riscv_model::{
    AbstractValue, ArtifactId, Expression, FunctionRecord, FunctionRelocation, ObjectId,
    ObjectLocation, ReferenceKind, ReferenceTarget, SymbolDefinition, SymbolId, SymbolTableKind,
    ValueAlternative, ValueAlternatives,
};

use super::{ArgumentValue, CallSite};
use oer_tools_analysis_blobray_domain::UnknownCause;

fn symbol(index: u64) -> SymbolId {
    SymbolId {
        object: ObjectId {
            artifact: ArtifactId::of_bytes(b"library"),
            location: ObjectLocation::ArchiveMember { ordinal: 0 },
        },
        table: SymbolTableKind::Static,
        table_section: 9,
        index,
    }
}

fn reference(offset: u64, name: &str, index: u64, kind: ReferenceKind) -> FunctionRecord {
    let target = Arc::new(ReferenceTarget {
        binding: 1,
        definition: SymbolDefinition::Undefined,
        symbol: symbol(index),
        name: name.as_bytes().to_vec(),
        section: None,
        offset: 0,
        symbol_type: 2,
    });
    FunctionRecord::Reference {
        raw: Box::new(FunctionRelocation {
            section: 1,
            index: 0,
            offset,
            relocation_type: 19,
            addend: Some(0),
            target: target.clone(),
        }),
        reference_kind: kind,
        target,
        addend: Some(0),
        paired: None,
        known: true,
    }
}

fn inputs(offset: u64, arguments: &[(usize, AbstractValue)]) -> FunctionRecord {
    let mut registers = vec![AbstractValue::Unknown; 32];
    for (register, value) in arguments {
        registers[*register] = value.clone();
    }
    FunctionRecord::CallInputs { offset, registers }
}

fn constant(value: u32) -> AbstractValue {
    AbstractValue::Constant { value }
}

#[test]
fn a_relocated_call_reports_each_argument_kind() {
    let records = vec![
        reference(0x10, "dev_param", 2, ReferenceKind::Address),
        FunctionRecord::Expression {
            id: 5,
            offset: 0,
            expression: Expression::EntryRegister { register: 10 },
        },
        reference(0x28, "bus_write", 1, ReferenceKind::Call),
        inputs(
            0x2c,
            &[
                (10, constant(0x67)),
                (11, constant(1)),
                (12, AbstractValue::Expression { id: 5 }),
                (
                    13,
                    AbstractValue::Alternatives {
                        values: ValueAlternatives::new(vec![
                            ValueAlternative::Constant { value: 4 },
                            ValueAlternative::Constant { value: 5 },
                        ])
                        .unwrap(),
                    },
                ),
                (
                    14,
                    AbstractValue::Symbol {
                        symbol: symbol(2),
                        addend: 0xef,
                    },
                ),
            ],
        ),
        reference(0x40, "bus_write", 1, ReferenceKind::Call),
        reference(0x50, "dev_other", 3, ReferenceKind::Call),
        inputs(0x54, &[(10, constant(9))]),
    ];
    let sites = call_sites(&records, &["bus_write".into()], None);
    assert_eq!(
        sites.len(),
        2,
        "two calls of the named function; dev_other is not named"
    );
    assert_eq!(
        sites[0].offset, 0x2c,
        "the register state is the jalr of the pair"
    );
    assert_eq!(
        sites[0].arguments,
        [
            ArgumentValue::Constant { value: 0x67 },
            ArgumentValue::Constant { value: 1 },
            ArgumentValue::EntryArgument { index: 0 },
            ArgumentValue::Alternatives {
                values: vec![
                    ArgumentValue::Constant { value: 4 },
                    ArgumentValue::Constant { value: 5 },
                ]
            },
            ArgumentValue::Symbol {
                name: b"dev_param".to_vec(),
                addend: 0xef,
            },
            unknown(UnknownCause::NoValue),
            unknown(UnknownCause::NoValue),
            unknown(UnknownCause::NoValue),
        ]
    );
    assert_eq!(
        sites[1],
        CallSite {
            offset: 0x44,
            target: b"bus_write".to_vec(),
            kind: crate::references::Kind::Relocation,
            destination: None,
            alternatives: None,
            arguments: Vec::new(),
        },
        "a call without retained register state says so instead of guessing; \
         its site is the pair's jalr, as for a call with state"
    );
}

#[test]
fn an_image_transfer_to_a_named_function_is_a_call_site() {
    let image = Vec::from([(0x2f82_a3a8, 0x2c, "bus_write_mask".to_string())]);
    let records = vec![
        FunctionRecord::Transfer {
            offset: 0x2f82_a64e,
            target: AbstractValue::ImageAddress {
                address: 0x2f82_a3a8,
            },
            call: true,
        },
        inputs(
            0x2f82_a64e,
            &[(10, constant(107)), (11, constant(1)), (12, constant(17))],
        ),
        FunctionRecord::Transfer {
            offset: 0x2f82_a700,
            target: AbstractValue::ImageAddress {
                address: 0x2f82_0000,
            },
            call: true,
        },
    ];
    let sites = call_sites(&records, &["bus_write_mask".into()], Some(&image));
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].offset, 0x2f82_a64e);
    assert_eq!(sites[0].target, b"bus_write_mask");
    assert_eq!(
        &sites[0].arguments[..3],
        [
            ArgumentValue::Constant { value: 107 },
            ArgumentValue::Constant { value: 1 },
            ArgumentValue::Constant { value: 17 },
        ]
    );
    assert!(call_sites(&records, &["bus_write_mask".into()], None).is_empty());
}

#[test]
fn a_jump_without_its_own_register_state_never_borrows_the_next_call() {
    let records = vec![
        reference(0x40, "bus_write", 1, ReferenceKind::Branch),
        reference(0x44, "other", 3, ReferenceKind::Call),
        inputs(0x44, &[(10, constant(9))]),
        inputs(0x48, &[(10, constant(7))]),
    ];
    assert_eq!(
        call_sites(&records, &["bus_write".into()], None),
        [CallSite {
            offset: 0x40,
            target: b"bus_write".to_vec(),
            kind: crate::references::Kind::Relocation,
            destination: None,
            alternatives: None,
            arguments: Vec::new(),
        }],
        "`j bus_write` at 0x40 has no state; 0x44 and 0x48 belong to other transfers"
    );
    let jal = vec![
        reference(0x40, "bus_write", 1, ReferenceKind::Branch),
        inputs(0x40, &[(10, constant(0x67))]),
    ];
    assert_eq!(
        call_sites(&jal, &["bus_write".into()], None)[0].arguments[0],
        ArgumentValue::Constant { value: 0x67 },
        "a linked `jal` relocation carries its own state"
    );
}

#[test]
fn late_dictionary_facts_and_duplicate_inputs_use_last_definitions() {
    let records = vec![
        reference(0x28, "callee", 1, ReferenceKind::Call),
        inputs(0x2c, &[(10, constant(9))]),
        inputs(
            0x2c,
            &[
                (10, AbstractValue::Expression { id: u32::MAX }),
                (
                    11,
                    AbstractValue::Symbol {
                        symbol: symbol(2),
                        addend: -8,
                    },
                ),
                (
                    12,
                    AbstractValue::Symbol {
                        symbol: symbol(3),
                        addend: 0,
                    },
                ),
            ],
        ),
        FunctionRecord::Expression {
            id: u32::MAX,
            offset: 0,
            expression: Expression::EntryRegister { register: 12 },
        },
        FunctionRecord::Expression {
            id: u32::MAX,
            offset: 0,
            expression: Expression::EntryRegister { register: 17 },
        },
        reference(0, "first", 2, ReferenceKind::Address),
        reference(0, "last", 2, ReferenceKind::Address),
    ];
    let sites = call_sites(&records, &["callee".into()], None);
    assert_eq!(
        &sites[0].arguments[..3],
        [
            ArgumentValue::EntryArgument { index: 7 },
            ArgumentValue::Symbol {
                name: b"last".to_vec(),
                addend: -8
            },
            ArgumentValue::Symbol {
                name: b"symbol3".to_vec(),
                addend: 0
            }
        ]
    );
}

const fn unknown(cause: UnknownCause) -> ArgumentValue {
    ArgumentValue::Unknown { cause }
}

#[test]
fn an_unknown_argument_names_what_the_analysis_holds_instead() {
    let records = vec![
        reference(0, "callee", 1, ReferenceKind::Branch),
        FunctionRecord::Expression {
            id: 4,
            offset: 0,
            // A load through its own value: a cycle stays a load.
            expression: Expression::Load {
                address: AbstractValue::Expression { id: 4 },
                width: 4,
                signed: false,
            },
        },
        FunctionRecord::Expression {
            id: 5,
            offset: 0,
            expression: Expression::CallResult {
                callsite: 0x24,
                register: 10,
            },
        },
        FunctionRecord::Expression {
            id: 6,
            offset: 0,
            expression: Expression::Integer {
                op: oer_tools_analysis_riscv_decode::IntegerOp::Add,
                left: AbstractValue::Expression { id: 5 },
                right: constant(4),
            },
        },
        inputs(
            0,
            &[
                (10, AbstractValue::Unknown),
                (11, AbstractValue::Expression { id: 4 }),
                (12, AbstractValue::Expression { id: 5 }),
                (13, AbstractValue::Expression { id: 6 }),
            ],
        ),
    ];
    assert_eq!(
        call_sites(&records, &["callee".into()], None)[0].arguments[..4],
        [
            unknown(UnknownCause::NoValue),
            unknown(UnknownCause::Load),
            unknown(UnknownCause::CallResult { callsite: 0x24 }),
            unknown(UnknownCause::Arithmetic),
        ]
    );
}

#[test]
fn incomplete_state_gives_no_arguments_and_a_missing_expression_fails() {
    use oer_tools_analysis_riscv_model::{ErrorCode, FunctionIndex, RecordPolicy};
    let mut records = vec![
        reference(0, "callee", 1, ReferenceKind::Branch),
        FunctionRecord::CallInputs {
            offset: 0,
            registers: vec![constant(7); 17],
        },
    ];
    assert!(
        call_sites(&records, &["callee".into()], None)[0]
            .arguments
            .is_empty()
    );
    // An argument naming an expression its function does not hold is a
    // broken record, not an unknown value.
    records.push(inputs(0, &[(10, AbstractValue::Expression { id: 999 })]));
    let facts = FunctionIndex::<oer_tools_analysis_riscv_decode::Section>::new(
        &records,
        RecordPolicy::Dictionary,
        &mut Work::new(u64::MAX),
    )
    .unwrap();
    let targets = crate::references::Targets::new(
        std::iter::empty::<crate::references::Target>(),
        &mut Work::new(u64::MAX),
    )
    .unwrap();
    let error = super::call_sites(
        &facts,
        &["callee".into()],
        &targets,
        &mut Work::new(u64::MAX),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{}", error.message);
}

fn call_sites(
    records: &[FunctionRecord],
    targets: &[String],
    image: Option<&[(u64, u64, String)]>,
) -> Vec<CallSite> {
    let facts = oer_tools_analysis_riscv_model::FunctionIndex::<
        oer_tools_analysis_riscv_decode::Section,
    >::new(
        records,
        oer_tools_analysis_riscv_model::RecordPolicy::Dictionary,
        &mut Work::new(u64::MAX),
    )
    .expect("navigation fixture should succeed");
    let entries = image
        .into_iter()
        .flatten()
        .filter(|(_, _, name)| targets.contains(name))
        .map(|(address, _, name)| crate::references::Target {
            address: *address,
            input: 0,
            name: name.as_bytes().to_vec(),
        });
    let targets_index = crate::references::Targets::new(entries, &mut Work::new(u64::MAX)).unwrap();
    super::call_sites(&facts, targets, &targets_index, &mut Work::new(u64::MAX))
        .expect("navigation fixture should succeed")
}

#[test]
fn call_argument_lookup_errors_reach_the_caller_after_any_checkpoint() {
    use oer_tools_analysis_riscv_model::{ErrorCode, FunctionIndex, RecordPolicy};
    let records = [
        reference(0, "callee", 1, ReferenceKind::Call),
        inputs(
            4,
            &[(
                10,
                AbstractValue::Symbol {
                    symbol: symbol(2),
                    addend: 0,
                },
            )],
        ),
        reference(0, "data", 2, ReferenceKind::Address),
    ];
    let facts = FunctionIndex::<oer_tools_analysis_riscv_decode::Section>::new(
        &records,
        RecordPolicy::Dictionary,
        &mut Work::new(u64::MAX),
    )
    .expect("navigation fixture should succeed");
    let targets = ["callee".into()];
    let targets_index = crate::references::Targets::new([], &mut Work::new(u64::MAX)).unwrap();
    let mut measured = Work::new(u64::MAX);
    assert_eq!(
        super::call_sites(&facts, &targets, &targets_index, &mut measured)
            .expect("navigation fixture should succeed")
            .len(),
        1
    );
    for limit in 0..measured.spent() {
        let error =
            super::call_sites(&facts, &targets, &targets_index, &mut Work::new(limit)).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
    }
    drop(facts);
}

#[test]
fn selected_targets_keep_their_own_names_and_unknown_transfers_stay_absent() {
    let image = Vec::from([
        (0x100, 4, "image_target".to_string()),
        (0x200, 4, "other_target".to_string()),
    ]);
    let records = [
        reference(0x20, "callee", 1, ReferenceKind::Branch),
        reference(0x20, "callee", 1, ReferenceKind::Branch),
        reference(0x10, "callee", 1, ReferenceKind::Call),
        reference(0, "last_name", 1, ReferenceKind::Address),
        FunctionRecord::Transfer {
            offset: 0x30,
            target: AbstractValue::Unknown,
            call: true,
        },
        FunctionRecord::Transfer {
            offset: 0x40,
            target: AbstractValue::ImageAddress { address: 0x100 },
            call: false,
        },
    ];
    let mut records = records.to_vec();
    records.push(FunctionRecord::Transfer {
        offset: 0x40,
        target: AbstractValue::ImageAddress { address: 0x200 },
        call: true,
    });
    let sites = call_sites(
        &records,
        &[
            "callee".into(),
            "image_target".into(),
            "other_target".into(),
        ],
        Some(&image),
    );
    assert_eq!(
        sites.iter().map(|site| site.offset).collect::<Vec<_>>(),
        [0x14, 0x20, 0x40, 0x40]
    );
    assert_eq!(sites[0].target, b"callee");
    assert_eq!(sites[1].target, b"callee");
    assert_eq!(sites[2].target, b"image_target");
    assert_eq!(sites[3].target, b"other_target");
    assert!(sites.iter().all(|site| site.arguments.is_empty()));
}
