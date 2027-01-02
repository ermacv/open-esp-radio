//! The interrupt numbers of a chip's rows against the vendor's own list.
//!
//! The rows of the chip (`soc/<vendor>/<soc>/registers/chip.toml`) name each source and its
//! number, bound or not. The vendor's list is the enumeration of the pinned
//! `soc/interrupts.h`. A number that a row has wrong, or two rows exchanged, build: here
//! they are seen.

use std::{collections::BTreeMap, path::Path};

use oer_build_pins_artifacts::Manifest;
use oer_build_registers_model::Chip;
use oer_host_os_files::Host;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The enumeration's end, which is no source.
const END: &str = "MAX";

/// Compare the rows of `chip` with the vendor's list.
///
/// # Errors
///
/// The model or the list cannot be read, or they differ.
pub fn check(root: &Path, chip: &str) -> Result<()> {
    let manifest = Manifest::load(root, chip)?;
    let id = format!("esp-idf/components/soc/{chip}/include/soc/interrupts.h");
    let header = std::fs::read_to_string(manifest.location(root, manifest.artifact(&id)?)?)?;
    let model = Chip::load(&Host, root, chip)?.model;
    let rows = model
        .interrupts()
        .iter()
        .map(|interrupt| (interrupt.source, interrupt.name.as_str()))
        .chain(
            model
                .unbound_interrupts()
                .iter()
                .map(|interrupt| (interrupt.source, interrupt.name.as_str())),
        )
        .collect::<BTreeMap<_, _>>();
    let differences = differences(&rows, &enumeration(&header)?);
    if !differences.is_empty() {
        return Err(format!(
            "the interrupt sources of {chip}: {}",
            differences.join("; ")
        )
        .into());
    }
    println!(
        "the {} interrupt sources of {chip} are the vendor's",
        rows.len()
    );
    Ok(())
}

/// The sources of the header's one enumeration by their numbers, their names without the
/// vendor's prefix and suffix: an entry without a number follows the one before it.
fn enumeration(header: &str) -> Result<BTreeMap<u16, String>> {
    let body = header
        .split_once("typedef enum")
        .and_then(|(_, rest)| rest.split_once('{'))
        .and_then(|(_, rest)| rest.split_once('}'))
        .ok_or("the header has no enumeration")?
        .0;
    let mut sources = BTreeMap::new();
    let mut next = 0_u16;
    for line in body.lines() {
        let entry = line
            .split_once("//")
            .map_or(line, |(entry, _)| entry)
            .split_once("/*")
            .map_or_else(
                || line.split("//").next().unwrap_or(line),
                |(entry, _)| entry,
            )
            .trim()
            .trim_end_matches(',');
        let Some(rest) = entry.strip_prefix("ETS_") else {
            continue;
        };
        let (name, number) = match rest.split_once('=') {
            Some((name, number)) => (name.trim(), number.trim().parse()?),
            None => (rest.trim(), next),
        };
        next = number.checked_add(1).ok_or("the enumeration's number")?;
        let name = bare(name);
        if name == END {
            continue;
        }
        if let Some(other) = sources.insert(number, name.to_owned()) {
            return Err(format!("{number} is {other} and {name}").into());
        }
    }
    if sources.is_empty() {
        return Err("the header's enumeration names no source".into());
    }
    Ok(sources)
}

/// A name without what the vendor ends it with.
fn bare(name: &str) -> &str {
    ["_INTR_SOURCE", "_SOURCE", "_INTR"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .unwrap_or(name)
}

/// Each number whose name differs, or that one side alone has.
fn differences(rows: &BTreeMap<u16, &str>, vendor: &BTreeMap<u16, String>) -> Vec<String> {
    let absent = "nothing";
    rows.keys()
        .chain(vendor.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|number| {
            let ours = rows.get(number).map(|name| bare(name));
            let theirs = vendor.get(number).map(String::as_str);
            (ours != theirs).then(|| {
                format!(
                    "{number} is {} here and {} there",
                    ours.unwrap_or(absent),
                    theirs.unwrap_or(absent)
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "/* The sources. */\ntypedef enum {\n    \
        ETS_FIRST_INTR_SOURCE = 0, /**< the first */\n    \
        ETS_SECOND_INTR_SOURCE,\n    \
        ETS_FAR_INTR_SOURCE = 7, // far\n    \
        ETS_LAST_INTR_SOURCE,\n    \
        ETS_MAX_INTR_SOURCE,\n} periph_interrupt_t;\n";

    #[test]
    fn an_entry_without_a_number_follows_the_one_before_it() {
        let sources = enumeration(HEADER).expect("the enumeration");
        assert_eq!(
            sources.into_iter().collect::<Vec<_>>(),
            [(0, "FIRST"), (1, "SECOND"), (7, "FAR"), (8, "LAST")]
                .map(|(number, name)| (number, name.to_owned()))
        );
    }

    #[test]
    fn two_rows_exchanged_a_missing_and_a_foreign_one_are_seen() {
        let vendor = enumeration(HEADER).expect("the enumeration");
        let right = BTreeMap::from([(0, "FIRST"), (1, "SECOND"), (7, "FAR"), (8, "LAST")]);
        assert!(differences(&right, &vendor).is_empty());
        let exchanged = BTreeMap::from([(0, "SECOND"), (1, "FIRST"), (7, "FAR"), (9, "LAST")]);
        assert_eq!(
            differences(&exchanged, &vendor),
            [
                "0 is SECOND here and FIRST there",
                "1 is FIRST here and SECOND there",
                "8 is nothing here and LAST there",
                "9 is LAST here and nothing there",
            ]
        );
    }

    #[test]
    fn a_header_without_sources_is_no_list() {
        assert!(enumeration("typedef enum { } empty;").is_err());
        assert!(enumeration("int nothing;").is_err());
    }
}
