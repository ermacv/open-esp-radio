//! A unit read from its facts and rendered: no chip, no instance.

mod forms;
mod layouts;

use oer_host_os_files::{FileSystem, Memory};
use std::path::Path;

use super::{Claim, Unit};
use crate::Error;

const TYPE: &str = r#"
[type]
name = "PULSE"
description = "A synthetic pulse counter."
sources = ["SRC"]

[[interrupt-outputs]]
name = "FIRST"
description = "The first count's end."
sources = ["SRC"]

[[interrupt-outputs]]
name = "SECOND"
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "CONTROL"
offset = 0x0

[[registers.fields]]
name = "COUNT"
bits = "7:0"
class = "plain"

[[registers]]
name = "STATUS"
offset = 0x4

[[registers.fields]]
name = "ENDED"
bits = "0"
class = "read-only"

[[registers]]
name = "CLEAR"
offset = 0x8

[[registers.fields]]
name = "FIRST_CLR"
bits = "0"
class = "write-trigger"

[[registers.fields]]
name = "SECOND_CLR"
bits = "1"
class = "write-trigger"

[[registers.fields]]
name = "THIRD_CLR"
bits = "2"
class = "write-trigger"

[[registers]]
name = "RESTART"
offset = 0xc

[[registers.fields]]
name = "A_RST"
bits = "0"
class = "write-trigger"

[[registers.fields]]
name = "B_RST"
bits = "1"
class = "write-trigger"

[[registers]]
name = "DATE"
offset = 0x10

[[registers.fields]]
name = "DATE"
bits = "31:0"
class = "plain"
"#;

const UNIT: &str = r#"
[inputs]
clocks = ["bus"]
resets = ["block"]
sources = ["SRC"]

[[divisions]]
name = "Counter"
description = "The count and both restarts."
registers = ["CONTROL", "RESTART"]
sources = ["SRC"]

[[divisions]]
name = "FirstInterrupt"
description = "The status and the first count's strobe."
registers = ["STATUS"]
triggers = [{ register = "CLEAR", fields = ["FIRST_CLR"] }]
interrupt = "FIRST"
sources = ["SRC"]

[[divisions]]
name = "SecondInterrupt"
description = "The second count's strobe."
triggers = [{ register = "CLEAR", fields = ["SECOND_CLR"] }]
interrupt = "SECOND"
sources = ["SRC"]

[undivided]
registers = ["DATE"]
triggers = [{ register = "CLEAR", fields = ["THIRD_CLR"] }]
reason = "Nothing reads them."
"#;

/// The directory the test's unit lies in.
const DIRECTORY: &str = "/ip/vendor/pulse";

/// The unit's files with each edit `(from, to)` applied once to its
/// divisions.
fn files(edits: &[(&str, &str)]) -> Memory {
    let mut text = UNIT.to_owned();
    for (from, to) in edits {
        assert!(text.contains(from), "the unit holds no {from:?}");
        text = text.replacen(from, to, 1);
    }
    let fs = Memory::new();
    for (file, text) in [
        ("type.toml", TYPE),
        ("unit.toml", text.as_str()),
        (
            "sources.toml",
            "[[sources]]\nid = \"SRC\"\ndescription = \"A manual.\"\n",
        ),
    ] {
        fs.put(
            &Path::new(DIRECTORY).join("facts").join(file),
            text.as_bytes(),
        )
        .expect("the file system in memory takes it");
    }
    fs
}

fn unit() -> Unit {
    Unit::load(&files(&[]), Path::new(DIRECTORY)).expect("the unit loads")
}

fn refusal(edits: &[(&str, &str)]) -> Error {
    Unit::load(&files(edits), Path::new(DIRECTORY)).expect_err("the unit is refused")
}

