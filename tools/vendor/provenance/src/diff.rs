//! Function-level comparison of two revisions of a vendor archive.
//!
//! The functions of the two revisions are paired by the correspondence of
//! `oer-tools-analysis-function-identity` over symbol names, and every pair
//! is classified by its relocation-normalized code fingerprint: unchanged
//! under its name, renamed (the same code under another name, as obfuscated
//! releases do), changed under its name, or renamed and changed. A function
//! no pair holds is removed or added when the other revision has no
//! candidate for it, and ambiguous, with its candidates, when it has: apart
//! from the similarity prefilter's cut, a tie is never settled by choice. A
//! correspondence that neither pairs nor lists a function, or names a
//! candidate the other revision lacks, is an [`Integrity`] error.
use crate::Result;
use oer_tools_analysis_function_identity::correspond::{
    Correspondence, Names, Pair, Policy, Unpaired, correlate,
};
use oer_tools_analysis_function_identity::fingerprint::{Function, functions};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Status {
    Unchanged,
    /// Same code; only external target names differ.
    ReferencesRenamed,
    Renamed {
        new: String,
    },
    Changed {
        similarity: f64,
    },
    /// Paired with a function of another name and other code.
    RenamedChanged {
        new: String,
        similarity: f64,
    },
    /// No counterpart and no candidate in the new revision.
    Removed,
    /// No counterpart, and the candidates of the new revision none of which
    /// could be chosen.
    Ambiguous {
        candidates: Vec<Candidate>,
    },
    /// A new function with no counterpart and no candidate.
    Added,
    /// A new function with no counterpart, and its candidates of the old
    /// revision.
    AddedAmbiguous {
        candidates: Vec<Candidate>,
    },
}

/// A revision of the comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Revision {
    Old,
    New,
}

/// A correspondence that does not account for the revisions it was given:
/// a breach of its contract, which no input causes.
#[derive(Debug, Eq, PartialEq)]
pub enum Integrity {
    /// A function no pair holds that the correspondence does not list as
    /// unpaired either.
    Unaccounted { revision: Revision, place: usize },
    /// A candidate of an unpaired function of `revision` at a place the
    /// other revision does not have.
    CandidateOutside { revision: Revision, place: usize },
}

impl std::fmt::Display for Integrity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let side = |revision: &Revision| match revision {
            Revision::Old => "old",
            Revision::New => "new",
        };
        match self {
            Self::Unaccounted { revision, place } => write!(
                f,
                "the correspondence neither pairs nor lists the {} function at place {place}",
                side(revision)
            ),
            Self::CandidateOutside { revision, place } => write!(
                f,
                "the correspondence names a candidate at place {place} for a {} function, \
                 outside the other revision",
                side(revision)
            ),
        }
    }
}

impl std::error::Error for Integrity {}

/// A function of the other revision by its member and name.
#[derive(Debug, PartialEq)]
pub struct Candidate {
    pub member: String,
    pub name: String,
}

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub member: String,
    pub status: Status,
}

/// Similarity in parts per million as a fraction.
fn fraction(ppm: u32) -> f64 {
    f64::from(ppm) / 1e6
}

/// The status of an old function paired with `new`.
fn paired(old: &Function, new: &Function, pair: &Pair) -> Status {
    let renamed = old.name != new.name;
    match (pair.identical, renamed) {
        (true, false) if old.named == new.named => Status::Unchanged,
        (true, false) => Status::ReferencesRenamed,
        (true, true) => Status::Renamed {
            new: new.name.clone(),
        },
        (false, false) => Status::Changed {
            similarity: fraction(pair.similarity_ppm),
        },
        (false, true) => Status::RenamedChanged {
            new: new.name.clone(),
            similarity: fraction(pair.similarity_ppm),
        },
    }
}

/// The candidates of an unpaired function of `revision` among `others`,
/// by their places.
fn candidates(
    revision: Revision,
    others: &[Function],
    places: &[usize],
) -> std::result::Result<Vec<Candidate>, Integrity> {
    places
        .iter()
        .map(|place| {
            let function = others.get(*place).ok_or(Integrity::CandidateOutside {
                revision,
                place: *place,
            })?;
            Ok(Candidate {
                member: function.member.clone(),
                name: function.name.clone(),
            })
        })
        .collect()
}

