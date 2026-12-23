//! The structures in RAM a unit's facts hold beside its registers.

use std::path::Path;

use oer_os_files::Memory;

use crate::{Error, unit::Unit};

/// The directory the test's unit lies in.
const DIRECTORY: &str = "/ip/vendor/pulse";

const TYPE: &str = r#"
schema = 3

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
schema = 1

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
fn a_layout_cites_the_unit_s_sources_and_names_no_ram() {
    refused(
        "sources = [\"SRC\"]",
        "sources = [\"OTHER\"]",
        "cites OTHER, no source of the unit",
    );
    refused(
        "align = 4",
        "align = 4\nplacement = [\"dma-window\"]",
        "names a RAM region or an address in one",
    );
    refused(
        "bits = \"7:0\"\nwriter = \"hardware\"",
        "bits = \"31:0\"\nwriter = \"cpu\"\nplacement = [\"dma-window\"]",
        "names a RAM region or an address in one",
    );
    refused("size = 4", "size = 8", "do not cover the layout's size");
}
