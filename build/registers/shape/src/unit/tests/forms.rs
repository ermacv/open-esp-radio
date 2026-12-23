//! The access forms a unit's facts state: rendered on the division that holds
//! their words, and refused where none does.

use std::path::Path;

use oer_os_files::Memory;

use crate::{Error, unit::Unit};

const TYPE: &str = r#"
schema = 3

[type]
name = "PULSE"
description = "A synthetic pulse counter."
sources = ["SRC"]

[[interrupt-outputs]]
name = "END"
sources = ["SRC"]

[[interrupt-pairs]]
status = "STATUS"
clear = "CLEAR"
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "STATUS"
offset = 0x0

[[registers.fields]]
name = "ENDED"
bits = "0"
class = "read-only"

[[registers.fields]]
name = "LOST"
bits = "1"
class = "read-only"

[[registers]]
name = "CLEAR"
offset = 0x4

[[registers.fields]]
name = "ENDED"
bits = "0"
class = "write-trigger"

[[registers.fields]]
name = "LOST"
bits = "1"
class = "write-trigger"

[[registers]]
name = "RAW"
offset = 0x8

[[registers.fields]]
name = "EVENTS"
bits = "31:0"
class = "read-observed"

[[registers]]
name = "POWER"
offset = 0xc

[[registers.fields]]
name = "LEVEL"
bits = "5:0"
class = "plain"

[[registers]]
name = "IMAGE%s"
offset = 0x10
dim = { count = 4, stride = 4 }

[[registers.fields]]
name = "VALUE"
bits = "31:0"
class = "plain"
"#;

const UNIT: &str = r#"
[inputs]
sources = ["SRC"]

[[divisions]]
name = "Driver"
description = "The level and the images."
registers = ["POWER", "IMAGE%s"]
sources = ["SRC"]

[[divisions]]
name = "Events"
description = "The handler's words."
registers = ["STATUS", "CLEAR", "RAW"]
interrupt = "END"
sources = ["SRC"]

[[snapshots]]
name = "pulse_end"
status = "STATUS"
sources = ["SRC"]

[[zero-writes]]
name = "publish_raw_zero"
register = "RAW"
sources = ["SRC"]

[[sequences]]
name = "clear_images"
steps = [{ register = "IMAGE%s", first = 0, count = 4, value = 0 }]
sources = ["SRC"]

[[narrowings]]
name = "set_level_low_bits"
field = "POWER.LEVEL"
value = "u8"
arithmetic = "low-bits"
description = "The vendor stores the low six bits of its byte."
sources = ["SRC"]
"#;

/// The unit with each edit `(from, to)` applied once to its `unit.toml`.
fn load(edits: &[(&str, &str)]) -> Result<Unit, Error> {
    load_type(TYPE, edits)
}

/// The same over the type `block`.
fn load_type(block: &str, edits: &[(&str, &str)]) -> Result<Unit, Error> {
    Unit::load(&files(block, edits), Path::new(DIRECTORY))
}

/// The directory the test's unit lies in.
const DIRECTORY: &str = "/ip/vendor/pulse";

fn files(block: &str, edits: &[(&str, &str)]) -> Memory {
    let mut text = UNIT.to_owned();
    for (from, to) in edits {
        assert!(text.contains(from), "the unit holds no {from:?}");
        text = text.replacen(from, to, 1);
    }
    let directory = Path::new(DIRECTORY);
    let fs = Memory::new();
    for (file, text) in [
        ("type.toml", block),
        ("unit.toml", text.as_str()),
        (
            "sources.toml",
            "[[sources]]\nid = \"SRC\"\ndescription = \"A manual.\"\n",
        ),
    ] {
        fs.put(&directory.join("facts").join(file), text.as_bytes())
            .expect("the file system in memory takes it");
    }
    fs
}

fn refused(edits: &[(&str, &str)], why: &str) {
    let error = load(edits).expect_err("the unit is refused").to_string();
    assert!(error.contains(why), "{error}");
}