/// Every unpaired function of one side by its place.
fn by_place(unpaired: &[Unpaired]) -> BTreeMap<usize, &[usize]> {
    unpaired
        .iter()
        .map(|function| (function.place, function.candidates.as_slice()))
        .collect()
}

/// Classify every function of `old` against `new`, then list every function
/// of `new` no pair holds.
pub fn compare(old: &[Function], new: &[Function]) -> std::result::Result<Vec<Entry>, Integrity> {
    // Archive revisions keep their symbol names: no demangled step, and no
    // budget but the caller's patience.
    let Ok(correspondence) =
        correlate::<Infallible>(old, new, Names::Symbols, Policy::default(), &mut |_| Ok(()));
    entries(old, new, &correspondence)
}

/// The entries `correspondence` gives of `old` and `new`: every function of
/// `old` classified, then every function of `new` no pair holds.
fn entries(
    old: &[Function],
    new: &[Function],
    Correspondence { pairs, left, right }: &Correspondence,
) -> std::result::Result<Vec<Entry>, Integrity> {
    let by_right: BTreeMap<usize, &Pair> = pairs.iter().map(|pair| (pair.right, pair)).collect();
    // Every paired old function's counterpart, found from the new side.
    let counterpart: BTreeMap<usize, (&Function, &Pair)> = new
        .iter()
        .enumerate()
        .filter_map(|(place, function)| {
            let pair = by_right.get(&place)?;
            Some((pair.left, (function, *pair)))
        })
        .collect();
    let (old_unpaired, new_unpaired) = (by_place(left), by_place(right));
    let entry = |function: &Function, status| Entry {
        name: function.name.clone(),
        member: function.member.clone(),
        status,
    };
    let mut entries = Vec::new();
    for (place, function) in old.iter().enumerate() {
        let status = match (counterpart.get(&place), old_unpaired.get(&place)) {
            (Some((new_function, pair)), _) => paired(function, new_function, pair),
            (None, Some([])) => Status::Removed,
            (None, Some(places)) => Status::Ambiguous {
                candidates: candidates(Revision::Old, new, places)?,
            },
            (None, None) => {
                return Err(Integrity::Unaccounted {
                    revision: Revision::Old,
                    place,
                });
            }
        };
        entries.push(entry(function, status));
    }
    for (place, function) in new.iter().enumerate() {
        let status = match (by_right.contains_key(&place), new_unpaired.get(&place)) {
            (true, _) => continue,
            (false, Some([])) => Status::Added,
            (false, Some(places)) => Status::AddedAmbiguous {
                candidates: candidates(Revision::New, old, places)?,
            },
            (false, None) => {
                return Err(Integrity::Unaccounted {
                    revision: Revision::New,
                    place,
                });
            }
        };
        entries.push(entry(function, status));
    }
    Ok(entries)
}

