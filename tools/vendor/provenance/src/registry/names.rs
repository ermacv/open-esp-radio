//! The files that a text names, by which a bare function name in it is read.
//!
//! A record of evidence says where it was read: by the SHA-256 of an artifact, by the
//! artifact's file (`libpp.a`) or by its id. A function that several pinned artifacts
//! define is then the one of the file its own text names.
use crate::Result;
use oer_analysis_function_identity::fingerprint::Function;
use oer_build_pins_artifacts::artifacts::project::Project;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How a text may name each pinned artifact.
#[derive(Clone, Debug, Default)]
pub(super) struct Names {
    /// An artifact's id and its file's name, in lower case.
    words: BTreeMap<String, String>,
    /// Every SHA-256 that a pin of an artifact has or had.
    hashes: BTreeMap<String, String>,
    /// The artifacts that each record of evidence names, by the record's id.
    records: BTreeMap<String, BTreeSet<String>>,
}

/// The digits of a SHA-256.
const DIGITS: usize = 64;

impl Names {
    /// The names of the artifacts, each its id and its file's name.
    pub(super) fn of<'a>(artifacts: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut names = Self::default();
        for (id, file) in artifacts {
            for word in [id, file] {
                names.words.insert(word.to_ascii_lowercase(), id.to_owned());
            }
        }
        names
    }

    /// Take the hashes that `manifest`, a text of the pins' file, gives its artifacts. A
    /// hash that is known keeps its artifact: the newest text is taken first, for an
    /// older one may have held the same file under another id.
    ///
    /// # Errors
    /// A text that is no manifest.
    pub(super) fn learn(&mut self, manifest: &str) -> Result<()> {
        for (id, hash) in oer_build_pins_artifacts::artifacts::hashes(manifest)? {
            self.hashes.entry(hash).or_insert(id);
        }
        Ok(())
    }

    /// Take the record of evidence `id`, whose words are `text`.
    pub(super) fn record(&mut self, id: &str, text: &str) {
        let files = self.named(text);
        self.records.insert(id.to_owned(), files);
    }

    /// The artifact that `word` is the id or the file of.
    pub(super) fn artifact(&self, word: &str) -> Option<&str> {
        self.words
            .get(&word.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The artifacts among which the bare names of `text` are read: those it names, or,
    /// where it names none, those of the records that it cites by their ids or that
    /// stand beside it.
    pub(super) fn files(&self, text: &str, beside: &[String]) -> BTreeSet<String> {
        let named = self.named(text);
        if !named.is_empty() {
            return named;
        }
        let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
        text.split(|c| !part(c))
            .chain(beside.iter().map(String::as_str))
            .filter_map(|id| self.records.get(id))
            .flatten()
            .cloned()
            .collect()
    }

    /// The artifacts that `text` names, by an id, a file or a hash.
    pub(super) fn named(&self, text: &str) -> BTreeSet<String> {
        let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        text.split(|c| !part(c))
            .map(|word| word.trim_matches('.'))
            .filter_map(|word| {
                self.words
                    .get(&word.to_ascii_lowercase())
                    .or_else(|| self.hashes.get(word))
            })
            .cloned()
            .collect()
    }

    /// The `<hash>::function` forms of `text`, and the text without them: each the
    /// artifact that a pin gave this hash, or none, with the hash, and the function.
    pub(super) fn hashed<'t>(&self, text: &'t str) -> (String, Vec<Hashed<'t>>) {
        let name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut bare = String::with_capacity(text.len());
        let mut found = vec![];
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("::") {
            let hash = before
                .rsplit_once(|c: char| !c.is_ascii_alphanumeric())
                .map_or(before, |(_, word)| word);
            let symbol = after
                .split_once(|c: char| !name(c))
                .map_or(after, |(symbol, _)| symbol);
            let is_hash = hash.len() == DIGITS && hash.bytes().all(|b| b.is_ascii_hexdigit());
            bare.push_str(before);
            if is_hash && !symbol.is_empty() {
                found.push(Hashed {
                    artifact: self.hashes.get(hash).cloned(),
                    hash,
                    symbol,
                });
                bare.push(' ');
                rest = after.strip_prefix(symbol).unwrap_or(after);
            } else {
                bare.push_str("::");
                rest = after;
            }
        }
        bare.push_str(rest);
        (bare, found)
    }
}

/// A function cited by its file's hash.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Hashed<'t> {
    /// The artifact that had the hash; none if no pin ever had it.
    pub(super) artifact: Option<String>,
    pub(super) hash: &'t str,
    pub(super) symbol: &'t str,
}

/// Every text that the pins' file of `chip` had in the history of the checkout at `root`,
/// the newest first; none outside a checkout. A checkout without its whole history knows
/// fewer hashes, and the check then refuses citations of the others: it is run in a whole
/// one.
pub(super) fn history(
    parent: oer_host_os_process::Parent,
    root: &Path,
    chip: &str,
) -> Result<Vec<String>> {
    if !root.join(".git").exists() {
        return Ok(vec![]);
    }
    let git = |arguments: &[&str]| -> Result<String> {
        let output = oer_build_repository_checkout::git::output(parent, root, arguments)
            .map_err(|error| format!("the history of the pins: {error}"))?;
        Ok(String::from_utf8(output)?)
    };
    let file = Project::new(root, chip)?.artifacts();
    // Each commit's hash, then the file's name in it: the file was moved.
    let log = git(&[
        "log",
        "--follow",
        "--format=@%H",
        "--name-only",
        "--",
        &file,
    ])?;
    let mut texts = vec![];
    let mut commit = None;
    for line in log.lines().filter(|line| !line.is_empty()) {
        match line.strip_prefix('@') {
            Some(hash) => commit = Some(hash),
            None => {
                if let Some(commit) = commit.take() {
                    texts.push(git(&["show", &format!("{commit}:{line}")])?);
                }
            }
        }
    }
    Ok(texts)
}

/// The function names of `functions` that one member alone defines, each with it.
pub(super) fn once(functions: &[Function]) -> BTreeMap<&str, &str> {
    let mut members: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for function in functions {
        members
            .entry(&function.name)
            .or_default()
            .insert(&function.member);
    }
    members
        .into_iter()
        .filter_map(|(name, members)| match members.first() {
            Some(member) if members.len() == 1 => Some((name, *member)),
            _ => None,
        })
        .collect()
}
