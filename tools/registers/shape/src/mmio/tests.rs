//! A block type read and rendered alone: no chip root, no instance and no
//! policy.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{
    BlockType, Definitions, Error, ErrorKind, ExpansionBudget,
    render::{Call, Mode, Region, TypePlan, render_methods, render_register_module},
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
    let error = TypePlan::new(&block, &[], &BTreeMap::new(), &[])
        .err()
        .expect("no region, no prefix");
    assert_eq!(error.entity, "TIMER.BUFFER.HEAD");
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
