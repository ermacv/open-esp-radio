use super::*;
use oer_portable_values_address_space::Section;
use std::sync::Arc;

/// The index of a relocatable function's records, its positions a section's.
type Index<'a> = FunctionIndex<'a, Section>;

fn at(position: u32) -> Address<Section> {
    Address::new(position)
}

fn expr(id: u32, expression: Expression) -> FunctionRecord {
    FunctionRecord::Expression {
        id,
        offset: 0,
        expression,
    }
}
fn entry(id: u32, register: u8) -> FunctionRecord {
    expr(id, Expression::EntryRegister { register })
}
fn load(id: u32, operand: u32) -> FunctionRecord {
    expr(
        id,
        Expression::Load {
            address: AbstractValue::Expression { id: operand },
            width: 4,
            signed: false,
        },
    )
}
fn inputs(offset: u64, value: u32) -> FunctionRecord {
    FunctionRecord::CallInputs {
        offset,
        registers: vec![AbstractValue::Constant { value }],
    }
}
fn jump(offset: u64, value: u32) -> FunctionRecord {
    FunctionRecord::Transfer {
        offset,
        target: AbstractValue::Constant { value },
        call: false,
    }
}
fn symbol(index: u64) -> SymbolId {
    SymbolId {
        object: ObjectId {
            artifact: ArtifactId::of_bytes(b"navigation"),
            location: ObjectLocation::Standalone,
        },
        table: SymbolTableKind::Static,
        table_section: 1,
        index,
    }
}
fn named(name: &[u8]) -> FunctionRecord {
    let target = Arc::new(ReferenceTarget {
        symbol: symbol(1),
        name: name.to_vec(),
        definition: SymbolDefinition::Undefined,
        binding: 1,
        section: None,
        offset: 0,
        symbol_type: 0,
    });
    FunctionRecord::Reference {
        raw: Box::new(FunctionRelocation {
            section: 1,
            index: 0,
            offset: 0,
            relocation_type: 0,
            addend: None,
            target: target.clone(),
        }),
        target,
        reference_kind: ReferenceKind::Address,
        addend: None,
        paired: None,
        known: false,
    }
}
fn instruction(offset: u64) -> FunctionRecord {
    FunctionRecord::Instruction {
        offset,
        bytes: vec![],
        decoded: DecodedOp {
            length: 4,
            text: String::new(),
            flow: InstructionFlow::Next,
        },
    }
}
fn access(offset: u64) -> FunctionRecord {
    FunctionRecord::MemoryAccess {
        offset,
        access: MemoryKind::Store,
        width: 4,
        address: AbstractValue::Expression { id: 99 },
        value: None,
        relocation: None,
    }
}

#[test]
fn canonical_conflicts_identify_class_site_and_both_original_records() {
    for (class, records) in [
        ("instruction", vec![instruction(4), instruction(4)]),
        ("call-inputs", vec![inputs(4, 1), inputs(4, 2)]),
        ("transfer", vec![jump(4, 1), jump(4, 2)]),
        ("reference", vec![named(b"first"), named(b"second")]),
    ] {
        let error = match Index::new(&records, RecordPolicy::Canonical, &mut Work::new(u64::MAX)) {
            Err(error) => error,
            Ok(_) => panic!("conflicting records must fail"),
        };
        assert_eq!(error.code, ErrorCode::Invariant);
        assert!(error.message.contains(&format!("class={class}")), "{error}");
        let offset = if class == "reference" { "0x0" } else { "0x4" };
        assert!(
            error.message.contains(&format!("offset={offset}")),
            "{error}"
        );
        assert!(
            error
                .message
                .contains(&format!("first record[0]={:?}", records[0])),
            "{error}"
        );
        assert!(
            error
                .message
                .contains(&format!("second record[1]={:?}", records[1])),
            "{error}"
        );
    }
}

