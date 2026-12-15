use super::*;
use oer_tools_analysis_riscv_model::{
    ArtifactId, ObjectId, ObjectLocation, SymbolId, SymbolTableKind,
};

fn function(name: Option<&str>) -> LibraryFunction {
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
        name: name.map(|name| name.as_bytes().to_vec()),
    }
}

/// `caller` calls `callee` at `offset` with `arguments` in `a0`, `a1`, ….
fn call(
    index: &mut CallIndex,
    caller: &str,
    callee: &str,
    offset: u64,
    arguments: &[ArgumentValue],
) {
    index.call(
        callee.as_bytes().to_vec(),
        Edge {
            caller: function(Some(caller)),
            offset: oer_portable_address_space::Offset::of_field("fixture", offset).unwrap(),
            kind: Kind::Transfer,
            arguments: arguments.to_vec(),
            declarations: Vec::new(),
        },
    );
}

const fn constant(value: u32) -> ArgumentValue {
    ArgumentValue::Constant { value }
}

const fn parameter(index: u8) -> ArgumentValue {
    ArgumentValue::EntryArgument { index }
}

/// Every name `index` mentions, and `root`: the index a test builds holds
/// all of each one's calls.
fn whole(index: &mut CallIndex, root: &str) {
    let mut names: BTreeSet<Vec<u8>> = index.calls.keys().cloned().collect();
    names.extend(index.taken.keys().cloned());
    names.extend(index.definitions.keys().cloned());
    names.extend(
        index
            .calls
            .values()
            .flatten()
            .filter_map(|edge| edge.caller.name.clone()),
    );
    names.insert(root.as_bytes().to_vec());
    index.indexed(names);
}

fn walked(index: &mut CallIndex, function: &str, parameter: u8, c: &mut Work) -> Result<Walked> {
    whole(index, function);
    match origins(index, function.as_bytes(), parameter, c)? {
        Reach::Walked(walked) => Ok(walked),
        Reach::Needs(names) => Err(Error::new(
            ErrorCode::Invariant,
            format!("a whole index needs {names:?}"),
        )),
    }
}

fn walk(index: &mut CallIndex, function: &str, parameter: u8) -> Vec<Origin> {
    walked(index, function, parameter, &mut Work::new(u64::MAX))
        .unwrap()
        .origins
}

/// Each origin as its end and its chain of (caller, offset, argument).
/// One origin as its end and its chain of (caller, offset, argument).
type Shown = (String, Vec<(String, u64, u8)>);

fn shown(origins: &[Origin]) -> Vec<Shown> {
    let chain = |chain: &[Site]| {
        chain
            .iter()
            .map(|site| {
                (
                    String::from_utf8_lossy(site.caller.name.as_deref().unwrap_or(b"?"))
                        .into_owned(),
                    site.offset,
                    site.argument,
                )
            })
            .collect()
    };
    origins
        .iter()
        .map(|origin| match origin {
            Origin::Value {
                value,
                chain: sites,
            } => (format!("{value:?}"), chain(sites)),
            Origin::Unknown { chain: sites, stop } => (format!("{stop:?}"), chain(sites)),
        })
        .collect()
}

#[test]
fn a_constant_three_direct_calls_out_reaches_the_parameter_with_its_chain() {
    // top calls middle(a1 = 0x42); middle passes its a1 as a0 of inner;
    // inner passes its a0 as a2 of target.
    let mut index = CallIndex::default();
    call(
        &mut index,
        "inner",
        "target",
        0x10,
        &[constant(0), constant(0), parameter(0)],
    );
    call(&mut index, "middle", "inner", 0x20, &[parameter(1)]);
    call(
        &mut index,
        "top",
        "middle",
        0x30,
        &[constant(9), constant(0x42)],
    );
    assert_eq!(
        shown(&walk(&mut index, "target", 2)),
        [(
            "Constant { value: 66 }".into(),
            vec![
                ("inner".into(), 0x10, 2),
                ("middle".into(), 0x20, 0),
                ("top".into(), 0x30, 1)
            ]
        ),]
    );
}

#[test]
fn a_function_without_callers_names_it_and_a_parameter_passed_on_follows_its_callers() {
    let mut index = CallIndex::default();
    // `entry` passes its own a0 on: `entry` has no caller.
    call(&mut index, "entry", "target", 0x8, &[parameter(0)]);
    assert_eq!(
        shown(&walk(&mut index, "target", 0)),
        [("NoCaller".into(), vec![("entry".into(), 0x8, 0)])]
    );
    // The function asked about has no caller at all.
    assert_eq!(
        shown(&walk(&mut index, "alone", 0)),
        [("NoCaller".into(), vec![])]
    );
}

