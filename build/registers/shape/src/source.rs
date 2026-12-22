//! A source a model's fact cites: its ID and what it is.

use std::{collections::BTreeSet, path::Path};

use oer_tools_os_durable::FileSystem;
use serde::{Deserialize, Serialize};

use crate::Error;

/// One source: an ID the model's entries cite and its description.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub description: String,
    /// What kind of observation the source is, when it is one awaiting a
    /// typed record: a hardware observation stays unattested until an
    /// attestation bound to its run replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SourceKind>,
}

/// The kinds of sources that carry a typed marker.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    /// A hardware observation described in prose, not yet attested by a
    /// run record.
    UnattestedHilObservation,
}

/// Refuse an ID that is empty or holds other than letters, digits, `_`
/// and `-`; `kind` names what the ID is of.
///
/// # Errors
///
/// The ID, named.
pub fn validate_id(value: &str, kind: &str) -> Result<(), String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte == b'_' || byte == b'-' || byte.is_ascii_alphanumeric())
    {
        return Err(format!("invalid {kind} id {value:?}"));
    }
    Ok(())
}

/// A device's sources: the `[[sources]]` of its one file.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Sources {
    pub sources: Vec<Source>,
}

impl Sources {
    /// The sources at `path` in `fs`: each ID valid, described and once.
    ///
    /// # Errors
    ///
    /// The file does not read or parse, or a source is refused.
    pub fn load(fs: &dyn FileSystem, path: &Path) -> Result<Self, Error> {
        let entity = path.display().to_string();
        let text = crate::read_text(fs, path).map_err(|error| Error::new(&entity, error))?;
        let sources: Self = toml_edit::de::from_str(&text)
            .map_err(|error| Error::new(&entity, error.to_string()))?;
        let mut ids = BTreeSet::new();
        for source in &sources.sources {
            validate_id(&source.id, "source").map_err(|reason| Error::new(&entity, reason))?;
            if source.description.trim().is_empty() {
                return Err(Error::new(&source.id, "the source has no description"));
            }
            if !ids.insert(source.id.as_str()) {
                return Err(Error::new(&source.id, "the source is named twice"));
            }
        }
        Ok(sources)
    }

    /// Whether `id` is one of the sources.
    pub fn contains(&self, id: &str) -> bool {
        self.sources.iter().any(|source| source.id == id)
    }
}
