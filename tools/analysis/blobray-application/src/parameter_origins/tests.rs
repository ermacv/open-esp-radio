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
            offset,
            kind: Kind::Transfer,
            arguments: arguments.to_vec(),
        },
    );
}

const fn constant(value: u32) -> ArgumentValue {
    ArgumentValue::Constant { value }
}

const fn parameter(index: u8) -> ArgumentValue {
    ArgumentValue::EntryArgument { index }
}

fn walk(index: &CallIndex, function: &str, parameter: u8) -> Vec<Origin> {
    origins(
        index,
        function.as_bytes(),
        parameter,
        &mut Work::new(u64::MAX),
    )
    .unwrap()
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
        shown(&walk(&index, "target", 2)),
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
        shown(&walk(&index, "target", 0)),
        [("NoCaller".into(), vec![("entry".into(), 0x8, 0)])]
    );
    // The function asked about has no caller at all.
    assert_eq!(
        shown(&walk(&index, "alone", 0)),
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
    let found = shown(&walk(&index, "odd", 0));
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
    let found = walk(&index, "handler_set", 1);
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
        shown(&walk(&index, "target", 0)),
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
            offset: 0x5,
            kind: Kind::Relocation,
            arguments: vec![parameter(0)],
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
        shown(&walk(&index, "target", 0)),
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
    let error = origins(&index, b"target", 0, &mut Work::new(1)).unwrap_err();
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
    let found = shown(&walk(&index, "f", 0));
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