#[test]
fn a_cycle_stops_at_the_pair_already_on_the_chain() {
    let mut index = CallIndex::default();
    // even(a0) calls odd(a0) and odd(a0) calls even(a0); main calls even(7).
    call(&mut index, "even", "odd", 0x4, &[parameter(0)]);
    call(&mut index, "odd", "even", 0x8, &[parameter(0)]);
    call(&mut index, "main", "even", 0xc, &[constant(7)]);
    let found = shown(&walk(&mut index, "odd", 0));
    assert!(found.contains(&(
        "Constant { value: 7 }".into(),
        vec![("even".into(), 0x4, 0), ("main".into(), 0xc, 0)]
    )));
    assert!(found.contains(&(
        "Cycle".into(),
        vec![("even".into(), 0x4, 0), ("odd".into(), 0x8, 0)]
    )));
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn a_taken_address_is_said_beside_the_origins_of_direct_calls() {
    let mut index = CallIndex::default();
    call(
        &mut index,
        "caller",
        "handler_set",
        0x10,
        &[constant(1), constant(0x500)],
    );
    index.take(
        b"handler_set".to_vec(),
        Taken::Relocation {
            function: function(Some("table_builder")),
            offset: 0x40,
        },
    );
    let found = walk(&mut index, "handler_set", 1);
    let ends: Vec<_> = shown(&found).into_iter().map(|(end, _)| end).collect();
    assert!(
        ends.iter().any(|end| end.starts_with("AddressTaken")),
        "{ends:?}"
    );
    assert!(
        ends.contains(&"Constant { value: 1280 }".to_string()),
        "{ends:?}"
    );
}

#[test]
fn alternatives_give_one_origin_each_with_the_same_chain() {
    let mut index = CallIndex::default();
    call(
        &mut index,
        "chooser",
        "target",
        0x14,
        &[ArgumentValue::Alternatives {
            values: vec![constant(4), parameter(1)],
        }],
    );
    call(
        &mut index,
        "top",
        "chooser",
        0x24,
        &[constant(0), constant(5)],
    );
    assert_eq!(
        shown(&walk(&mut index, "target", 0)),
        [
            (
                "Constant { value: 4 }".into(),
                vec![("chooser".into(), 0x14, 0)]
            ),
            (
                "Constant { value: 5 }".into(),
                vec![("chooser".into(), 0x14, 0), ("top".into(), 0x24, 1)]
            ),
        ]
    );
}

#[test]
fn every_stop_names_its_site_and_cause() {
    let mut index = CallIndex::default();
    let unknown = |cause| ArgumentValue::Unknown { cause };
    call(
        &mut index,
        "a",
        "target",
        0x1,
        &[unknown(UnknownCause::Load)],
    );
    call(
        &mut index,
        "b",
        "target",
        0x2,
        &[ArgumentValue::EntryStack { offset: -16 }],
    );
    call(
        &mut index,
        "c",
        "target",
        0x3,
        &[ArgumentValue::EntryRegister { register: 5 }],
    );
    call(&mut index, "d", "target", 0x4, &[]);
    index.call(
        b"target".to_vec(),
        Edge {
            caller: function(None),
            offset: oer_portable_address_space::Offset::new(0x5),
            kind: Kind::Relocation,
            arguments: vec![parameter(0)],
            declarations: Vec::new(),
        },
    );
    call(
        &mut index,
        "f",
        "target",
        0x6,
        &[unknown(UnknownCause::CallResult { callsite: 0x30 })],
    );
    assert_eq!(
        shown(&walk(&mut index, "target", 0)),
        [
            (
                "Expression { cause: Load }".into(),
                vec![("a".into(), 0x1, 0)]
            ),
            (
                "EntryStack { offset: -16 }".into(),
                vec![("b".into(), 0x2, 0)]
            ),
            (
                "EntryRegister { register: 5 }".into(),
                vec![("c".into(), 0x3, 0)]
            ),
            ("NoRegisterState".into(), vec![("d".into(), 0x4, 0)]),
            ("UnnamedCaller".into(), vec![("?".into(), 0x5, 0)]),
            (
                "Expression { cause: CallResult { callsite: 48 } }".into(),
                vec![("f".into(), 0x6, 0)]
            ),
        ]
    );
}

#[test]
fn the_walk_s_work_is_charged_and_its_limit_fails_the_operation() {
    let mut index = CallIndex::default();
    call(&mut index, "caller", "target", 0x10, &[constant(1)]);
    let error = walked(&mut index, "target", 0, &mut Work::new(1)).unwrap_err();
    assert_eq!(
        error.code,
        oer_tools_analysis_riscv_model::ErrorCode::ResourceLimited
    );
}

#[test]
fn a_function_calling_itself_with_another_parameter_is_followed_to_its_value() {
    // f(a, b) calls f(b, 7); main calls f(1, 2). Parameter 0 of f, through
    // the self call, is f's parameter 1: a pair not yet on the chain.
    let mut index = CallIndex::default();
    call(&mut index, "f", "f", 0x10, &[parameter(1), constant(7)]);
    call(&mut index, "main", "f", 0x20, &[constant(1), constant(2)]);
    let found = shown(&walk(&mut index, "f", 0));
    assert_eq!(
        found,
        [
            // f(b, 7) passes f's b; f's b is 7 at the self call…
            (
                "Constant { value: 7 }".into(),
                vec![("f".into(), 0x10, 0), ("f".into(), 0x10, 1)]
            ),
            // …and 2 from main.
            (
                "Constant { value: 2 }".into(),
                vec![("f".into(), 0x10, 0), ("main".into(), 0x20, 1)]
            ),
            (
                "Constant { value: 1 }".into(),
                vec![("main".into(), 0x20, 0)]
            ),
        ]
    );
}

fn expression(id: u32, expression: Expression) -> FunctionRecord {
    FunctionRecord::Expression {
        id,
        offset: 0,
        expression,
    }
}

fn store(offset: u64, address: AbstractValue, value: AbstractValue) -> FunctionRecord {
    store_of(offset, 4, address, value)
}

fn store_of(
    offset: u64,
    width: u8,
    address: AbstractValue,
    value: AbstractValue,
) -> FunctionRecord {
    FunctionRecord::MemoryAccess {
        offset,
        access: MemoryKind::Store,
        width,
        address,
        value: Some(value),
        relocation: None,
    }
}

/// Expression `id`: expression `source` masked by `mask`, as the analysis
/// records a store's value.
fn masked(id: u32, source: u32, mask: u32) -> FunctionRecord {
    expression(
        id,
        Expression::Integer {
            op: IntegerOp::And,
            left: AbstractValue::Expression { id: source },
            right: AbstractValue::Constant { value: mask },
        },
    )
}

fn stored(records: &[FunctionRecord], parameter: u8) -> Result<Vec<Store>> {
    let facts =
        oer_tools_analysis_riscv_model::FunctionIndex::<oer_portable_address_space::Section>::new(
            records,
            oer_tools_analysis_riscv_model::RecordPolicy::Dictionary,
            &mut Work::new(u64::MAX),
        )?;
    stores(
        &function(Some("handler_set")),
        &facts,
        parameter,
        &mut Work::new(u64::MAX),
    )
}

#[test]
fn a_store_of_the_parameter_is_reported_with_its_address_as_a_tree() {
    // The slot is a call's result; a1 is stored at +0, a2 at +4, each value
    // its register masked to the store's width.
    let records = vec![
        expression(1, Expression::EntryRegister { register: 11 }),
        expression(2, Expression::EntryRegister { register: 12 }),
        expression(
            3,
            Expression::CallResult {
                callsite: 0x20,
                register: 10,
            },
        ),
        expression(
            4,
            Expression::Integer {
                op: IntegerOp::Add,
                left: AbstractValue::Expression { id: 3 },
                right: AbstractValue::Constant { value: 4 },
            },
        ),
        masked(5, 1, u32::MAX),
        masked(6, 2, u32::MAX),
        store(
            0x24,
            AbstractValue::Expression { id: 3 },
            AbstractValue::Expression { id: 5 },
        ),
        store(
            0x28,
            AbstractValue::Expression { id: 4 },
            AbstractValue::Expression { id: 6 },
        ),
        // A constant stored: not the parameter's store.
        store(
            0x2c,
            AbstractValue::Expression { id: 3 },
            AbstractValue::Constant { value: 0 },
        ),
    ];
    let slot = Term::CallResult {
        callsite: 0x20,
        register: 10,
    };
    let first = stored(&records, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!((first[0].offset, first[0].width), (0x24, 4));
    assert_eq!(first[0].address, slot);
    let second = stored(&records, 2).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(
        second[0].address,
        Term::Integer {
            op: IntegerOp::Add,
            left: Box::new(slot),
            right: Box::new(Term::Constant { value: 4 }),
        }
    );
    assert!(stored(&records, 0).unwrap().is_empty());
}

#[test]
fn a_narrow_store_is_the_parameter_only_under_its_own_width_s_mask() {
    let records = vec![
        expression(1, Expression::EntryRegister { register: 11 }),
        masked(2, 1, 0xff),
        masked(3, 1, 0xffff),
        // An `and` the body computed: the low byte of a1 kept in a word.
        masked(4, 1, 0xff),
        store_of(
            0x10,
            1,
            AbstractValue::Constant { value: 0x100 },
            AbstractValue::Expression { id: 2 },
        ),
        store_of(
            0x14,
            2,
            AbstractValue::Constant { value: 0x104 },
            AbstractValue::Expression { id: 3 },
        ),
        store_of(
            0x18,
            4,
            AbstractValue::Constant { value: 0x108 },
            AbstractValue::Expression { id: 4 },
        ),
        // The register itself, unmasked, is no store value the analysis makes.
        store(
            0x1c,
            AbstractValue::Constant { value: 0x10c },
            AbstractValue::Expression { id: 1 },
        ),
    ];
    let found = stored(&records, 1).unwrap();
    let shown: Vec<_> = found
        .iter()
        .map(|store| (store.offset, store.width))
        .collect();
    assert_eq!(shown, [(0x10, 1), (0x14, 2)]);
}

#[test]
fn a_store_naming_a_missing_expression_is_a_broken_record() {
    let records = vec![store(
        0x24,
        AbstractValue::Constant { value: 0x1000 },
        AbstractValue::Expression { id: 9 },
    )];
    let error = stored(&records, 1).unwrap_err();
    assert_eq!(
        error.code,
        oer_tools_analysis_riscv_model::ErrorCode::Integrity
    );
}

#[test]
fn a_joined_name_with_several_definitions_is_reported_and_others_are_not() {
    let mut index = CallIndex::default();
    call(&mut index, "middle", "target", 0x10, &[parameter(0)]);
    call(&mut index, "top", "middle", 0x20, &[constant(3)]);
    // Two functions are named `middle`, one `target`, two `unrelated`.
    for name in ["middle", "middle", "target", "unrelated", "unrelated"] {
        index.define(&function(Some(name)));
    }
    let walked = walked(&mut index, "target", 0, &mut Work::new(u64::MAX)).unwrap();
    let shared: Vec<_> = walked
        .shared
        .iter()
        .map(|shared| {
            (
                String::from_utf8_lossy(&shared.name).into_owned(),
                shared.definitions.len(),
            )
        })
        .collect();
    assert_eq!(shared, [("middle".to_owned(), 2)]);
}

#[test]
fn the_walk_names_the_callers_it_reached_that_the_index_does_not_hold() {
    // Indexed so far: the callers of `target`. `middle` passes its own a0
    // on; `top`, `middle`'s caller, is not indexed yet.
    let mut index = CallIndex::default();
    call(&mut index, "middle", "target", 0x10, &[parameter(0)]);
    call(&mut index, "side", "target", 0x14, &[parameter(1)]);
    call(&mut index, "fixed", "target", 0x18, &[constant(3)]);
    index.indexed([b"target".to_vec()]);
    let needs = |index: &CallIndex| match origins(index, b"target", 0, &mut Work::new(u64::MAX)) {
        Ok(Reach::Needs(names)) => names,
        other => panic!("{other:?}"),
    };
    // Every name reached at once, and only those: `fixed` passes a constant.
    assert_eq!(
        needs(&index),
        BTreeSet::from([b"middle".to_vec(), b"side".to_vec()])
    );
    call(&mut index, "top", "middle", 0x20, &[constant(7)]);
    index.indexed([b"middle".to_vec()]);
    assert_eq!(needs(&index), BTreeSet::from([b"side".to_vec()]));
    // `side` has no caller: indexed, it ends its chain.
    index.indexed([b"side".to_vec()]);
    let Reach::Walked(walked) = origins(&index, b"target", 0, &mut Work::new(u64::MAX)).unwrap()
    else {
        panic!("the walk needs more");
    };
    assert_eq!(
        shown(&walked.origins),
        [
            (
                "Constant { value: 7 }".into(),
                vec![("middle".into(), 0x10, 0), ("top".into(), 0x20, 0)]
            ),
            ("NoCaller".into(), vec![("side".into(), 0x14, 0)]),
            (
                "Constant { value: 3 }".into(),
                vec![("fixed".into(), 0x18, 0)]
            ),
        ]
    );
}
