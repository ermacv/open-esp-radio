//! The review of a register or field: what is asserted of it, from which
//! sources, and the rules its name follows.

use oer_tools_registers_contracts::{FactAccuracy, FactCompleteness, FactProvenance, NameOrigin};
use serde::{Deserialize, Serialize};

/// The review of the entity it names.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ReviewAnnotation {
    pub entity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<FactProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<FactAccuracy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completeness: Option<FactCompleteness>,
    /// Origin of a register or field name. An opaque name, and only an opaque
    /// name, ends in [`OPAQUE_SUFFIX`]; a vendor name cites its source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naming: Option<NameOrigin>,
}

/// Suffix that marks a register or field whose meaning is not established.
pub const OPAQUE_SUFFIX: &str = "_OPAQUE";

/// Other spellings of unknown meaning; an opaque name uses [`OPAQUE_SUFFIX`].
const UNESTABLISHED_WORDS: [&str; 3] = ["UNKNOWN", "UNNAMED", "UNCLASSIFIED"];

/// Name words that record how the vendor writes bits rather than what they
/// mean: a name made of them describes no established meaning.
const WRITER_WORDS: [&[&str]; 3] = [&["SET", "BY"], &["FORCE", "ZERO"], &["FORCE", "ONE"]];

/// A name that states position or a writer's action instead of meaning:
/// a trailing register offset, bit positions alone, a writer's action, or a
/// complete written image. Such a name is opaque and ends in
/// [`OPAQUE_SUFFIX`], with the position inside it.
fn positional_reason(leaf: &str) -> Option<&'static str> {
    let words: Vec<&str> = leaf.split('_').collect();
    let offset = words.last().is_some_and(|word| {
        (3..=4).contains(&word.len())
            && word
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
            && word.chars().any(|c| c.is_ascii_digit())
    });
    if offset && words.len() > 1 {
        return Some("a register offset");
    }
    if words
        .iter()
        .all(|word| matches!(*word, "BIT" | "BITS") || word.chars().all(|c| c.is_ascii_digit()))
    {
        return Some("bit positions alone");
    }
    if WRITER_WORDS.iter().any(|pattern| {
        words
            .windows(pattern.len())
            .any(|window| window == *pattern)
    }) {
        return Some("the vendor's write action");
    }
    if matches!(words.as_slice(), ["IMAGE"] | ["INIT", "IMAGE"]) {
        return Some("a complete written image");
    }
    None
}

/// The only name an opaque register or field may carry: its position.
/// A register is `WORD_<offset>_OPAQUE` with its four-digit hexadecimal
/// offset in its parent, a field `BIT_<n>_OPAQUE` or
/// `BITS_<low>_<high>_OPAQUE`; an array inserts `_%s` before the suffix and
/// names the position of its first element.
pub fn opaque_position_name(position: Position, array: bool) -> String {
    let index = if array { "_%s" } else { "" };
    match position {
        Position::Register { offset } => format!("WORD_{offset:04X}{index}{OPAQUE_SUFFIX}"),
        Position::Field { offset, width: 1 } => format!("BIT_{offset}{index}{OPAQUE_SUFFIX}"),
        Position::Field { offset, width } => format!(
            "BITS_{offset}_{}{index}{OPAQUE_SUFFIX}",
            offset.saturating_add(width.saturating_sub(1))
        ),
    }
}

/// Where a register or field lies: a register's offset in its parent, a
/// field's lowest bit and width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Position {
    Register { offset: u32 },
    Field { offset: u32, width: u32 },
}

/// A register or field name claims no more meaning than its origin supports:
/// every one is reviewed as vendor, descriptive or opaque; an opaque entity,
/// and only an opaque one, ends in [`OPAQUE_SUFFIX`] and is named by its
/// position (`opaque_name`), no name spells unknown meaning another way,
/// and a vendor name cites the source it was taken from. A name of ours that
/// states position or a writer's action instead of meaning is opaque.
pub fn validate_naming(
    entity: &str,
    annotation: Option<&ReviewAnnotation>,
    opaque_name: &str,
) -> Result<(), String> {
    let leaf = entity.rsplit('.').next().unwrap_or(entity);
    if let Some(word) = UNESTABLISHED_WORDS
        .iter()
        .find(|word| leaf.contains(**word))
    {
        return Err(format!(
            "register entity {entity:?} names unknown meaning with {word:?}; end it in {OPAQUE_SUFFIX:?} and review it as opaque"
        ));
    }
    let positional = opaque_name;
    let opaque_name = leaf.ends_with(OPAQUE_SUFFIX);
    if !opaque_name && leaf.contains(OPAQUE_SUFFIX.trim_start_matches('_')) {
        return Err(format!(
            "register entity {entity:?} spells opaque inside its name; end it in {OPAQUE_SUFFIX:?}"
        ));
    }
    let Some(naming) = annotation.and_then(|annotation| annotation.naming) else {
        return Err(format!(
            "register entity {entity:?} has no reviewed naming (vendor, descriptive or opaque)"
        ));
    };
    if naming == NameOrigin::Descriptive
        && let Some(reason) = positional_reason(leaf)
    {
        return Err(format!(
            "register entity {entity:?} names {reason} instead of a meaning; name it by position with {OPAQUE_SUFFIX:?} and review it as opaque"
        ));
    }
    match Some(naming) {
        Some(NameOrigin::Opaque) if !opaque_name => Err(format!(
            "register entity {entity:?} is reviewed as opaque but its name does not end in {OPAQUE_SUFFIX:?}"
        )),
        Some(NameOrigin::Opaque) if leaf != positional => Err(format!(
            "register entity {entity:?} is opaque but not named by its position; name it {positional:?}"
        )),
        Some(NameOrigin::Vendor | NameOrigin::Descriptive) | None if opaque_name => Err(format!(
            "register entity {entity:?} ends in {OPAQUE_SUFFIX:?} but is not reviewed with naming = \"opaque\""
        )),
        Some(NameOrigin::Vendor)
            if annotation.is_none_or(|annotation| annotation.sources.is_empty()) =>
        {
            Err(format!(
                "register entity {entity:?} claims a vendor name without citing its source"
            ))
        }
        _ => Ok(()),
    }
}

/// Whether the review asserts a fact: cited, complete and no hint.
pub fn review_annotation_is_assertion(annotation: &ReviewAnnotation) -> bool {
    !annotation.sources.is_empty()
        && annotation
            .provenance
            .is_some_and(|provenance| provenance != FactProvenance::Hint)
        && annotation.accuracy.is_some()
        && annotation.completeness.is_some()
}