#[test]
fn a_unit_s_claims_are_each_division_alone_and_the_ones_that_split_a_word_at_once() {
    let unit = unit();
    assert_eq!(unit.name(), "PULSE");
    assert_eq!(
        unit.claims(),
        [
            Claim {
                words: "CounterWords".to_owned(),
                divide: None,
                divisions: vec!["Counter"],
            },
            Claim {
                words: "PulseDivision".to_owned(),
                divide: Some("pulse_divide".to_owned()),
                divisions: vec!["FirstInterrupt", "SecondInterrupt"],
            },
        ]
    );
}

#[test]
fn a_unit_asks_its_instance_for_the_source_of_each_handler_s_part() {
    let rust = unit().render().expect("the unit renders");
    for line in [
        "pub trait Outputs: oer_portable_machine_mmio::Instance {",
        "const FIRST: oer_portable_machine_mmio::SourceNumber;",
        "const SECOND: oer_portable_machine_mmio::SourceNumber;",
        "for FirstInterrupt<oer_portable_machine_mmio::At<I>>",
        "SourceNumber = I::FIRST;",
        "for SecondInterrupt<oer_portable_machine_mmio::At<I>>",
        "SourceNumber = I::SECOND;",
        "pub const SIZE: usize = 0x14;",
    ] {
        assert!(rust.contains(line), "no {line:?} in\n{rust}");
    }
    // No instance is named: a division's place is its user's.
    for division in ["Counter", "FirstInterrupt", "SecondInterrupt"] {
        assert!(rust.contains(&format!(
            "pub struct {division}<P: oer_portable_machine_mmio::Placement>("
        )));
    }
    assert!(!rust.contains("for Counter<oer_portable_machine_mmio::At<I>>"));
    assert!(!rust.contains("Claim ="), "a claim is its chip's");
}

#[test]
fn each_reset_and_each_clock_a_unit_asks_for_is_a_type_of_its_own_kind() {
    let rust = unit().render().expect("the unit renders");
    for (module, role) in [("resets", "Block"), ("clocks", "Bus")] {
        let roles = rust
            .split_once(&format!("pub mod {module} {{"))
            .and_then(|(_, rest)| rest.split_once("\n}\n"))
            .expect("the module of the roles")
            .0;
        assert!(roles.contains(&format!("pub enum {role} {{}}")), "{roles}");
        assert_eq!(roles.matches("enum").count(), 1, "{roles}");
    }
}

#[test]
fn each_division_goes_over_to_another_place() {
    let rust = unit().render().expect("the unit renders");
    for division in ["Counter", "FirstInterrupt", "SecondInterrupt"] {
        assert!(rust.contains(&format!(
            "oer_portable_machine_mmio::RegisterOwner for {division}<P> {{"
        )));
    }
}

#[test]
fn every_word_lies_in_one_division_or_is_named_as_undivided() {
    for (edit, entity, reason) in [
        (
            ("registers = [\"DATE\"]\n", ""),
            "PULSE.DATE",
            "no division holds the word",
        ),
        (
            ("[\"THIRD_CLR\"]", "[\"FIRST_CLR\"]"),
            "PULSE.undivided",
            "CLEAR.FIRST_CLR is named twice",
        ),
        (
            (
                "triggers = [{ register = \"CLEAR\", fields = [\"THIRD_CLR\"] }]\n",
                "",
            ),
            "PULSE.CLEAR.THIRD_CLR",
            "no division holds the trigger",
        ),
        (
            ("[\"DATE\"]", "[\"DATE\", \"STATUS\"]"),
            "PULSE.undivided",
            "STATUS is named twice",
        ),
        (
            ("[\"DATE\"]", "[\"DATE\", \"CLEAR\"]"),
            "PULSE.undivided",
            "CLEAR is named twice",
        ),
        (
            ("[\"DATE\"]", "[\"DATES\"]"),
            "PULSE.undivided",
            "DATES is no register",
        ),
        (
            ("[\"THIRD_CLR\"]", "[\"FOURTH_CLR\"]"),
            "PULSE.undivided",
            "CLEAR has no field FOURTH_CLR",
        ),
        (
            ("reason = \"Nothing reads them.\"", "reason = \" \""),
            "PULSE.undivided",
            "needs its reason",
        ),
    ] {
        let error = refusal(&[edit]);
        assert_eq!(error.entity, entity, "{error}");
        assert!(error.reason.contains(reason), "{error}");
    }
}

