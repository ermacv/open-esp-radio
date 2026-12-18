//! The layout's sections: the one place their names are written.
//!
//! The family layer's `[[sections]]` names, for each image, the spans of
//! output sections its linker script places, the symbols of their bounds
//! and of their load images, what the boot does with each (copies it from
//! its load image, zeroes it, refuses every input of it, or keeps it) and
//! the input sections a zeroed or refused span takes. Everything else that
//! names them is made from this table: the runtime's declarations of the
//! bounds and its entry's copies and clears, the bootstrap's clear and
//! stack, the layout crate's zeroed table, the facts' `[staged]
//! zeroed-inputs` and the bounds of the placement rules (`span`). The
//! linker scripts are written by hand; a test keeps the names they define
//! equal to this table.

use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::{Error, Result};

/// The step of the entries' loops: one word, `lw`/`sw`. The facts'
/// `[staged] entry-loop-step-bytes` states it for the linker scripts, and
/// the facts are refused where the two differ.
pub const ENTRY_LOOP_STEP_BYTES: u32 = 4;

/// The image whose linker script places a span.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SectionImage {
    /// The flash-resident first stage (`linker/bootstrap/`).
    Bootstrap,
    /// The stage-two image in PSRAM (`linker/runtime/`).
    Runtime,
}

/// What the image's boot does with a span. A zeroed or refused span names
/// the input sections it takes: `name` or `name.*`, as the script writes
/// them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AtBoot {
    /// The entry copies it from its load image, word by word.
    Copied,
    /// The entry zeroes it, word by word.
    Zeroed(Vec<String>),
    /// The script refuses every input of it and asserts it empty: no entry
    /// initializes it.
    Refused(Vec<String>),
    /// The entry does not touch it.
    Kept,
}

/// One span of output sections of one image.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Section {
    pub image: SectionImage,
    /// The span's name in the generated code, a Rust identifier, unique in
    /// its image.
    pub id: String,
    /// The output sections it spans, in the script's order.
    pub outputs: Vec<String>,
    /// The symbols of its `[start, end)`; none for a span the script bounds
    /// by no symbol of its own.
    pub bounds: Option<[String; 2]>,
    /// The symbols of its load image's `[start, end)`, for a span the entry
    /// copies or the script places at another load address.
    pub load: Option<[String; 2]>,
    pub at_boot: AtBoot,
    /// Other symbols the script defines in or at the span (an alias of a
    /// bound, a word of a header, the psABI's global pointer).
    pub marks: Vec<String>,
}

impl AtBoot {
    /// The input sections of a zeroed or refused span; none for the others.
    pub fn inputs(&self) -> &[String] {
        match self {
            Self::Zeroed(inputs) | Self::Refused(inputs) => inputs,
            Self::Copied | Self::Kept => &[],
        }
    }
}

impl Section {
    /// Every symbol of the span: its bounds, its load bounds and its marks.
    pub fn symbols(&self) -> impl Iterator<Item = &str> {
        self.bounds
            .iter()
            .chain(&self.load)
            .flatten()
            .chain(&self.marks)
            .map(String::as_str)
    }
}

/// A lowercase Rust identifier: a letter, then letters, digits or `_`.
fn rust_identifier(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Check the table: unique ids that are Rust identifiers, each symbol once
/// in its image, the bounds and inputs each kind needs, and no copy in the
/// bootstrap (its loader places what it loads).
pub fn check(sections: &[Section]) -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    for section in sections {
        let name = format!("{:?} span `{}`", section.image, section.id);
        if !rust_identifier(&section.id) {
            return Err(format!("{name}: the id is no identifier").into());
        }
        if !ids.insert((section.image, section.id.as_str())) {
            return Err(format!("{name}: a second span of that id").into());
        }
        if section.outputs.is_empty() {
            return Err(format!("{name}: spans no output section").into());
        }
        for symbol in section.symbols() {
            if !symbols.insert((section.image, symbol)) {
                return Err(format!("{name}: `{symbol}` is named twice").into());
            }
        }
        let (bounded, loaded) = match &section.at_boot {
            AtBoot::Copied => (true, true),
            AtBoot::Zeroed(inputs) | AtBoot::Refused(inputs) => {
                if inputs.is_empty() {
                    return Err(format!("{name}: a zeroed or refused span names its inputs").into());
                }
                (true, false)
            }
            AtBoot::Kept => (false, false),
        };
        if bounded && section.bounds.is_none() {
            return Err(format!("{name}: a {:?} span needs its bounds", section.at_boot).into());
        }
        if loaded && section.load.is_none() {
            return Err(format!("{name}: a copied span needs its load bounds").into());
        }
        if section.image == SectionImage::Bootstrap && section.at_boot == AtBoot::Copied {
            return Err(format!("{name}: the bootstrap copies nothing").into());
        }
    }
    Ok(())
}

