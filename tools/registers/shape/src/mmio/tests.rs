//! A block type read and rendered alone: no chip root, no instance and no
//! policy.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{
    BlockType, Definitions, Error, ErrorKind, ExpansionBudget,
    render::{Call, Carried, Mode, Region, TypePlan, render_methods, render_register_module},
};

const TYPE: &str = r#"
schema = 3

[type]
name = "TIMER"
description = "A synthetic timer."
space = "mmio"
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "CONFIG"
offset = 0x4

[[registers.fields]]
name = "DIVIDER"
bits = "28:13"
class = "plain"

[[registers.fields]]
name = "START"
bits = "31"
class = "write-trigger"

[[registers]]
name = "BUFFER"
offset = 0x8

[[registers.fields]]
name = "HEAD"
bits = "19:0"
class = "plain"
pointer = { placement = "dma-window", encoding = { width = 20, shift = 0, low-bits = true, high-field = "WINDOW.HIGH" }, sources = ["SRC"] }

[[registers]]
name = "WINDOW"
offset = 0xc

[[registers.fields]]
name = "HIGH"
bits = "11:0"
class = "plain"
"#;

fn read(text: &str) -> Result<BlockType, Error> {
    BlockType::read(
        Path::new("timer.toml"),
        text,
        &BTreeSet::from(["SRC".to_owned()]),
        &mut ExpansionBudget::default(),
        &Definitions::default(),
    )
}

const WINDOW: &[Region<'_>] = &[Region {
    name: "dma-window",
    base: 0x2f00_0000,
}];

#[test]
fn a_type_renders_its_registers_and_its_accessors_without_a_chip() {
    let block = read(TYPE).expect("the type passes its checks");
    let plan = TypePlan::new(&block, WINDOW, &BTreeMap::new(), &[]).expect("the type plans");
    assert_eq!(plan.module, "timer");
    let config = plan
        .templates
        .iter()
        .find(|template| template.key == "CONFIG")
        .expect("the register is there");
    let mut module = String::new();
    render_register_module(&mut module, config);
    assert!(module.contains("pub mod config {"), "{module}");
    assert!(module.contains("pub fn set_divider("), "{module}");
    let mut methods = String::new();
    render_methods(
        &mut methods,
        config,
        "config",
        Call::Fixed(config.elements.first().expect("one element").offset),
        Mode::Owned,
    )
    .expect("the owner's methods render");
    for method in ["read_config", "modify_config", "trigger_config_start"] {
        assert!(methods.contains(&format!("pub fn {method}(")), "{methods}");
    }
}

#[test]
fn a_pointer_s_region_is_the_caller_s_and_a_missing_one_is_refused() {
    let block = read(TYPE).expect("the type passes its checks");
    let other = [Region {
        name: "other",
        base: 0x5000_0000,
    }];
    for regions in [&[][..], &other] {
        let error = TypePlan::new(&block, regions, &BTreeMap::new(), &[])
            .err()
            .expect("no region of its name, no prefix");
        assert_eq!(error.entity, "TIMER.BUFFER.HEAD");
    }
}

#[test]
fn a_range_a_field_carries_is_the_caller_s_and_a_missing_one_is_refused() {
    let block = read(&TYPE.replace(
        "bits = \"28:13\"\nclass = \"plain\"",
        "bits = \"28:13\"\nclass = \"plain\"\ncarries = [\"RECORD.CONTROL\"]",
    ))
    .expect("the type passes its checks");
    let range = Carried {
        stem: "control".to_owned(),
        ty: "RecordControl".to_owned(),
        reach: 0xffff,
        word: "u16",
    };
    let named = |name: &str| BTreeMap::from([(name.to_owned(), range.clone())]);
    let plan =
        TypePlan::new(&block, WINDOW, &named("RECORD.CONTROL"), &[]).expect("the type plans");
    let carried = plan
        .templates
        .iter()
        .flat_map(|template| &template.fields)
        .flat_map(|field| &field.carries)
        .map(|carried| carried.ty.as_str())
        .collect::<Vec<_>>();
    assert_eq!(carried, ["RecordControl"]);
    for ranges in [BTreeMap::new(), named("RECORD.STATUS")] {
        let error = TypePlan::new(&block, WINDOW, &ranges, &[])
            .err()
            .expect("no range of its name, no accessors");
        assert_eq!(error.entity, "TIMER.CONFIG.DIVIDER");
    }
}

#[test]
fn a_field_wider_than_its_register_s_word_is_refused() {
    let narrow = |bits: &str| {
        read(&format!(
            "{TYPE}\n[[registers]]\nname = \"NARROW\"\noffset = 0x10\nwidth = 16\n\n\
             [[registers.fields]]\nname = \"VALUE\"\nbits = \"{bits}\"\nclass = \"plain\"\n"
        ))
    };
    narrow("15:0").expect("the word's own bits");
    let error = narrow("16:0").expect_err("a bit past the word");
    assert_eq!(error.entity, "TIMER.NARROW.VALUE");
    assert!(matches!(error.kind, ErrorKind::FieldBits { .. }), "{error}");
}

#[test]
fn a_field_family_that_leaves_its_word_is_refused() {
    let family = |count: u32, stride: i32| {
        read(&format!(
            "{TYPE}\n[[registers]]\nname = \"LANES\"\noffset = 0x10\n\n\
             [[registers.fields]]\nname = \"LANE%s\"\nbits = \"15:8\"\nclass = \"plain\"\n\
             dim = {{ count = {count}, stride = {stride} }}\n"
        ))
    };
    family(3, 8).expect("the last element ends at bit 31");
    family(2, -8).expect("the last element begins at bit 0");
    for (count, stride) in [(4, 8), (3, -8)] {
        let error = family(count, stride).expect_err("an element past the word");
        assert_eq!(error.entity, "LANE%s", "{count} by {stride}");
        assert!(matches!(error.kind, ErrorKind::Dim(_)), "{error}");
    }
}

#[test]
fn a_symbol_of_a_chip_s_facts_left_in_the_text_is_refused() {
    let text = TYPE.replace(
        "name = \"CONFIG\"\noffset = 0x4",
        "name = \"CONFIG%s\"\noffset = 0x4\ndim = { count = \"harts\", stride = 4 }",
    );
    assert!(matches!(
        read(&text),
        Err(Error {
            kind: ErrorKind::Parse(_),
            ..
        })
    ));
}

#[test]
fn a_source_the_caller_does_not_know_is_refused() {
    let error = read(&TYPE.replace(
        "sources = [\"SRC\"]\n\n[review]",
        "sources = [\"NONE\"]\n\n[review]",
    ))
    .expect_err("the source is unknown");
    assert!(
        matches!(&error.kind, ErrorKind::UnknownSource(source) if source == "NONE"),
        "{error}"
    );
}
