//! Function-level comparison of two revisions of a vendor archive.
//!
//! The functions of the two revisions are paired by the correspondence of
//! `oer-tools-analysis-function-identity` over symbol names, and every pair
//! is classified by its relocation-normalized code fingerprint: unchanged
//! under its name, renamed (the same code under another name, as obfuscated
//! releases do), changed under its name, or renamed and changed. A function
//! no pair holds is removed or added when the other revision has no
//! candidate for it, and ambiguous, with its candidates, when it has: apart
//! from the similarity prefilter's cut, a tie is never settled by choice.
//! The correspondence answers every function of each revision, and a
//! candidate is a function of the other revision: an entry exists for every
//! function by the correspondence's type.
use crate::Result;
use oer_tools_analysis_function_identity::correspond::{
    Answer, Correspondence, Member, Names, Outcome, Paired, Policy, correlate,
};
use oer_tools_analysis_function_identity::fingerprint::{Function, functions};
use std::collections::BTreeSet;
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
fn paired(old: &Function, new: &Function, pair: &Paired<'_, Function>) -> Status {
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

/// The candidates of an unpaired function.
fn candidates(candidates: &[Member<'_, Function>]) -> Vec<Candidate> {
    candidates
        .iter()
        .map(|candidate| Candidate {
            member: candidate.function().member.clone(),
            name: candidate.function().name.clone(),
        })
        .collect()
}

/// Classify every function of `old` against `new`, then list every function
/// of `new` no pair holds.
pub fn compare(old: &[Function], new: &[Function]) -> Vec<Entry> {
    // Archive revisions keep their symbol names: no demangled step, and no
    // budget but the caller's patience.
    let Ok(correspondence) =
        correlate::<Infallible, _>(old, new, Names::Symbols, Policy::default(), &mut |_| Ok(()));
    entries(&correspondence)
}

/// The entries `correspondence` gives: every function of the old revision
/// classified, then every function of the new one no pair holds.
fn entries(correspondence: &Correspondence<'_, Function>) -> Vec<Entry> {
    let entry = |answer: &Answer<'_, Function>, status| Entry {
        name: answer.function.function().name.clone(),
        member: answer.function.function().member.clone(),
        status,
    };
    let olds = correspondence.left().iter().map(|answer| {
        let status = match &answer.outcome {
            Outcome::Paired(pair) => paired(
                answer.function.function(),
                pair.counterpart.function(),
                pair,
            ),
            Outcome::Unpaired { candidates: found } if found.is_empty() => Status::Removed,
            Outcome::Unpaired { candidates: found } => Status::Ambiguous {
                candidates: candidates(found),
            },
        };
        entry(answer, status)
    });
    let news = correspondence.right().iter().filter_map(|answer| {
        let status = match &answer.outcome {
            Outcome::Paired(_) => return None,
            Outcome::Unpaired { candidates: found } if found.is_empty() => Status::Added,
            Outcome::Unpaired { candidates: found } => Status::AddedAmbiguous {
                candidates: candidates(found),
            },
        };
        Some(entry(answer, status))
    });
    olds.chain(news).collect()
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
    let entries = compare(&old, &new);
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
