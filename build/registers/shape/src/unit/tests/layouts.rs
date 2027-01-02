//! The structures in RAM a unit's facts hold beside its registers.

use std::path::Path;

use oer_host_os_files::Memory;

use crate::{Error, unit::Unit};

/// The directory the test's unit lies in.
const DIRECTORY: &str = "/ip/vendor/pulse";

const TYPE: &str = r#"
[type]
name = "PULSE"
description = "A synthetic pulse counter."
sources = ["SRC"]

[review]
sources = ["SRC"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[[registers]]
name = "RECORD"
offset = 0x0

[[registers.fields]]
name = "VALUE"
bits = "31:0"
class = "plain"
carries = ["PULSE_RECORD.CONTROL"]
"#;

const UNIT: &str = r#"
[inputs]
sources = ["SRC"]

[[divisions]]
name = "Driver"
description = "The record's word."
registers = ["RECORD"]
sources = ["SRC"]
"#;

const RECORD: &str = r#"
[layout]
name = "PULSE_RECORD"
description = "What the counter leaves of a pulse."
size = 4
align = 4

[layout.review]
sources = ["SRC"]
provenance = "reviewed"
accuracy = "exact"
completeness = "complete"
naming = "descriptive"

[[layout.words]]
name = "CONTROL"
offset = 0x0
access = "shared"

[[layout.words.fields]]
name = "COUNT"
bits = "7:0"
writer = "hardware"
description = "The count."
"#;

fn load(record: Option<&str>) -> Result<Unit, Error> {
    Unit::load(&files(record), Path::new(DIRECTORY))
}

/// The unit's files, with the layout `record` in `facts/layouts`.
fn files(record: Option<&str>) -> Memory {
    let fs = Memory::new();
    let facts = Path::new(DIRECTORY).join("facts");
    let sources = "[[sources]]\nid = \"SRC\"\ndescription = \"A manual.\"\n";
    for (file, text) in [
        ("type.toml", TYPE),
        ("unit.toml", UNIT),
        ("sources.toml", sources),
    ]
    .into_iter()
    .chain(record.map(|text| ("layouts/record.toml", text)))
    {
        fs.put(&facts.join(file), text.as_bytes())
            .expect("the file system in memory takes it");
    }
    fs
}

fn refused(from: &str, to: &str, why: &str) {
    assert!(RECORD.contains(from), "{from}");
    let error = load(Some(&RECORD.replacen(from, to, 1)))
        .expect_err("the layout is refused")
        .to_string();
    assert!(error.contains(why), "{error}");
}

#[test]
fn a_layout_is_a_type_of_the_unit_s_module() {
    let unit = load(Some(RECORD)).expect("the unit loads");
    assert_eq!(unit.layouts().len(), 1);
    let rust = unit.render().expect("the unit renders");
    for item in [
        "pub mod layouts {",
        "pub struct PulseRecord {",
        "PulseRecordControl",
    ] {
        assert!(rust.contains(item), "{item}: {rust}");
    }
}

#[test]
fn a_unit_without_layouts_has_no_module_of_them() {
    let unit = Unit::load(
        &{
            let fs = files(None);
            let plain = TYPE.replace("carries = [\"PULSE_RECORD.CONTROL\"]\n", "");
            assert_ne!(plain, TYPE);
            fs.put(
                &Path::new(DIRECTORY).join("facts/type.toml"),
                plain.as_bytes(),
            )
            .expect("the file system in memory takes it");
            fs
        },
        Path::new(DIRECTORY),
    )
    .expect("the unit loads");
    assert!(unit.layouts().is_empty());
    assert!(!unit.render().expect("the unit renders").contains("layouts"));
}

/// A field carries a range of a layout of the unit's own, as wide as the field
/// at the most.
#[test]
fn a_field_carries_a_range_the_unit_states_and_the_field_holds() {
    let error = load(None).expect_err("no layout holds the range");
    assert_eq!(error.entity, "PULSE.RECORD.VALUE");
    assert!(error.reason.contains("names no layout range"), "{error}");
    let fs = files(Some(RECORD));
    let narrow = TYPE.replace("bits = \"31:0\"", "bits = \"6:0\"");
    assert_ne!(narrow, TYPE);
    fs.put(
        &Path::new(DIRECTORY).join("facts/type.toml"),
        narrow.as_bytes(),
    )
    .expect("the file system in memory takes it");
    let error = Unit::load(&fs, Path::new(DIRECTORY)).expect_err("the range is wider");
    assert!(error.reason.contains("past the field's 7 bits"), "{error}");
}

#[test]
fn a_layout_cites_the_unit_s_sources_and_names_no_region_of_a_chip() {
    refused(
        "sources = [\"SRC\"]",
        "sources = [\"OTHER\"]",
        "cites OTHER, no source of the unit",
    );
    refused(
        "align = 4",
        "align = 4\nplacement = [\"psram\"]",
        "names the RAM region psram, a chip's",
    );
    refused(
        "bits = \"7:0\"\nwriter = \"hardware\"",
        "bits = \"31:0\"\nwriter = \"cpu\"\nplacement = [\"psram\"]",
        "a typed address lies in the dma-window region only",
    );
    refused("size = 4", "size = 8", "do not cover the layout's size");
}

/// An address the hardware alone writes is read as its bits: the register's
/// accessor asks no memory of its instance.
#[test]
fn an_address_the_hardware_writes_is_read_as_its_bits() {
    let rendered = |class: &str| {
        let text = TYPE
            .replace(
                "carries = [\"PULSE_RECORD.CONTROL\"]",
                "pointer = { points-to = \"PULSE_RECORD\", placement = \"dma-window\", encoding = { width = 32, shift = 0 }, sources = [\"SRC\"] }",
            )
            .replace("class = \"plain\"", &format!("class = \"{class}\""));
        let placed = RECORD.replace("align = 4", "align = 4\nplacement = [\"dma-window\"]");
        let fs = files(Some(&placed));
        fs.put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            text.as_bytes(),
        )
        .expect("the file system in memory takes it");
        Unit::load(&fs, Path::new(DIRECTORY))
            .expect("the unit loads")
            .render()
            .expect("the unit renders")
    };
    assert!(rendered("plain").contains("Reaches<M>"));
    let read = rendered("read-only");
    assert!(!read.contains("Reaches<M>"));
    assert!(read.contains("pub fn read_record(&self)"), "{read}");
}