/// The input sections the runtime's script places in a span its boot zeroes
/// or refuses, in the table's order: the image linker refuses initialized
/// bytes in them.
pub fn zeroed_inputs(sections: &[Section]) -> Vec<String> {
    sections
        .iter()
        .filter(|section| section.image == SectionImage::Runtime)
        .flat_map(|section| section.at_boot.inputs().iter().cloned())
        .collect()
}

/// The family layer's spans, which every chip shares: what a build that
/// names no chip (the layout crate's) generates from.
pub fn family() -> Result<Vec<Section>> {
    const FAMILY: &str = "chips/family/facts/layers/family.toml";
    let text = crate::tracked::text(FAMILY).ok_or("the family layer is tracked")?;
    let mut table: Table = toml::from_str(text).map_err(|error| format!("{FAMILY}: {error}"))?;
    let sections = table
        .remove("sections")
        .ok_or_else(|| format!("{FAMILY} names no `[[sections]]`"))?;
    let sections: Vec<Section> = sections
        .try_into()
        .map_err(|error| format!("{FAMILY}: `[[sections]]`: {error}"))?;
    check(&sections)?;
    Ok(sections)
}

/// Replace every `span` of the runtime's `[placement]` with the symbols it
/// stands for: a range rule's `span = [first, last]` (or `[only]`) is the
/// start of the first span's bounds and the end of the last's; the image's
/// and the entry text's `span` the same.
pub(crate) fn resolve_spans(table: &mut Table) -> Result<()> {
    let bounds: Vec<(String, [String; 2])> = match table.get("sections") {
        None => Vec::new(),
        Some(sections) => {
            let sections: Vec<Section> = sections
                .clone()
                .try_into()
                .map_err(|error| format!("`[[sections]]`: {error}"))?;
            check(&sections)?;
            sections
                .into_iter()
                .filter(|section| section.image == SectionImage::Runtime)
                .filter_map(|section| Some((section.id, section.bounds?)))
                .collect()
        }
    };
    let span = |value: &Value| -> Result<[String; 2]> {
        let ids: Vec<&str> = value
            .as_array()
            .and_then(|ids| ids.iter().map(Value::as_str).collect())
            .ok_or("a `span` is an array of span ids")?;
        let bound = |id: &str| {
            bounds
                .iter()
                .find(|(each, _)| each == id)
                .map(|(_, bounds)| bounds)
                .ok_or_else(|| {
                    Error::from(format!(
                        "`span` names `{id}`, no bounded span of the runtime"
                    ))
                })
        };
        match ids.as_slice() {
            [only] => Ok(bound(only)?.clone()),
            [first, last] => Ok([bound(first)?[0].clone(), bound(last)?[1].clone()]),
            _ => Err("a `span` names one span or the first and the last".into()),
        }
    };
    let Some(Value::Table(placement)) = table.get_mut("placement") else {
        return Ok(());
    };
    if let Some(Value::Table(image)) = placement.get_mut("image")
        && let Some(value) = image.remove("span")
    {
        let [start, end] = span(&value)?;
        image.insert("start".to_string(), Value::String(start));
        image.insert("end".to_string(), Value::String(end));
    }
    if let Some(Value::Table(entry)) = placement.get_mut("entry")
        && let Some(value) = entry.remove("span")
    {
        let [start, end] = span(&value)?;
        entry.insert(
            "text".to_string(),
            Value::Array(alloc::vec![Value::String(start), Value::String(end)]),
        );
    }
    if let Some(Value::Array(rules)) = placement.get_mut("range") {
        for rule in rules {
            if let Some(fields) = rule.as_table_mut()
                && let Some(value) = fields.remove("span")
            {
                let [start, end] = span(&value)?;
                fields.insert(
                    "range".to_string(),
                    Value::Array(alloc::vec![Value::String(start), Value::String(end)]),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