/// The unit with an array of three words, and what of it `counter` and `first` hold by name;
/// the rest is named as undivided.
fn with_an_array(counter: &str, first: &str, rest: &str) -> Result<Unit, Error> {
    let fs = files(&[
        ("\"CONTROL\"", &format!("\"CONTROL\", {counter}")),
        ("\"STATUS\"", &format!("\"STATUS\", {first}")),
        ("\"DATE\"", &format!("\"DATE\"{rest}")),
    ]);
    let array = "\n[[registers]]\nname = \"TARGET%s\"\noffset = 0x14\n\
                 dim = { count = 3, stride = 4 }\n\n\
                 [[registers.fields]]\nname = \"AT\"\nbits = \"31:0\"\nclass = \"plain\"\n";
    fs.put(
        &Path::new(DIRECTORY).join("facts/type.toml"),
        format!("{TYPE}{array}").as_bytes(),
    )
    .expect("the file system in memory takes it");
    Unit::load(&fs, Path::new(DIRECTORY))
}

/// An array's words are named one by one where they have an owner each.
#[test]
fn an_array_s_elements_lie_in_a_division_each() {
    let unit = with_an_array("\"TARGET0\"", "\"TARGET1\"", ", \"TARGET2\"")
        .expect("each element is one division's");
    let words = |position: usize| {
        let reached = unit.reached.get(position).expect("the unit has it");
        reached
            .owned
            .iter()
            .map(|offset| offset.get())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        [words(0), words(1)],
        [vec![0x0, 0xc, 0x14], vec![0x4, 0x18]]
    );
}

#[test]
fn an_array_s_element_lies_in_one_division_and_inside_the_array() {
    for (counter, first, rest, entity, reason) in [
        (
            "\"TARGET0\"",
            "\"TARGET0\"",
            ", \"TARGET1\", \"TARGET2\"",
            "PULSE.FirstInterrupt",
            "TARGET0 is named twice",
        ),
        (
            "\"TARGET0\"",
            "\"TARGET%s\"",
            "",
            "PULSE.FirstInterrupt",
            "TARGET0 is named twice",
        ),
        (
            "\"TARGET0\"",
            "\"TARGET3\"",
            ", \"TARGET1\", \"TARGET2\"",
            "PULSE.FirstInterrupt",
            "TARGET3 is no register",
        ),
        (
            "\"TARGET0\"",
            "\"TARGET1\"",
            "",
            "PULSE.TARGET2",
            "no division holds the word",
        ),
    ] {
        let error = with_an_array(counter, first, rest).expect_err("the unit is refused");
        assert_eq!(error.entity, entity, "{error}");
        assert!(error.reason.contains(reason), "{error}");
    }
}

#[test]
fn only_a_word_of_write_triggers_is_split() {
    let error = refusal(&[(
        "{ register = \"CLEAR\", fields = [\"SECOND_CLR\"] }",
        "{ register = \"CONTROL\", fields = [\"COUNT\"] }",
    )]);
    assert!(error.reason.contains("which alone is split"), "{error}");
}

#[test]
fn a_division_is_one_type_that_serves_one_output_of_the_type() {
    for (edit, reason) in [
        (
            ("interrupt = \"SECOND\"", "interrupt = \"THIRD\""),
            "no interrupt output",
        ),
        (
            ("interrupt = \"SECOND\"", "interrupt = \"FIRST\""),
            "another division serves",
        ),
        (
            ("name = \"SecondInterrupt\"", "name = \"Counter\""),
            "is taken",
        ),
        (
            ("name = \"Counter\"", "name = \"counter\""),
            "UpperCamelCase",
        ),
        (
            ("\"The second count's strobe.\"", "\"\""),
            "needs a description",
        ),
        (
            ("registers = [\"CONTROL\", \"RESTART\"]\n", ""),
            "names no word",
        ),
    ] {
        let error = refusal(&[edit]);
        assert!(error.reason.contains(reason), "{error}");
    }
}