#[test]
fn an_interrupt_pair_cites_the_unit_s_sources() {
    let with = |source: &str| {
        let fs = files(Some(RECORD));
        let text = format!(
            "{TYPE}\n[[interrupt-pairs]]\nstatus = \"RECORD\"\nclear = \"RECORD\"\nsources = [\"{source}\"]\n"
        );
        fs.put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            text.as_bytes(),
        )
        .expect("the file system in memory takes it");
        Unit::load(&fs, Path::new(DIRECTORY))
    };
    assert!(with("SRC").is_ok());
    let error = with("OTHER").expect_err("no source of the unit");
    assert_eq!(error.entity, "PULSE.RECORD -> RECORD");
    assert!(error.reason.contains("cites OTHER"), "{error}");
}

/// A register's address is of a layout of the unit's own, placed in the
/// instance's memory.
#[test]
fn a_pointer_names_the_instance_s_memory_and_a_layout_placed_in_it() {
    let pointing = |to: &str, placement: &str, source: &str| {
        let text = TYPE.replace(
            "carries = [\"PULSE_RECORD.CONTROL\"]",
            &format!(
                "pointer = {{ points-to = \"{to}\", placement = \"{placement}\", encoding = {{ width = 32, shift = 0 }}, sources = [\"{source}\"] }}"
            ),
        );
        assert_ne!(text, TYPE);
        let placed = RECORD.replace("align = 4", "align = 4\nplacement = [\"dma-window\"]");
        let fs = files(Some(&placed));
        fs.put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            text.as_bytes(),
        )
        .expect("the file system in memory takes it");
        Unit::load(&fs, Path::new(DIRECTORY))
    };
    let unit = pointing("PULSE_RECORD", "dma-window", "SRC").expect("its own layout, placed");
    assert!(unit.addresses_memory());
    for (to, placement, source, why) in [
        (
            "OTHER",
            "dma-window",
            "SRC",
            "it points to OTHER, no layout of the unit",
        ),
        (
            "PULSE_RECORD",
            "dma-window",
            "OTHER",
            "cites OTHER, no source of the unit",
        ),
        (
            "PULSE_RECORD",
            "psram",
            "SRC",
            "its address lies in psram, a chip's region",
        ),
    ] {
        let error = pointing(to, placement, source).expect_err(why);
        assert_eq!(error.entity, "PULSE.RECORD.VALUE");
        assert!(error.reason.contains(why), "{error}");
    }
    // Neither pointer nor address: its instance names no memory.
    assert!(
        !load(Some(RECORD))
            .expect("the unit loads")
            .addresses_memory()
    );
}

