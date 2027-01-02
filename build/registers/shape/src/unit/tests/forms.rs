//! The access forms a unit's facts state: rendered on the division that holds
//! their words, and refused where none does.

use std::path::Path;

use oer_host_os_files::Memory;

use crate::{Error, unit::Unit};

const TYPE: &str = r#"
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
    for (form, division) in [("pulse_end", "Events"), ("clear_images", "Driver")] {
        assert_eq!(
            unit.holder(form).map(|division| division.name.as_str()),
            Some(division),
            "{form}"
        );
    }
    let rust = unit.render().expect("the unit renders");
    let (driver, events) = (methods(&rust, "Driver"), methods(&rust, "Events"));
    let sample = "pub fn sample_pulse_end(&self) -> PulseEndSnapshot";
    assert!(events.contains(sample), "{events}");
    assert!(!driver.contains(sample));
    assert!(driver.contains("pub fn clear_images(&mut self)"));
    assert!(!events.contains("clear_images"));
    // The narrowing is the field's writer's.
    assert!(rust.contains("pub fn set_level_low_bits(&mut self, value: u8)"));
}

/// A sequence names elements by their numbers and writes them by their places. Where an
/// array's numbers begin past zero the two differ, and the wrong words would be written.
#[test]
fn a_sequence_over_elements_that_do_not_lie_at_their_own_places_is_refused() {
    let from_one = TYPE.replacen(
        "dim = { count = 4, stride = 4 }",
        "dim = { first = 1, count = 4, stride = 4 }",
        1,
    );
    assert_ne!(from_one, TYPE);
    let error = load_type(
        &from_one,
        &[("first = 0, count = 4", "first = 1, count = 2")],
    )
    .and_then(|unit| unit.render())
    .expect_err("the sequence is refused")
    .to_string();
    assert!(
        error.contains("IMAGE1 is not element 1 of its array"),
        "{error}"
    );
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
    let unit = load(&[shared]).expect("a sample with its acknowledgement is shared");
    let events = methods(&unit.render().expect("the unit renders"), "Events");
    assert!(
        events.contains("pub fn acknowledge_pulse_end(&self, snapshot: PulseEndSnapshot)"),
        "{events}"
    );
    assert!(events.contains("self.0.write_shared::<"), "{events}");
    assert!(!events.contains("&mut self"), "{events}");
    // The driver's sequence writes a word others write once it is shared.
    refused(
        &[(
            "registers = [\"POWER\", \"IMAGE%s\"]\n",
            "registers = [\"POWER\", \"IMAGE%s\"]\nshared = true\n",
        )],
        "a word of a shared division",
    );
}

/// A bank's status, clear and raw words are one shared division that is
/// copied, and only a shared division is.
#[test]
fn a_copied_bank_reads_its_raw_word() {
    let end = "interrupt = \"END\"\n";
    let copied = "interrupt = \"END\"\nshared = true\ncopy = true\n";
    let rust = load(&[(end, copied)])
        .expect("the unit loads")
        .render()
        .expect("the unit renders");
    assert!(
        rust.contains("oer_portable_machine_mmio::Copies<P, EventsWords>"),
        "{rust}"
    );
    assert!(rust.contains("Copy for Events<P>"));
    let events = methods(&rust, "Events");
    assert!(events.contains("pub fn read_raw(&self)"), "{events}");
    let alone = "interrupt = \"END\"\ncopy = true\n";
    refused(&[(end, alone)], "only a shared division");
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
    let end = "interrupt = \"END\"\n";
    let shared = format!("{end}shared = true\n");
    assert!(
        load_type(&own, &[])
            .expect("the unit loads")
            .render()
            .is_ok()
    );
    let error = load_type(&own, &[(end, &shared)])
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
                "registers = [\"POWER\", \"IMAGE%s\"]",
                "registers = [\"POWER\"]",
            ),
            (
                "[[snapshots]]",
                "[undivided]\nregisters = [\"IMAGE%s\"]\nreason = \"Nobody's.\"\n\n[[snapshots]]",
            ),
        ],
        "no division holds IMAGE",
    );
    refused(
        &[("register = \"IMAGE%s\"", "register = \"IMAGES%s\"")],
        "IMAGES%s is no register of the type",
    );
}

#[test]
fn a_form_has_a_method_s_name_of_its_own_and_a_source() {
    refused(
        &[("name = \"clear_images\"", "name = \"ClearImages\"")],
        "no lower_snake_case method or is taken",
    );
    refused(
        &[("name = \"clear_images\"", "name = \"set_level_low_bits\"")],
        "no lower_snake_case method or is taken",
    );
    refused(
        &[(
            "status = \"STATUS\"\nsources = [\"SRC\"]",
            "status = \"STATUS\"\nsources = [\"OTHER\"]",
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

/// The facts whose unit file ends with a record word of `register`, for `reason`.
fn with_record(register: &str, reason: &str) -> Result<Unit, Error> {
    let record = format!(
        "\n[[record-words]]\nregister = \"{register}\"\nreason = \"{reason}\"\nsources = [\"SRC\"]\n\n[[divisions]]\n"
    );
    Unit::load(
        &super::files(&[("\n[[divisions]]\n", record.as_str())]),
        std::path::Path::new(DIRECTORY),
    )
}

#[test]
fn a_record_word_gives_its_read_value_whole_and_no_other_word() {
    let method = "pub const fn record_word(self) -> u32";
    let none = super::unit().render().expect("the unit renders");
    assert!(!none.contains(method));
    let one = with_record("CONTROL", "a record keeps it")
        .expect("the unit loads")
        .render()
        .expect("the unit renders");
    assert_eq!(one.matches(method).count(), 1);
}

#[test]
fn a_record_word_is_a_held_word_with_a_value_and_a_reason() {
    for (register, reason, refused) in [
        ("CONTROL", " ", "names its reason"),
        ("NOWHERE", "a record", "no register of the type"),
        ("CLEAR", "a record", "no division reads"),
    ] {
        let error = with_record(register, reason).expect_err("the record word is refused");
        assert!(error.to_string().contains(refused), "{error}");
    }
}

/// The type whose image words are `kind`'s, with a record word of them.
fn image_record(kind: &str) -> Result<Unit, Error> {
    let images = "name = \"IMAGE%s\"\noffset = 0x10\n";
    let block = TYPE.replace(
        images,
        &format!("{images}{kind} = {{ sources = [\"SRC\"] }}\n"),
    );
    let record = "\n[[record-words]]\nregister = \"IMAGE%s\"\nreason = \"a record keeps it\"\nsources = [\"SRC\"]\n\n[[snapshots]]\n";
    load_type(
        &block,
        &[
            (
                "\n[[sequences]]\nname = \"clear_images\"\nsteps = [{ register = \"IMAGE%s\", first = 0, count = 4, value = 0 }]\nsources = [\"SRC\"]\n",
                "",
            ),
            ("\n[[snapshots]]\n", record),
        ],
    )
}

/// A command port's data words are read whole and a read changes none of them; a FIFO's read takes a value out.
#[test]
fn a_data_port_s_word_is_a_record_word_and_a_word_that_a_read_changes_is_none() {
    let port = image_record("data-port").expect("the unit loads");
    let rendered = port.render().expect("the unit renders");
    assert_eq!(rendered.matches("fn record_word(self)").count(), 1);
    let error = image_record("read-side-effect").expect_err("the record word is refused");
    assert!(
        error.to_string().contains("without a side effect"),
        "{error}"
    );
}
