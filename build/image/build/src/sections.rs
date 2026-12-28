//! Where an image says that its standard sections lie:
//! `[package.metadata.open-radio.sections]`, a key for each of `text`, `rodata`,
//! `data` and `bss`. A section that is not named lies where the chip says
//! (`[memory] sections`).
//!
//! A value is the place alone, `"sram"` or `"psram"`, or a table of two words:
//!
//! - `runs`: where the section lies as the program runs;
//! - `from`: where its octets lie before the program's entry, `"psram"` (absent, the same):
//!   the payload that the bootstrap copied there. `bss` has none, since it comes
//!   from nowhere.
//!
//! What is done at the start, a copy, a clear or nothing, follows from the two and
//! is no word of the image. `flash` is known by its name in both words, and
//! refused until a program can run from it.

use oer_build_chip_facts::{RuntimeRegion, StandardSection};
use oer_build_chip_profile::image_sections::ImageSections;
use serde::Deserialize;
use serde_json::Value;

use crate::Result;

const KEY: &str = "sections";

/// A memory as the manifest names it.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Memory {
    Sram,
    Psram,
    Flash,
}

/// A section's value as the manifest writes it.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Runs(Memory),
    Place(Place),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    runs: Memory,
    from: Option<Memory>,
}

/// What `package`, in the workspace at `root`, says of its sections.
///
/// # Errors
///
/// `cargo metadata` fails, or as [`of_metadata`].
pub(crate) fn declared(
    parent: oer_os_process::Parent,
    root: &std::path::Path,
    package: &str,
) -> Result<ImageSections> {
    of_metadata(&crate::manifest::workspace_metadata(parent, root)?, package)
}

/// What `package` says in the workspace `metadata`, as [`declared`].
///
/// # Errors
///
/// The workspace has no `package`, or its word is malformed or names a place that
/// no program runs in yet.
pub(crate) fn of_metadata(metadata: &Value, package: &str) -> Result<ImageSections> {
    let mut sections = ImageSections::default();
    let Some(declared) = crate::manifest::declared(metadata, package, KEY)? else {
        return Ok(sections);
    };
    let entries = declared
        .as_object()
        .ok_or_else(|| format!("{package}: `{KEY}` is a table by section"))?;
    for (name, value) in entries {
        let refused = |error: &str| format!("{package}: `{KEY}.{name}`: {error}");
        let section = StandardSection::ALL
            .into_iter()
            .find(|section| section.name() == name)
            .ok_or_else(|| refused("no section of a choice: `text`, `rodata`, `data`, `bss`"))?;
        let place = match Written::deserialize(value).map_err(|_| {
            refused("a place, `\"sram\"` or `\"psram\"`, or `{ runs = \u{2026}, from = \u{2026} }`")
        })? {
            Written::Runs(runs) => Place { runs, from: None },
            Written::Place(place) => place,
        };
        if section == StandardSection::Bss && place.from.is_some() {
            return Err(refused("it comes from nowhere and has no `from`").into());
        }
        let region = match (place.runs, place.from) {
            (Memory::Flash, _) | (_, Some(Memory::Flash)) => {
                return Err(refused("no program runs from the flash yet").into());
            }
            (_, Some(Memory::Sram)) => {
                return Err(refused("no octets lie in the SRAM before the program's entry").into());
            }
            (Memory::Sram, _) => RuntimeRegion::Sram,
            (Memory::Psram, _) => RuntimeRegion::Psram,
        };
        *sections.of_mut(section) = Some(region);
    }
    Ok(sections)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(value: &Value) -> Result<ImageSections> {
        let metadata = json!({"packages": [
            {"name": "image", "metadata": {"open-radio": {"sections": value}}},
        ]});
        of_metadata(&metadata, "image")
    }

    #[test]
    fn each_section_is_read_by_itself_in_both_forms() {
        let plain = json!({"packages": [{"name": "plain", "metadata": null}]});
        assert_eq!(
            of_metadata(&plain, "plain").unwrap(),
            ImageSections::default()
        );
        let read = read(&json!({
            "bss": "sram",
            "data": { "runs": "sram", "from": "psram" },
            "rodata": "psram",
        }))
        .unwrap();
        assert_eq!(
            read,
            ImageSections {
                text: None,
                rodata: Some(RuntimeRegion::Psram),
                data: Some(RuntimeRegion::Sram),
                bss: Some(RuntimeRegion::Sram),
            }
        );
    }

    #[test]
    fn a_word_that_nothing_answers_to_is_refused_naming_its_section() {
        for (value, says) in [
            (json!("sram"), "`sections` is a table"),
            (json!({ "stack": "sram" }), "`sections.stack`: no section"),
            (json!({ "bss": "retained" }), "`sections.bss`: a place"),
            (
                json!({ "data": { "from": "psram" } }),
                "`sections.data`: a place",
            ),
            (
                json!({ "bss": { "runs": "sram", "from": "psram" } }),
                "comes from nowhere",
            ),
            (json!({ "text": "flash" }), "no program runs from the flash"),
            (
                json!({ "text": { "runs": "psram", "from": "flash" } }),
                "no program runs from the flash",
            ),
            (
                json!({ "data": { "runs": "sram", "from": "sram" } }),
                "no octets lie in the SRAM",
            ),
        ] {
            let error = read(&value).unwrap_err().to_string();
            assert!(error.contains(says), "{value}: {error}");
        }
    }
}
