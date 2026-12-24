//! Comparison of two revisions of a vendor archive, function by function and data
//! object by data object.
//!
//! The functions of the two revisions are paired by the correspondence of
//! `oer-analysis-function-identity` over symbol names, and every pair
//! is classified by its relocation-normalized code fingerprint: unchanged
//! under its name, renamed (the same code under another name, as obfuscated
//! releases do), changed under its name, or renamed and changed. A function
//! no pair holds is removed or added when the other revision has no
//! candidate for it, and ambiguous, with its candidates, when it has: apart
//! from the similarity prefilter's cut, a tie is never settled by choice.
//! The correspondence answers every function of each revision, and a
//! candidate is a function of the other revision: an entry exists for every
//! function by the correspondence's type.
//!
//! A table that a function reads is in no function's fingerprint, so the data objects
//! are compared for themselves ([`compare_objects`]): by member and name, and one whose
//! name is gone by its contents.
use crate::Result;
use oer_analysis_function_identity::correspond::{
    Answer, Correspondence, Member, Names, Outcome, Paired, Policy, correlate,
};
use oer_analysis_function_identity::fingerprint::{Function, Object, functions, objects};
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

/// What became of a data object.
#[derive(Debug, PartialEq)]
pub enum ObjectStatus {
    Unchanged,
    /// The same contents; only the names it points to differ.
    ReferencesRenamed,
    /// The same contents under another name.
    Renamed {
        new: String,
    },
    /// Other contents under its name, with its sizes in bytes.
    Changed {
        old: u32,
        new: u32,
    },
    Removed,
    Added,
}

#[derive(Debug, PartialEq)]
pub struct ObjectEntry {
    pub name: String,
    pub member: String,
    pub status: ObjectStatus,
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

/// Whether the compiler numbered `name`, as `CSWTCH.96` or a function's `__func__.3`:
/// the number moves with whatever the compiler numbered before it.
fn numbered(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, number)| {
        !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
    })
}

/// The matching of two revisions' objects as it is made.
struct Matching<'o> {
    /// Each object of the old revision, and the one it became.
    old: Vec<(&'o Object, Option<&'o Object>)>,
    /// The new revision's that no old one became, by member and name.
    free: BTreeMap<(&'o str, &'o str), Vec<&'o Object>>,
}

impl<'o> Matching<'o> {
    /// Give each unmatched old object that `of` admits the first free one of its member
    /// that `suits` it.
    fn claim(&mut self, of: fn(&Object) -> bool, suits: fn(&Object, &Object) -> bool) {
        for (old, new) in &mut self.old {
            if new.is_some() || !of(old) {
                continue;
            }
            *new = self
                .free
                .iter_mut()
                .filter(|((member, _), _)| *member == old.member)
                .find_map(|(_, objects)| {
                    let at = objects.iter().position(|other| suits(old, other))?;
                    Some(objects.remove(at))
                });
        }
    }
}

/// Classify every data object of `old` against `new`, then list every object of `new`
/// that none of `old` became. An object is its member's and its name's, but for a name
/// the compiler numbered, which is told by its contents first. What is left on both
/// sides is matched by its contents within the member: objects of equal contents are
/// alike, whichever of them is taken.
pub fn compare_objects(old: &[Object], new: &[Object]) -> Vec<ObjectEntry> {
    let mut matching = Matching {
        old: old.iter().map(|object| (object, None)).collect(),
        free: BTreeMap::new(),
    };
    for object in new {
        let key = (object.member.as_str(), object.name.as_str());
        matching.free.entry(key).or_default().push(object);
    }
    matching.claim(
        |_| true,
        |old, new| old.name == new.name && old.content == new.content,
    );
    matching.claim(
        |old| numbered(&old.name),
        |old, new| old.content == new.content,
    );
    matching.claim(|_| true, |old, new| old.name == new.name);
    matching.claim(|_| true, |old, new| old.content == new.content);
    let entry = |object: &Object, status| ObjectEntry {
        name: object.name.clone(),
        member: object.member.clone(),
        status,
    };
    let olds = matching.old.iter().map(|(old, new)| {
        let status = match new {
            None => ObjectStatus::Removed,
            Some(new) if old.content != new.content => ObjectStatus::Changed {
                old: old.size.get(),
                new: new.size.get(),
            },
            Some(new) if old.name != new.name => ObjectStatus::Renamed {
                new: new.name.clone(),
            },
            Some(new) if old.named != new.named => ObjectStatus::ReferencesRenamed,
            Some(_) => ObjectStatus::Unchanged,
        };
        entry(old, status)
    });
    let news = matching
        .free
        .values()
        .flatten()
        .map(|object| entry(object, ObjectStatus::Added));
    olds.chain(news).collect()
}

/// One line for each data object, unchanged ones only with `all`.
fn render_objects(entries: &[ObjectEntry], all: bool) -> String {
    let line = |entry: &ObjectEntry| {
        let status = match &entry.status {
            ObjectStatus::Unchanged if !all => return None,
            ObjectStatus::Unchanged => "unchanged".to_owned(),
            ObjectStatus::ReferencesRenamed => "references-renamed".to_owned(),
            ObjectStatus::Renamed { new } => format!("renamed\t{new}"),
            ObjectStatus::Changed { old, new } => format!("changed\tsize {old:#x} -> {new:#x}"),
            ObjectStatus::Removed => "removed".to_owned(),
            ObjectStatus::Added => "added".to_owned(),
        };
        Some(format!(
            "{}\t{}\tobject\t{status}\n",
            entry.member, entry.name
        ))
    };
    entries.iter().filter_map(line).collect()
}

/// The number of data objects of each status that occurs, in the order of the statuses'
/// names.
fn summary_of_objects(entries: &[ObjectEntry]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in entries {
        let name = match entry.status {
            ObjectStatus::Unchanged => "unchanged",
            ObjectStatus::ReferencesRenamed => "references-renamed",
            ObjectStatus::Renamed { .. } => "renamed",
            ObjectStatus::Changed { .. } => "changed",
            ObjectStatus::Removed => "removed",
            ObjectStatus::Added => "added",
        };
        let count = counts.entry(name).or_default();
        *count = count.saturating_add(1);
    }
    counts
        .iter()
        .map(|(name, count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(" ")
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
/// line and one line for each function, then the same of the data objects.
pub fn report(id: &str, old: &[u8], new: &[u8], all: bool) -> Result<String> {
    let of_old = |e: oer_analysis_elf::Error| format!("{id}: the old revision: {e}");
    let of_new = |e: oer_analysis_elf::Error| format!("{id}: {e}");
    let entries = compare(
        &functions(old).map_err(of_old)?,
        &functions(new).map_err(of_new)?,
    );
    let data = compare_objects(
        &objects(old).map_err(of_old)?,
        &objects(new).map_err(of_new)?,
    );
    Ok(format!(
        "# {id}: {}\n{}# {id}: objects: {}\n{}",
        summary(&entries),
        render(&entries, all),
        summary_of_objects(&data),
        render_objects(&data, all)
    ))
}

/// The report of one pinned artifact against its namesake in a baseline:
/// nothing for an artifact that is neither an archive nor an ELF, and its
/// own line for one the baseline lacks.
pub fn against_baseline(id: &str, new: &[u8], old: Option<&[u8]>, all: bool) -> Result<String> {
    if !oer_analysis_elf::is_binary(new) {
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
            for artifact in oer_build_pins_artifacts::artifacts::pinned(root, chip)? {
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