/// The type `TYPE` whose record's low byte holds the flag set `named`, with the set `CHANNELS` of its own.
fn with_flags(named: &str) -> Result<Unit, Error> {
    let block = TYPE.replace(
        "bits = \"31:0\"\nclass = \"plain\"\ncarries = [\"PULSE_RECORD.CONTROL\"]\n",
        &format!(
            "bits = \"7:0\"\nclass = \"plain\"\nflags = \"{named}\"\n\n[[flags]]\nname = \"CHANNELS\"\n\
             flag = \"CHANNEL\"\ndescription = \"The channels that count.\"\nwidth = 8\n\
             bits = [{{ name = \"FIRST\", bit = 0, sources = [\"SRC\"] }}, {{ name = \"FIFTH\", bit = 4, sources = [\"SRC\"] }}]\n\
             sources = [\"SRC\"]\n"
        ),
    );
    let files = files(None);
    files
        .put(
            &Path::new(DIRECTORY).join("facts/type.toml"),
            block.as_bytes(),
        )
        .expect("the file system in memory takes it");
    let unit = format!(
        "{UNIT}\n[[zero-based-field-writes]]\nname = \"publish_channels\"\nfields = [\"RECORD.VALUE\"]\n\
         whole-word-bits = {{ value = 0x80000000, sources = [\"SRC\"] }}\nsources = [\"SRC\"]\n"
    );
    files
        .put(
            &Path::new(DIRECTORY).join("facts/unit.toml"),
            unit.as_bytes(),
        )
        .expect("the file system in memory takes it");
    Unit::load(&files, Path::new(DIRECTORY))
}

/// A set of named bits that one type's field holds is the type's, in its module's `dictionaries`.
#[test]
fn a_field_holds_a_flag_set_of_its_own_type() {
    let rust = with_flags("CHANNELS")
        .and_then(|unit| unit.render())
        .expect("the set is the type's");
    let dictionaries = rust
        .split("pub mod dictionaries {")
        .nth(1)
        .expect("the type's dictionaries");
    assert!(dictionaries.contains("pub struct Channels(u32);"));
    assert!(dictionaries.contains("Self::Fifth => 0x10,"));
    assert!(
        rust.contains("value: super::dictionaries::Channels"),
        "{rust}"
    );
    // The same set by its name from the unit's module, where a division's own method takes it.
    assert!(
        rust.contains("pub fn publish_channels(&mut self, value: dictionaries::Channels)"),
        "{rust}"
    );
    let error = with_flags("OTHERS").map(drop).expect_err("no such set");
    assert!(
        error.to_string().contains("no flag set of the type"),
        "{error}"
    );
}