#[test]
fn an_entry_cites_a_source_of_the_unit() {
    let unknown = refusal(&[(
        "sources = [\"SRC\"]\n\n[[divisions]]",
        "sources = [\"OTHER\"]\n\n[[divisions]]",
    )]);
    assert!(
        unknown.reason.contains("OTHER, no source of the unit"),
        "{unknown}"
    );
    let none = refusal(&[(
        "sources = [\"SRC\"]\n\n[undivided]",
        "sources = []\n\n[undivided]",
    )]);
    assert!(none.reason.contains("cites no source"), "{none}");
}

#[test]
fn a_role_is_asked_for_once() {
    let error = refusal(&[("clocks = [\"bus\"]", "clocks = [\"bus\", \"bus\"]")]);
    assert!(error.reason.contains("named twice"), "{error}");
}

#[test]
fn a_shared_division_is_reached_through_a_shared_borrow() {
    let counter = "registers = [\"CONTROL\", \"RESTART\"]\n";
    let shared = format!("{counter}shared = true\n");
    let fs = files(&[(counter, &shared)]);
    let rust = Unit::load(&fs, Path::new(DIRECTORY))
        .expect("strobes and one field stored whole may be shared")
        .render()
        .expect("the unit renders");
    let words = rust
        .split_once("Registers for CounterWords {")
        .expect("the division's words")
        .1;
    assert!(words.contains("sharing::Shared;"), "{words}");
    assert!(
        rust.contains("pub fn trigger_restart_a_rst(&self)"),
        "{rust}"
    );
    // The others are held alone.
    assert!(!rust.contains("FirstInterruptWords {\ntype Sharing"));
}

/// The handlers of several outputs reach one shared bank, which names every
/// source and stands for none alone; a bank one handler owns serves one.
#[test]
fn a_shared_division_serves_several_outputs() {
    let first = "interrupt = \"FIRST\"\n";
    let second = "interrupt = \"SECOND\"\n";
    let both = "interrupt = [\"FIRST\", \"SECOND\"]\n";
    let counter = "registers = [\"CONTROL\", \"RESTART\"]\n";
    let shared = format!("{counter}{both}shared = true\n");
    let rust = Unit::load(
        &files(&[(first, ""), (second, ""), (counter, &shared)]),
        Path::new(DIRECTORY),
    )
    .expect("the unit loads")
    .render()
    .expect("the unit renders");
    assert!(rust.contains("InterruptSources for Counter<"), "{rust}");
    assert!(rust.contains("&[I::FIRST, I::SECOND]"), "{rust}");
    assert!(!rust.contains("InterruptSource for Counter<"), "{rust}");
    let alone = format!("{counter}{both}");
    let error = refusal(&[(first, ""), (second, ""), (counter, &alone)]);
    assert!(error.reason.contains("is not shared"), "{error}");
}

/// A word of write-one-to-clear fields alone: each one-bit field clears by a
/// one with zero in every other bit, nothing read back.
#[test]
fn a_shared_division_clears_by_ones() {
    let counter = "registers = [\"CONTROL\", \"RESTART\"]\n";
    let fs = files(&[(counter, &format!("{counter}shared = true\n"))]);
    let restart = |bit: &str, class: &str| {
        let name = if bit == "0" { "A_RST" } else { "B_RST" };
        format!("name = \"{name}\"\nbits = \"{bit}\"\nclass = \"{class}\"")
    };
    let mut clears = TYPE.to_owned();
    for bit in ["0", "1"] {
        let strobe = restart(bit, "write-trigger");
        assert!(clears.contains(&strobe), "{strobe}");
        clears = clears.replace(&strobe, &restart(bit, "write-one-to-clear"));
    }
    fs.put(
        &Path::new(DIRECTORY).join("facts/type.toml"),
        clears.as_bytes(),
    )
    .expect("the file system in memory takes it");
    let rust = Unit::load(&fs, Path::new(DIRECTORY))
        .expect("clears by ones may be shared")
        .render()
        .expect("the unit renders");
    let method = rust
        .split_once("pub fn trigger_restart_a_rst(&self) {")
        .expect("the clear of one bit")
        .1;
    assert!(
        method.trim_start().starts_with("self.0.write_shared::<"),
        "{method}"
    );
}