/// The candidates as `member::name` words.
fn listed(candidates: &[Candidate]) -> String {
    candidates
        .iter()
        .map(|candidate| format!("{}::{}", candidate.member, candidate.name))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One line for each entry, unchanged ones only with `all`.
fn render(entries: &[Entry], all: bool) -> String {
    let line = |entry: &Entry| {
        let line = match &entry.status {
            Status::Unchanged if !all => return None,
            Status::Unchanged => "unchanged".to_owned(),
            Status::ReferencesRenamed => "references-renamed".to_owned(),
            Status::Renamed { new } => format!("renamed\t{new}"),
            Status::Changed { similarity } => format!("changed\tsimilarity {similarity:.2}"),
            Status::RenamedChanged { new, similarity } => {
                format!("renamed-changed\t{new}\tsimilarity {similarity:.2}")
            }
            Status::Removed => "removed".to_owned(),
            Status::Ambiguous { candidates } => {
                format!("ambiguous\tcandidates {}", listed(candidates))
            }
            Status::Added => "added".to_owned(),
            Status::AddedAmbiguous { candidates } => {
                format!("added-ambiguous\tcandidates {}", listed(candidates))
            }
        };
        Some(format!("{}\t{}\t{line}\n", entry.member, entry.name))
    };
    entries.iter().filter_map(line).collect()
}

/// The number of entries of each status that occurs, in the order of the
/// statuses' names.
fn summary(entries: &[Entry]) -> String {
    let name = |status: &Status| match status {
        Status::Unchanged => "unchanged",
        Status::ReferencesRenamed => "references-renamed",
        Status::Renamed { .. } => "renamed",
        Status::Changed { .. } => "changed",
        Status::RenamedChanged { .. } => "renamed-changed",
        Status::Removed => "removed",
        Status::Ambiguous { .. } => "ambiguous",
        Status::Added => "added",
        Status::AddedAmbiguous { .. } => "added-ambiguous",
    };
    let names: BTreeSet<&str> = entries.iter().map(|entry| name(&entry.status)).collect();
    names
        .iter()
        .map(|kind| {
            let count = entries
                .iter()
                .filter(|entry| name(&entry.status) == *kind)
                .count();
            format!("{kind}={count}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The report of the archives or ELFs `old` and `new`, under `id`: a summary
/// line and one line for each entry.
pub fn report(id: &str, old: &[u8], new: &[u8], all: bool) -> Result<String> {
    let old = functions(old).map_err(|e| format!("{id}: the old revision: {e}"))?;
    let new = functions(new).map_err(|e| format!("{id}: {e}"))?;
    let entries = compare(&old, &new).map_err(|e| format!("{id}: {e}"))?;
    Ok(format!(
        "# {id}: {}\n{}",
        summary(&entries),
        render(&entries, all)
    ))
}

/// The report of one pinned artifact against its namesake in a baseline:
/// nothing for an artifact that is neither an archive nor an ELF, and its
/// own line for one the baseline lacks.
pub fn against_baseline(id: &str, new: &[u8], old: Option<&[u8]>, all: bool) -> Result<String> {
    if !oer_tools_analysis_elf::is_binary(new) {
        return Ok(String::new());
    }
    match old {
        Some(old) => report(id, old, new, all),
        None => Ok(format!("# {id}: absent from the baseline\n")),
    }
}

/// Compare `old` with `new`, or every pinned artifact of `chip` with its
/// namesake in `baseline`. An artifact or a namesake that cannot be read is
/// refused, naming it.
pub fn run(
    root: &Path,
    chip: &str,
    old: Option<PathBuf>,
    new: Option<PathBuf>,
    baseline: Option<PathBuf>,
    all: bool,
) -> Result<()> {
    match (old, new, baseline) {
        (Some(old), Some(new), None) => {
            let id = new.display().to_string();
            print!("{}", report(&id, &bytes(&old)?, &bytes(&new)?, all)?);
        }
        (None, None, Some(baseline)) => {
            for artifact in oer_tools_pins_artifacts::artifacts::pinned(root, chip)? {
                if artifact.firmware {
                    continue;
                }
                let name = artifact
                    .path
                    .file_name()
                    .ok_or_else(|| format!("{}: no file name", artifact.path.display()))?;
                let new = bytes(&artifact.path)?;
                let namesake = baseline.join(name);
                let old = match std::fs::read(&namesake) {
                    Ok(old) => Some(old),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => return Err(format!("{}: {e}", namesake.display()).into()),
                };
                print!(
                    "{}",
                    against_baseline(&artifact.id, &new, old.as_deref(), all)?
                );
            }
        }
        _ => return Err("pass --old and --new, or --baseline".into()),
    }
    Ok(())
}

/// The bytes of the file at `path`, or an error naming it.
fn bytes(path: &Path) -> Result<Vec<u8>> {
    Ok(std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
}

/// Every function of the archive or ELF at `path`, fingerprinted.
pub fn read(path: &Path) -> Result<Vec<Function>> {
    Ok(functions(&bytes(path)?)?)
}

#[cfg(test)]
mod tests;