#[test]
fn canonical_graph_and_duplicate_contracts_are_preserved() {
    for records in [
        vec![entry(1, 10)],
        vec![entry(u32::MAX, 10)],
        vec![entry(0, 10), entry(0, 11)],
        vec![load(0, 0)],
        vec![load(0, 1), entry(1, 10)],
        vec![expr(
            0,
            Expression::Integer {
                op: IntegerOp::Add,
                left: AbstractValue::Unknown,
                right: AbstractValue::Expression { id: 1 },
            },
        )],
        vec![instruction(4), instruction(4)],
        vec![inputs(4, 1), inputs(4, 1)],
        vec![jump(4, 1), jump(4, 2)],
        vec![named(b"first"), named(b"last")],
    ] {
        assert!(
            matches!(Index::new(&records, RecordPolicy::Canonical, &mut Work::new(u64::MAX)), Err(e) if e.code == ErrorCode::Invariant)
        );
        // The same inputs were valid dictionary records before the move.
        drop(
            Index::new(&records, RecordPolicy::Dictionary, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed"),
        );
    }
}

#[test]
fn dictionary_uses_exact_sparse_ids_and_last_source_definitions() {
    let records = [
        load(u32::MAX, 7),
        entry(7, 12),
        entry(7, 10),
        named(b"first"),
        inputs(8, 1),
        jump(8, 2),
        named(b"last\xff"),
        inputs(8, 3),
        jump(8, 4),
    ];
    let index = Index::new(&records, RecordPolicy::Dictionary, &mut Work::new(u64::MAX))
        .expect("navigation fixture should succeed");
    assert_eq!(
        index
            .expression(7, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed"),
        Some(&Expression::EntryRegister { register: 10 })
    );
    assert!(matches!(
        index
            .expression(u32::MAX, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed"),
        Some(Expression::Load { .. })
    ));
    assert!(
        index
            .expression(0, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .is_none()
    );
    assert!(
        index
            .expression(6, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .is_none()
    );
    assert!(
        index
            .expression(8, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .is_none()
    );
    assert!(index.value_expression(&AbstractValue::Unknown).is_none());
    assert_eq!(
        index
            .reference(&symbol(1), &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .expect("navigation fixture should succeed")
            .name,
        b"last\xff"
    );
    assert!(
        index
            .reference(&symbol(0), &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .is_none()
    );
    assert!(
        index
            .reference(&symbol(2), &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed")
            .is_none()
    );
    let input = index
        .call_inputs(at(8), &mut Work::new(u64::MAX))
        .expect("navigation fixture should succeed")
        .expect("navigation fixture should succeed");
    assert_eq!(input.record, 7);
    assert_eq!(input.registers, &[AbstractValue::Constant { value: 3 }]);
    let target = index
        .transfer(at(8), &mut Work::new(u64::MAX))
        .expect("navigation fixture should succeed")
        .expect("navigation fixture should succeed");
    assert_eq!(target.record, 8);
    assert_eq!(target.target, &AbstractValue::Constant { value: 4 });
    assert!(!target.call);
    for offset in [0, 7, 9, u32::MAX].map(at) {
        assert!(
            index
                .call_inputs(offset, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        assert!(
            index
                .transfer(offset, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
    }
    drop(index);
}

#[test]
fn incomplete_records_equal_references_and_source_access_order_are_valid() {
    let records = [
        access(20),
        inputs(12, 1),
        named(b"same"),
        entry(0, 10),
        access(4),
        named(b"same"),
        load(1, 0),
        jump(4, 9),
    ];
    for policy in [RecordPolicy::Canonical, RecordPolicy::Dictionary] {
        let index = Index::new(&records, policy, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed");
        assert_eq!(
            index
                .expression(0, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed"),
            Some(&Expression::EntryRegister { register: 10 })
        );
        assert!(
            index
                .expression(99, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        assert_eq!(index.records(), &records);
        let mut seen = Vec::new();
        index
            .accesses(&mut Work::new(u64::MAX), &mut |access, _| {
                seen.push((access.record, access.offset));
                Ok(())
            })
            .expect("navigation fixture should succeed");
        assert_eq!(seen, [(0, at(20)), (4, at(4))]);
        // No instruction or matching transfer is required to retain an input.
        assert_eq!(
            index
                .call_inputs(at(12), &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .expect("navigation fixture should succeed")
                .registers
                .len(),
            1
        );
        assert!(
            index
                .call_inputs(at(4), &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        drop(index);
    }
    for policy in [RecordPolicy::Canonical, RecordPolicy::Dictionary] {
        let index = Index::new(&[], policy, &mut Work::new(u64::MAX))
            .expect("navigation fixture should succeed");
        assert!(
            index
                .expression(0, &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        assert!(
            index
                .reference(&symbol(1), &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        assert!(
            index
                .call_inputs(at(0), &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
        assert!(
            index
                .transfer(at(0), &mut Work::new(u64::MAX))
                .expect("navigation fixture should succeed")
                .is_none()
        );
    }
}

fn value(offset: u64, register: u8) -> FunctionRecord {
    FunctionRecord::Value {
        offset,
        register,
        value: AbstractValue::Unknown,
        relocation: None,
    }
}

#[test]
fn an_instruction_s_several_effects_are_one_run_in_canonical_records() {
    let index = |records: &[FunctionRecord], policy| {
        Index::new(records, policy, &mut Work::new(u64::MAX)).map(drop)
    };
    // A push's three stores and sp, a load's value and its access, then an
    // earlier offset's: runs, in any order of the offsets, with other
    // records between their members.
    let runs = [
        access(8),
        entry(0, 10),
        access(8),
        access(8),
        value(8, 2),
        value(12, 5),
        access(12),
        access(4),
        value(4, 2),
    ];
    for policy in [RecordPolicy::Canonical, RecordPolicy::Dictionary] {
        index(&runs, policy).expect("an offset's effects are one run");
    }
    // An offset's effects parted by another's: refused as canonical,
    // accepted as a dictionary.
    for parted in [
        [access(8), access(12), value(8, 2)],
        [value(8, 2), value(4, 1), access(8)],
    ] {
        let error = index(&parted, RecordPolicy::Canonical).expect_err("parted effects");
        assert_eq!(error.code, ErrorCode::Invariant);
        assert!(error.message.contains("offset=0x8"), "{}", error.message);
        index(&parted, RecordPolicy::Dictionary).expect("a dictionary takes any order");
    }
}

/// Work whose limit is already passed: every checkpoint refuses.
fn exhausted() -> Work {
    let mut work = Work::new(0);
    work.checkpoint(1).expect_err("the limit is passed");
    work
}

#[test]
fn cancellation_work_and_capacity_errors_release_all_preparation() {
    let records = [
        instruction(0),
        entry(0, 10),
        named(b"name"),
        inputs(0, 1),
        jump(0, 2),
    ];
    for policy in [RecordPolicy::Canonical, RecordPolicy::Dictionary] {
        let mut measured = Work::new(u64::MAX);
        drop(
            Index::new(&records, policy, &mut measured).expect("navigation fixture should succeed"),
        );
        let work = measured.spent();
        for limit in 0..work {
            let error = Index::new(&records, policy, &mut Work::new(limit))
                .err()
                .expect("navigation fixture should fail");
            assert_eq!(error.code, ErrorCode::ResourceLimited);
        }
        drop(
            Index::new(&records, policy, &mut Work::new(work))
                .expect("navigation fixture should succeed"),
        );
    }
}

#[test]
fn lookup_and_delivery_errors_are_never_an_empty_result() {
    let records = [
        entry(0, 10),
        named(b"name"),
        inputs(0, 1),
        jump(0, 2),
        access(0),
    ];
    let index = Index::new(&records, RecordPolicy::Canonical, &mut Work::new(u64::MAX))
        .expect("navigation fixture should succeed");
    assert_eq!(
        index
            .expression(0, &mut exhausted())
            .expect_err("navigation should fail")
            .code,
        ErrorCode::ResourceLimited
    );
    assert_eq!(
        index
            .reference(&symbol(1), &mut exhausted())
            .expect_err("navigation should fail")
            .code,
        ErrorCode::ResourceLimited
    );
    assert_eq!(
        index
            .call_inputs(at(0), &mut exhausted())
            .err()
            .expect("navigation should fail")
            .code,
        ErrorCode::ResourceLimited
    );
    assert_eq!(
        index
            .transfer(at(0), &mut exhausted())
            .err()
            .expect("navigation should fail")
            .code,
        ErrorCode::ResourceLimited
    );
    assert_eq!(
        index
            .accesses(&mut exhausted(), &mut |_, _| panic!(
                "cancel before delivery"
            ))
            .unwrap_err()
            .code,
        ErrorCode::ResourceLimited
    );
    for code in [
        ErrorCode::Invariant,
        ErrorCode::ResourceLimited,
        ErrorCode::Integrity,
    ] {
        assert_eq!(
            index
                .accesses(&mut Work::new(u64::MAX), &mut |_, _| Err(Error::new(
                    code, "stop"
                )))
                .unwrap_err()
                .code,
            code
        );
    }
    drop(index);
}

#[test]
fn a_record_s_offset_past_32_bits_is_refused_as_the_file_s_integrity() {
    for records in [
        vec![inputs(u64::from(u32::MAX) + 1, 1)],
        vec![jump(u64::from(u32::MAX) + 1, 1)],
        vec![access(u64::from(u32::MAX) + 1)],
    ] {
        for policy in [RecordPolicy::Canonical, RecordPolicy::Dictionary] {
            assert!(matches!(
                Index::new(&records, policy, &mut Work::new(u64::MAX)),
                Err(error) if error.code == ErrorCode::Integrity
            ));
        }
    }
    // The last offset of the space is a position.
    let records = [inputs(u64::from(u32::MAX), 1)];
    let index = Index::new(&records, RecordPolicy::Dictionary, &mut Work::new(u64::MAX))
        .expect("the top of the space");
    assert!(
        index
            .call_inputs(at(u32::MAX), &mut Work::new(u64::MAX))
            .expect("a lookup")
            .is_some()
    );
}

#[test]
fn accesses_end_with_the_budget_where_a_walk_of_every_record_ends() {
    // Accesses at records 1 and 4 among six: the others are no accesses.
    let records = [
        entry(0, 10),
        access(8),
        inputs(12, 1),
        jump(16, 2),
        access(20),
        named(b"after"),
    ];
    let index = Index::new(&records, RecordPolicy::Dictionary, &mut Work::new(u64::MAX))
        .expect("the index");
    for budget in 0..=8 {
        // The walk the accesses are measured against: one unit a record,
        // an access emitted once its record is paid for.
        let mut walk = Work::new(budget);
        let mut walked = Vec::new();
        let walked_end = records.iter().enumerate().try_for_each(|(record, r)| {
            walk.checkpoint(1)?;
            if matches!(r, FunctionRecord::MemoryAccess { .. }) {
                walked.push(record as u64);
            }
            Ok::<(), Error>(())
        });
        let mut seen = Vec::new();
        let end = index.accesses(&mut Work::new(budget), &mut |access, _| {
            seen.push(access.record);
            Ok(())
        });
        assert_eq!(seen, walked, "budget {budget}");
        assert_eq!(end.is_ok(), walked_end.is_ok(), "budget {budget}");
    }
}

#[test]
fn an_access_s_width_is_one_two_or_four_bytes_and_another_is_refused() {
    for (bytes, width) in [(1, Width::Byte), (2, Width::Half), (4, Width::Word)] {
        let mut record = access(0);
        if let FunctionRecord::MemoryAccess { width: field, .. } = &mut record {
            *field = bytes;
        }
        let records = [record];
        let index = Index::new(&records, RecordPolicy::Dictionary, &mut Work::new(u64::MAX))
            .expect("an access width");
        let mut seen = Vec::new();
        index
            .accesses(&mut Work::new(u64::MAX), &mut |access, _| {
                seen.push(access.width);
                Ok(())
            })
            .expect("the accesses");
        assert_eq!(seen, [width]);
    }
    for bytes in [0, 3, 8] {
        let mut record = access(0);
        if let FunctionRecord::MemoryAccess { width: field, .. } = &mut record {
            *field = bytes;
        }
        assert!(matches!(
            Index::new(&[record], RecordPolicy::Canonical, &mut Work::new(u64::MAX)),
            Err(error) if error.code == ErrorCode::Integrity
        ));
    }
}