#[test]
fn a_shared_division_holds_no_word_whose_write_reads_and_splits_none() {
    let counter = "registers = [\"CONTROL\", \"RESTART\"]\n";
    let shared = format!("{counter}shared = true\n");
    let fs = files(&[(counter, &shared)]);
    // A second field of `CONTROL`: a store of one would lose the other's.
    let one = "name = \"COUNT\"\nbits = \"7:0\"\nclass = \"plain\"\n";
    let two = format!(
        "{one}\n[[registers.fields]]\nname = \"MODE\"\nbits = \"9:8\"\nclass = \"plain\"\n"
    );
    fs.put(
        &Path::new(DIRECTORY).join("facts/type.toml"),
        TYPE.replacen(one, &two, 1).as_bytes(),
    )
    .expect("the file system in memory takes it");
    let error = Unit::load(&fs, Path::new(DIRECTORY)).expect_err("the unit is refused");
    assert_eq!(error.entity, "PULSE.Counter");
    assert!(error.reason.contains("CONTROL"), "{error}");
    let error = refusal(&[(
        "interrupt = \"SECOND\"\n",
        "interrupt = \"SECOND\"\nshared = true\n",
    )]);
    assert_eq!(error.entity, "PULSE.SecondInterrupt");
    assert!(error.reason.contains("splits none"), "{error}");
}

#[test]
fn one_block_divides_into_one_set_of_divisions() {
    // The restarts split between two divisions that share no word with the
    // interrupts': two sets.
    let error = refusal(&[(
        "registers = [\"CONTROL\", \"RESTART\"]\nsources = [\"SRC\"]\n",
        "registers = [\"CONTROL\"]\n\
         triggers = [{ register = \"RESTART\", fields = [\"A_RST\"] }]\n\
         sources = [\"SRC\"]\n\n\
         [[divisions]]\nname = \"Other\"\ndescription = \"The other restart.\"\n\
         triggers = [{ register = \"RESTART\", fields = [\"B_RST\"] }]\n\
         sources = [\"SRC\"]\n",
    )]);
    assert!(error.reason.contains("two sets"), "{error}");
}

/// A unit's table for its tests' journal: a row a word, an array's elements each with its own reset.
#[test]
fn a_unit_s_words_say_who_writes_them_and_where_each_begins() {
    let table = |named: &str, edits: &[(&str, &str)]| {
        let fs = files(&[("\"DATE\"", named)]);
        let text = edits.iter().fold(TYPE.to_owned(), |text, (from, to)| {
            assert!(text.contains(from), "{from}");
            text.replacen(from, to, 1)
        });
        fs.put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            text.as_bytes(),
        )
        .expect("the file system in memory takes it");
        let unit = Unit::load(&fs, Path::new(DIRECTORY)).expect("the unit loads");
        crate::words::of_block(unit.block()).expect("the table renders")
    };
    let plain = table("\"DATE\"", &[]);
    assert!(plain.contains("pub static PULSE: ::oer_portable_machine_model::BlockFacts"));
    for row in [
        "name: \"STATUS\", hardware: 0x1, triggers: 0x0, reset: 0x0, known: 0x0",
        "name: \"CLEAR\", hardware: 0x0, triggers: 0x7, reset: 0x0, known: 0x0",
    ] {
        assert!(plain.contains(row), "{row}: {plain}");
    }
    let array = table(
        "\"DATE%s\"",
        &[(
            "name = \"DATE\"\noffset = 0x10\n",
            "name = \"DATE%s\"\noffset = 0x10\ndim = { count = 2, stride = 4 }\n\
         element-resets = [{ value = 5 }, { value = 6, mask = 0xf }]\n",
        )],
    );
    for row in [
        "name: \"DATE0\", hardware: 0x0, triggers: 0x0, reset: 0x5, known: 0xffffffff",
        "name: \"DATE1\", hardware: 0x0, triggers: 0x0, reset: 0x6, known: 0xf",
    ] {
        assert!(array.contains(row), "{row}: {array}");
    }
}