/// The text of every method of `division` in `rust`, whose items the render
/// leaves unindented: each of its `impl`s to the next item.
fn methods(rust: &str, division: &str) -> String {
    let head = format!(" {division}<P> {{");
    let mut inside = false;
    rust.lines()
        .filter(|line| {
            if line.starts_with("impl<") {
                inside = line.ends_with(&head);
            } else if ["pub struct ", "pub mod ", "pub trait "]
                .iter()
                .any(|item| line.starts_with(item))
            {
                inside = false;
            } else {
                // A line of the item it stands in.
            }
            inside
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

#[test]
fn a_form_is_a_method_of_the_division_that_holds_its_words() {
    let unit = load(&[]).expect("the unit loads");
    for (form, division) in [
        ("pulse_end", "Events"),
        ("publish_raw_zero", "Events"),
        ("clear_images", "Driver"),
    ] {
        assert_eq!(
            unit.holder(form).map(|division| division.name.as_str()),
            Some(division),
            "{form}"
        );
    }
    let rust = unit.render().expect("the unit renders");
    let (driver, events) = (methods(&rust, "Driver"), methods(&rust, "Events"));
    for method in [
        "pub fn sample_pulse_end(&self) -> PulseEndSnapshot",
        "pub fn publish_raw_zero(&mut self)",
    ] {
        assert!(events.contains(method), "{method}: {events}");
        assert!(!driver.contains(method), "{method}");
    }
    assert!(driver.contains("pub fn clear_images(&mut self)"));
    assert!(!events.contains("clear_images"));
    // The narrowing is the field's writer's.
    assert!(rust.contains("pub fn set_level_low_bits(&mut self, value: u8)"));
}

#[test]
fn a_snapshot_s_clear_word_is_written_by_its_acknowledgement_alone() {
    let events = |unit: Unit| methods(&unit.render().expect("the unit renders"), "Events");
    let with = events(load(&[]).expect("the unit loads"));
    assert!(with.contains("pub fn acknowledge_pulse_end(&mut self, snapshot: PulseEndSnapshot)"));
    assert!(!with.contains("pub fn trigger_clear"), "{with}");
    let without = "[[snapshots]]\nname = \"pulse_end\"\nstatus = \"STATUS\"\nsources = [\"SRC\"]\n";
    let without = events(load(&[(without, "")]).expect("the unit loads"));
    assert!(
        without.contains("pub fn trigger_clear_ended(&mut self)"),
        "the word has its own write where no snapshot is stated: {without}"
    );
}

/// The owner and the handler of a bank reach one part: it samples and
/// acknowledges through `&self`, by one store that reads nothing back, and
/// has no other form.
#[test]
fn a_shared_division_samples_and_acknowledges_and_has_no_other_form() {
    let shared = (
        "interrupt = \"END\"\n",
        "interrupt = \"END\"\nshared = true\n",
    );
    let zero =
        "[[zero-writes]]\nname = \"publish_raw_zero\"\nregister = \"RAW\"\nsources = [\"SRC\"]\n";
    let unit = load(&[shared, (zero, "")]).expect("a sample with its acknowledgement is shared");
    let events = methods(&unit.render().expect("the unit renders"), "Events");
    assert!(
        events.contains("pub fn acknowledge_pulse_end(&self, snapshot: PulseEndSnapshot)"),
        "{events}"
    );
    assert!(events.contains("self.0.write_shared::<"), "{events}");
    assert!(!events.contains("&mut self"), "{events}");
    refused(&[shared], "a word of a shared division");
}

/// The raw word with its store of zero is its owner's; the bank's shared
/// words read it, sample it and are copied.
#[test]
fn a_copied_bank_observes_the_raw_word_its_owner_writes() {
    let owner = (
        "registers = [\"POWER\", \"IMAGE%s\"]",
        "registers = [\"POWER\", \"IMAGE%s\", \"RAW\"]",
    );
    let bank = "registers = [\"STATUS\", \"CLEAR\", \"RAW\"]\ninterrupt = \"END\"\n";
    let copied = "registers = [\"STATUS\", \"CLEAR\"]\nobserves = [\"RAW\"]\ninterrupt = \"END\"\nshared = true\ncopy = true\n";
    let unit = load(&[owner, (bank, copied)]).expect("the unit loads");
    let rust = unit.render().expect("the unit renders");
    assert!(
        rust.contains("oer_portable_machine_mmio::Copies<P, EventsWords>"),
        "{rust}"
    );
    assert!(rust.contains("Copy for Events<P>"));
    assert!(rust.contains("const OBSERVED_WORDS: &'static [usize] = &[0x8];"));
    let events = methods(&rust, "Events");
    assert!(events.contains("pub fn read_raw(&self)"), "{events}");
    let driver = methods(&rust, "Driver");
    assert!(
        driver.contains("pub fn publish_raw_zero(&mut self)"),
        "{driver}"
    );
    // The word it reads is another's, and only a shared division reads one.
    let own = copied.replace("\"CLEAR\"]", "\"CLEAR\", \"RAW\"]");
    refused(&[(bank, &own)], "no other division holds");
    let alone = copied.replace("shared = true\ncopy = true\n", "");
    refused(&[owner, (bank, &alone)], "only a shared division");
}

/// A status word that is its own clear, with bits no field declares: the
/// acknowledgement keeps those as it reads them, which no shared word allows.
#[test]
fn a_shared_acknowledgement_reads_nothing_back() {
    let own = TYPE
        .replace(
            "[[interrupt-pairs]]\nstatus = \"STATUS\"\nclear = \"CLEAR\"\nsources = [\"SRC\"]\n",
            "",
        )
        .replacen("class = \"read-only\"", "class = \"write-one-to-clear\"", 2);
    let zero =
        "[[zero-writes]]\nname = \"publish_raw_zero\"\nregister = \"RAW\"\nsources = [\"SRC\"]\n";
    let end = "interrupt = \"END\"\n";
    let shared = format!("{end}shared = true\n");
    assert!(
        load_type(&own, &[(zero, "")])
            .expect("the unit loads")
            .render()
            .is_ok()
    );
    let error = load_type(&own, &[(zero, ""), (end, &shared)])
        .expect("the unit loads")
        .render()
        .expect_err("the acknowledgement is refused")
        .to_string();
    assert!(
        error.contains("keeps the undeclared bits of STATUS"),
        "{error}"
    );
}

/// A copy's store may only clear interrupts: another holder of the word
/// relies on every other one.
#[test]
fn a_copied_division_writes_nothing_but_clears() {
    refused(
        &[
            (
                "registers = [\"POWER\", \"IMAGE%s\"]\n",
                "registers = [\"POWER\"]\nshared = true\ncopy = true\n",
            ),
            (
                "[[snapshots]]",
                "[undivided]\nregisters = [\"IMAGE%s\"]\nreason = \"Nobody's.\"\n\n[[snapshots]]",
            ),
        ],
        "no copied division writes it",
    );
}

#[test]
fn a_form_whose_words_no_one_division_holds_is_refused() {
    refused(
        &[
            ("[\"STATUS\", \"CLEAR\", \"RAW\"]", "[\"STATUS\", \"RAW\"]"),
            (
                "[\"POWER\", \"IMAGE%s\"]",
                "[\"POWER\", \"IMAGE%s\", \"CLEAR\"]",
            ),
        ],
        "its words are held by several divisions",
    );
    refused(
        &[
            (
                "[\"STATUS\", \"CLEAR\", \"RAW\"]",
                "[\"STATUS\", \"CLEAR\"]",
            ),
            (
                "[[snapshots]]",
                "[undivided]\nregisters = [\"RAW\"]\nreason = \"Nobody's.\"\n\n[[snapshots]]",
            ),
        ],
        "no division holds RAW",
    );
    refused(
        &[("register = \"RAW\"", "register = \"ROW\"")],
        "ROW is no register of the type",
    );
}

#[test]
fn a_form_has_a_method_s_name_of_its_own_and_a_source() {
    refused(
        &[("name = \"publish_raw_zero\"", "name = \"PublishRawZero\"")],
        "no lower_snake_case method or is taken",
    );
    refused(
        &[(
            "name = \"publish_raw_zero\"",
            "name = \"set_level_low_bits\"",
        )],
        "no lower_snake_case method or is taken",
    );
    refused(
        &[(
            "register = \"RAW\"\nsources = [\"SRC\"]",
            "register = \"RAW\"\nsources = [\"OTHER\"]",
        )],
        "cites OTHER, no source of the unit",
    );
}

#[test]
fn a_status_word_without_its_clear_is_no_snapshot() {
    refused(
        &[("status = \"STATUS\"", "status = \"POWER\"")],
        "POWER has no interrupt pair in its type",
    );
}

/// Two status words and their two clears: a snapshot of the second is
/// acknowledged in the second.
#[test]
fn a_repeated_status_word_is_acknowledged_at_its_own_index() {
    let block = TYPE
        .replace(
            "name = \"STATUS\"\noffset = 0x0\n",
            "name = \"STATUS%s\"\noffset = 0x20\ndim = { count = 2, stride = 4 }\n",
        )
        .replace(
            "name = \"CLEAR\"\noffset = 0x4\n",
            "name = \"CLEAR%s\"\noffset = 0x28\ndim = { count = 2, stride = 4 }\n",
        )
        .replace(
            "status = \"STATUS\"\nclear = \"CLEAR\"",
            "status = \"STATUS%s\"\nclear = \"CLEAR%s\"",
        );
    let unit = load_type(
        &block,
        &[
            (
                "[\"STATUS\", \"CLEAR\", \"RAW\"]",
                "[\"STATUS%s\", \"CLEAR%s\", \"RAW\"]",
            ),
            ("status = \"STATUS\"", "status = \"STATUS1\""),
        ],
    )
    .expect("the unit loads");
    let snapshot = unit.forms().snapshots.first().expect("one snapshot");
    assert_eq!(snapshot.clear, "CLEAR1");
    let events = methods(&unit.render().expect("the unit renders"), "Events");
    assert!(events.contains("self.0.read::<0x24>() & PulseEndSnapshot::EVENTS"));
    assert!(
        events.contains("self.0.write::<0x2c>(snapshot.0)"),
        "{events}"
    );
}
