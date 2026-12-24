//! A block type read and rendered alone: no chip root, no instance and no
//! policy.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{
    BlockType, Definitions, Error, ErrorKind, ExpansionBudget,
    render::{
        Addressed, Call, Carried, Mode, Region, TypePlan, render_methods, render_register_module,
    },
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
    let plan = TypePlan::new(&block, Addressed::Chip(WINDOW), &BTreeMap::new(), &[])
        .expect("the type plans");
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
        let error = TypePlan::new(&block, Addressed::Chip(regions), &BTreeMap::new(), &[])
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
        module: "super::layouts",
        reach: 0xffff,
        word: "u16",
    };
    let named = |name: &str| BTreeMap::from([(name.to_owned(), range.clone())]);
    let plan = TypePlan::new(
        &block,
        Addressed::Chip(WINDOW),
        &named("RECORD.CONTROL"),
        &[],
    )
    .expect("the type plans");
    let carried = plan
        .templates
        .iter()
        .flat_map(|template| &template.fields)
        .flat_map(|field| &field.carries)
        .map(|carried| carried.ty.as_str())
        .collect::<Vec<_>>();
    assert_eq!(carried, ["RecordControl"]);
    for ranges in [BTreeMap::new(), named("RECORD.STATUS")] {
        let error = TypePlan::new(&block, Addressed::Chip(WINDOW), &ranges, &[])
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

/// The type with its first word stored whole: a self-clearing bit and one
/// the hardware also writes beside its divider and its trigger, the other
/// bits reserved. `edit` replaces a part of the word's text.
fn stored_whole(from: &str, to: &str) -> String {
    let word = "name = \"CONFIG\"\noffset = 0x4\n\
         reserved = { mask = 0x40001fff, sources = [\"SRC\"] }\n\
         stored-whole = { reason = \"The hardware changes it.\", sources = [\"SRC\"] }\n";
    let hardware = "[[registers.fields]]\nname = \"RUN\"\nbits = \"29\"\nclass = \"hardware-written\"\n\
         values = [{ name = \"STOPPED\", value = 0 }, { name = \"RUNNING\", value = 1 }]\n\n\
         [[registers.fields]]\nname = \"START\"";
    let start = "bits = \"31\"\nclass = \"write-trigger\"\n";
    let named = format!(
        "{start}values = [{{ name = \"NONE\", value = 0 }}, {{ name = \"START\", value = 1 }}]\n"
    );
    let text = TYPE
        .replacen(start, &named, 1)
        .replacen("name = \"CONFIG\"\noffset = 0x4\n", word, 1)
        .replacen("[[registers.fields]]\nname = \"START\"", hardware, 1);
    assert!(text.contains(from), "the word holds no {from:?}");
    text.replacen(from, to, 1)
}

#[test]
fn a_word_stored_whole_takes_every_named_field_and_keeps_the_reserved_bits() {
    let block = read(&stored_whole("", "")).expect("the word is stored whole");
    let plan = TypePlan::new(&block, Addressed::Chip(WINDOW), &BTreeMap::new(), &[])
        .expect("the type plans");
    let config = plan
        .templates
        .iter()
        .find(|template| template.key == "CONFIG")
        .expect("the register is there");
    let mut module = String::new();
    render_register_module(&mut module, config);
    let whole = module
        .split_once("pub struct Whole {")
        .expect("the value of the store")
        .1;
    for field in ["divider", "run", "start"] {
        assert!(whole.contains(&format!("pub {field}: ")), "{whole}");
    }
    let mut methods = String::new();
    render_methods(
        &mut methods,
        config,
        "config",
        Call::Fixed(config.elements.first().expect("one element").offset),
        Mode::Owned,
    )
    .expect("the owner's methods render");
    // Its one write, after the read that keeps the reserved bits.
    assert!(
        methods.contains("pub fn store_config(&mut self, fields: config::Whole)"),
        "{methods}"
    );
    assert_eq!(methods.matches("write::<").count(), 1, "{methods}");
    assert!(!methods.contains("modify_config"), "{methods}");
}

/// The type with a word of every kind of field a store without a read gives:
/// an address, a bit without names and an opaque rest.
fn store_without_read(from: &str, to: &str) -> String {
    let text = TYPE
        .replacen(
            "name = \"BUFFER\"\noffset = 0x8\n",
            "name = \"BUFFER\"\noffset = 0x8\nstore-without-read = { sources = [\"SRC\"] }\n",
            1,
        )
        .replacen(
            "[[registers]]\nname = \"WINDOW\"",
            "[[registers.fields]]\nname = \"VALID\"\nbits = \"20\"\nclass = \"plain\"\n\n\
             [[registers.fields]]\nname = \"REST\"\nbits = \"31:21\"\nclass = \"plain\"\n\n\
             [[registers]]\nname = \"WINDOW\"",
            1,
        );
    assert!(text.contains(from), "the word holds no {from:?}");
    text.replacen(from, to, 1)
}

#[test]
fn a_store_without_a_read_stands_beside_the_word_s_read_modify_write() {
    let block = read(&store_without_read("", "")).expect("the word has its store");
    for (addressed, value) in [
        (Addressed::Chip(WINDOW), "buffer::Whole)"),
        (Addressed::Instance, "buffer::Whole<M>)"),
    ] {
        let plan = TypePlan::new(&block, addressed, &BTreeMap::new(), &[]).expect("the type plans");
        let buffer = plan
            .templates
            .iter()
            .find(|template| template.key == "BUFFER")
            .expect("the register is there");
        let mut module = String::new();
        render_register_module(&mut module, buffer);
        let whole = module
            .split_once("pub struct Whole")
            .expect("the value of the store")
            .1;
        for field in [
            "head: ",
            "valid: oer_portable_values_bounded::bits::U32<1>,",
            "rest: ",
        ] {
            assert!(whole.contains(&format!("pub {field}")), "{whole}");
        }
        let methods = |mode| {
            let mut methods = String::new();
            render_methods(
                &mut methods,
                buffer,
                "buffer",
                Call::Fixed(buffer.elements.first().expect("one element").offset),
                mode,
            )
            .map(|()| methods)
        };
        let owned = methods(Mode::Owned).expect("the owner's methods render");
        assert!(owned.contains("pub fn modify_buffer"), "{owned}");
        let store = owned
            .split_once("pub fn store_buffer")
            .expect("the store")
            .1
            .split_once("\n}")
            .expect("its end")
            .0;
        assert!(store.contains(value), "{store}");
        assert!(!store.contains("read::<"), "{store}");
        // A shared word is written through `&self`: it has no such store.
        methods(Mode::Shared).expect_err("the shared word is refused");
    }
}

#[test]
fn a_store_without_a_read_gives_every_bit_of_the_word_its_value() {
    let key = "store-without-read = ";
    for (from, to, reason) in [
        ("bits = \"31:21\"", "bits = \"30:21\"", "0x80000000"),
        (
            "bits = \"20\"\nclass = \"plain\"",
            "bits = \"20\"\nclass = \"read-only\"",
            "gives VALID no value",
        ),
        (
            key,
            "stored-whole = { reason = \"R\", sources = [\"SRC\"] }\nstore-without-read = ",
            "it has one store",
        ),
        (
            key,
            "data-port = { sources = [\"SRC\"] }\nstore-without-read = ",
            "a port has its own store",
        ),
        (
            key,
            "read-side-effect = { sources = [\"SRC\"] }\nstore-without-read = ",
            "a read changes the word",
        ),
    ] {
        let error = read(&store_without_read(from, to)).expect_err("the word is refused");
        assert!(
            matches!(&error.kind, ErrorKind::StoreWithoutRead(text) if text.contains(reason)),
            "{error}"
        );
    }
    let error = read(&store_without_read(
        "store-without-read = { sources = [\"SRC\"] }",
        "store-without-read = { sources = [] }",
    ))
    .expect_err("the store has its source");
    assert!(matches!(error.kind, ErrorKind::InvalidSources), "{error}");
}

#[test]
fn a_store_of_a_whole_word_keeps_its_read_only_field_as_read() {
    // The divider, two bits of the word, is only read now.
    let text = stored_whole("class = \"plain\"", "class = \"read-only\"");
    let block = read(&text).expect("a read-only field is no reason to refuse the word");
    let plan = TypePlan::new(&block, Addressed::Chip(WINDOW), &BTreeMap::new(), &[])
        .expect("the type plans");
    let config = plan
        .templates
        .iter()
        .find(|template| template.key == "CONFIG")
        .expect("the register is there");
    let divider = config
        .fields
        .iter()
        .find(|field| field.field.name == "DIVIDER")
        .expect("the field is there");
    // The store clears what it gives and nothing of the divider.
    assert_eq!(config.stored() & divider.mask(), 0);
    assert_eq!(config.stored() | divider.mask(), config.declared());
    let mut module = String::new();
    render_register_module(&mut module, config);
    let (reader, whole) = module
        .split_once("pub struct Whole {")
        .expect("the value of the store");
    assert!(!whole.contains("divider"), "{whole}");
    assert!(reader.contains("pub const fn divider(self)"), "{reader}");
}

/// A bit that is only read needs no names: no store says what it is.
#[test]
fn a_read_only_bit_of_a_whole_word_needs_no_names() {
    let named = "class = \"write-trigger\"\n\
                 values = [{ name = \"NONE\", value = 0 }, { name = \"START\", value = 1 }]\n";
    read(&stored_whole(named, "class = \"read-only\"\n")).expect("the word is stored whole");
}

#[test]
fn a_word_is_stored_whole_only_when_a_store_gives_every_bit_and_nothing_else_writes_it() {
    for (from, to, reason) in [
        ("mask = 0x40001fff", "mask = 0x00001fff", "0x40000000"),
        (
            "class = \"write-trigger\"",
            "class = \"write-one-to-clear\"",
            "gives START no value",
        ),
        (
            "class = \"hardware-written\"",
            "class = \"plain\"",
            "the hardware changes none",
        ),
        // What the hardware changes must be the store's to give.
        (
            "class = \"hardware-written\"",
            "class = \"read-only\"",
            "the hardware changes none",
        ),
        ("\"The hardware changes it.\"", "\" \"", "needs its reason"),
        (
            "stored-whole = ",
            "data-port = { sources = [\"SRC\"] }\nstored-whole = ",
            "a port has its own store",
        ),
        (
            "stored-whole = ",
            "read-side-effect = { sources = [\"SRC\"] }\nstored-whole = ",
            "a read changes it",
        ),
    ] {
        let error = read(&stored_whole(from, to)).expect_err("the word is refused");
        assert!(
            matches!(&error.kind, ErrorKind::StoredWhole(text) if text.contains(reason)),
            "{error}"
        );
    }
}