/// A byte register is a division's as a word is, listed and reached as a byte; a register of sixteen bits is none.
#[test]
fn a_division_holds_bytes_and_no_half_word() {
    let of_width = |width: u32| {
        let fs = files(&[]);
        let control = "name = \"CONTROL\"\noffset = 0x0\n";
        let narrow = TYPE.replacen(control, &format!("{control}width = {width}\n"), 1);
        fs.put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            narrow.as_bytes(),
        )
        .expect("the type is kept");
        Unit::load(&fs, Path::new(DIRECTORY))
    };
    let unit = of_width(8).expect("the unit loads");
    let rendered = unit.render().expect("the unit renders");
    assert!(
        rendered.contains("const BYTES: &'static [usize] = &[0x0];"),
        "{rendered}"
    );
    let refused = of_width(16).expect_err("the unit is refused");
    assert!(
        refused.to_string().contains("32-bit words and bytes"),
        "{refused}"
    );
}

/// A division reads the bytes of a shared one and stores none of them; a word of a division that one holder has is
/// observed by nobody.
#[test]
fn a_division_observes_the_bytes_of_a_shared_one_alone() {
    let observing = |register: &str, shared: bool| {
        let fs = files(&[(
            "registers = [\"STATUS\"]\n",
            &format!("registers = [\"STATUS\"]\nobserves = [\"{register}\"]\n"),
        )]);
        let directory = Path::new(DIRECTORY);
        let unit = directory.join("facts/unit.toml");
        let text = FileSystem::read(&fs, &unit).expect("the unit's file");
        let mut text = String::from_utf8(text).expect("text");
        text.insert_str(0, "hart-local = true\n\n");
        if shared {
            text.push_str("\n[[images]]\nname = \"pend\"\nregister = \"PENDING%s\"\nvalue = 1\nsources = [\"SRC\"]\n");
        }
        text.push_str(&format!(
            "\n[[divisions]]\nname = \"Bytes\"\ndescription = \"Its bytes.\"\nregisters = [\"PENDING%s\"]\nshared = {shared}\nsources = [\"SRC\"]\n"
        ));
        fs.put(&unit, text.as_bytes()).expect("the unit is kept");
        let bytes = "\n[[registers]]\nname = \"PENDING%s\"\noffset = 0x40\nwidth = 8\n\
                     dim = { count = 2, stride = 1 }\n\n\
                     [[registers.fields]]\nname = \"ON\"\nbits = \"0\"\nclass = \"plain\"\n";
        fs.put(
            &directory.join("facts/type.toml"),
            format!("{TYPE}{bytes}").as_bytes(),
        )
        .expect("the type is kept");
        Unit::load(&fs, directory)
    };
    let rendered = observing("PENDING%s", true)
        .expect("the unit loads")
        .render()
        .expect("the unit renders");
    assert!(
        rendered.contains("const OBSERVED_SHARED_BYTES: &'static [usize] = &[0x40, 0x41];"),
        "{rendered}"
    );
    // Its stores are its images alone, for its hart's proof.
    assert!(rendered.contains("pub fn pend(&self, index: oer_portable_values_bounded::Index<2>, _hart: &oer_portable_machine_riscv::OnHart<H>)"));
    for (register, shared, why) in [
        ("PENDING%s", false, "for the bytes of a shared division"),
        ("CONTROL", true, "for the bytes of a shared division"),
        ("NONE", true, "is no register of the type"),
    ] {
        let refused = observing(register, shared).expect_err("the unit is refused");
        assert!(refused.to_string().contains(why), "{refused}");
    }
}
