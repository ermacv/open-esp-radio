//! Provenance of recovered vendor facts: the code fingerprint of every vendor
//! function production and the register model cite.
//!
//! Production records recovered facts in `SOURCE:` comment blocks, and the
//! register model in its evidence source and register/field descriptions. Every
//! identifier in those texts that names a function of a pinned vendor
//! artifact is a reference. The chip's registry records, for each referenced
//! function, the code fingerprint of the revision its facts were reviewed
//! against; and for each referenced data object the fingerprint of its contents. `cargo vendor-check check provenance` fails when a referenced function
//! changed, disappeared or is not registered, so a pin update cannot leave a
//! recovered fact silently describing older code. After reviewing a changed
//! function, `cargo vendor-check provenance --accept NAME` records its pinned
//! fingerprint; the registry diff is the review record. `NAME` is a symbol,
//! or the `artifact[member]::symbol` form the check prints, which narrows it
//! to that member; a name neither registered nor pinned is an error.
//!
//! A citation in the `artifact[member]::symbol` form
//! (`libpp[pm.o]::pm_parse_beacon`, `rom[]::pm_tbtt_process`) cites only that
//! copy, so a fact reviewed against one copy does not claim the others;
//! naming a copy no pinned artifact defines is an error. So does
//! `<SHA-256>::symbol`, by the hash a pin of the artifact has or had. A bare name cites
//! the function's one pinned copy. Of a function several pinned artifacts
//! define (the ROM's copy and a library's, which may handle the same
//! register bits differently) it cites the copy of the one file that its own text
//! names ([`names`]), or, where it names none, the records of evidence that it cites by
//! their ids or that stand beside it; where they name two of the copies' files or none
//! it is an error. Accepting a copy no citation names any longer removes its
//! registration.
use crate::Result;
use names::Names;
use oer_analysis_function_identity::fingerprint::{Function, Object};
use oer_build_pins_artifacts::artifacts::project::{self, Project};
use oer_build_pins_artifacts::provenance::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Tracked registry of `chip`, relative to the repository root.
fn registry_path(root: &Path, chip: &str) -> Result<String> {
    Ok(Project::new(root, chip)?.provenance_registry())
}

/// Sources scanned for `SOURCE:` blocks: Rust files, with `#` comments TOML
/// files, and Markdown, such as
/// the recovered facts of each chip's `notes/`.
const PRODUCTION: [&str; 5] = ["portable", "ip", "protocols", "soc", "oer"];

/// Whether `file` is generated data, which holds no recovered fact of its
/// own: the fact files below `soc/<vendor>/<soc>/vendor/facts/`.
fn generated(file: &str) -> bool {
    let mut parts = file.split('/');
    parts.next() == Some("soc")
        && parts.next().is_some()
        && parts.next().is_some()
        && parts.next() == Some("vendor")
        && parts.next() == Some("facts")
}
/// One-letter extensions of the file names a citation names: an object
/// file, a C source or a header.
const FILE_EXTENSIONS: [char; 3] = ['o', 'c', 'h'];
/// Shortest identifier taken as a reference; shorter words are prose.
const MINIMUM_NAME: usize = 4;

/// Code-shaped identifiers of `text`. A word directly followed by `.o`,
/// `.c` or `.h` is a file name, such as the archive member `phy_init.o` or
/// the source `phy_init.c:399`, not a function.
fn identifiers(text: &str, out: &mut BTreeSet<String>) {
    let named = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut word = String::new();
    let characters: Vec<char> = text.chars().chain([' ']).collect();
    let mut rest = characters.as_slice();
    while let Some((&c, after)) = rest.split_first() {
        rest = after;
        if named(c) {
            word.push(c);
        } else {
            // A point, an extension and no more of a name after it.
            let member = c == '.'
                && match after {
                    [extension, following @ ..] => {
                        FILE_EXTENSIONS.contains(extension)
                            && !following.first().is_some_and(|c| named(*c))
                    }
                    [] => false,
                };
            if word.len() >= MINIMUM_NAME
                && !member
                && !word.starts_with(|c: char| c.is_ascii_digit())
                && is_code_name(&word)
            {
                out.insert(std::mem::take(&mut word));
            }
            word.clear();
        }
    }
}

/// The symbol at the start of `text`: an identifier, with the number the compiler gave
/// a static object after its point (`CSWTCH.31`).
fn symbol_of(text: &str) -> &str {
    let end =
        |text: &str, part: fn(char) -> bool| text.find(|c: char| !part(c)).unwrap_or(text.len());
    let name = end(text, |c| c.is_ascii_alphanumeric() || c == '_');
    let number = text
        .get(name..)
        .and_then(|rest| rest.strip_prefix('.'))
        .map_or(0, |rest| end(rest, |c| c.is_ascii_digit()));
    let length = if number == 0 {
        name
    } else {
        name.saturating_add(1).saturating_add(number)
    };
    text.get(..length).unwrap_or(text)
}

/// The `artifact[member]::symbol` forms of `text`, and the text without
/// them. Only a form whose `artifact` is a pinned artifact, by its id or its file, is a
/// qualified citation; the survey cites any other's symbol bare.
fn qualified_citations(text: &str) -> (String, Vec<(String, String, String)>) {
    const MARK: &str = "]::";
    let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let artifact_name = |c: char| identifier(c) || c == '-' || c == '.';
    let mut bare = String::with_capacity(text.len());
    let mut copies = vec![];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(MARK) {
        // The artifact is what names one directly before the member's
        // bracket, and the symbol what names one directly after the mark.
        let form = before.rsplit_once('[').and_then(|(head, member)| {
            let artifact = head
                .rsplit_once(|c: char| !artifact_name(c))
                .map_or(head, |(_, artifact)| artifact);
            let symbol = symbol_of(after);
            (!artifact.is_empty() && !symbol.is_empty() && !member.contains(char::is_whitespace))
                .then(|| {
                    (
                        head.trim_end_matches(artifact_name),
                        (artifact.to_owned(), member.to_owned(), symbol.to_owned()),
                        after.strip_prefix(symbol).unwrap_or(after),
                    )
                })
        });
        match form {
            Some((kept, copy, following)) => {
                bare.push_str(kept);
                bare.push(' ');
                copies.push(copy);
                rest = following;
            }
            None => {
                bare.push_str(before);
                bare.push_str(MARK);
                rest = after;
            }
        }
    }
    bare.push_str(rest);
    (bare, copies)
}

/// Whether `word` has the shape of a code identifier rather than prose: an
/// underscore, a digit, or an uppercase letter after the first. A plain
/// lowercase word such as `main` or `abort` is prose even when a vendor
/// symbol shares its name.
fn is_code_name(word: &str) -> bool {
    word.contains('_')
        || word.chars().any(|c| c.is_ascii_digit())
        || word.chars().skip(1).any(|c| c.is_ascii_uppercase())
}

/// The chips that have facts here, which a citation may name: of one without a vendor
/// verification project no copy is held, and its facts are no less its own.
fn citable_chips(repo: &crate::files::Files<'_>) -> Vec<String> {
    let chips: BTreeSet<&str> = repo
        .below("soc")
        .filter_map(|file| {
            let mut parts = file.split('/').skip(2);
            let chip = parts.next()?;
            (parts.next()? == "facts" && chip != "family").then_some(chip)
        })
        .collect();
    chips.into_iter().map(str::to_owned).collect()
}

/// Identifiers of every `SOURCE:` comment block under `directory` that cites
/// `chip`, a violation for every block that is malformed or names its chips
/// wrongly, and the location and identifiers of every chip-neutral block
/// that names no chip (see `crate::markers::source`). Paths are reported
/// and placed relative to `base`.
/// A violation for every chip-neutral block without a chip list that cites
/// one of the scanned chip's `known` functions. A block that cites no vendor
/// function, such as a standard or a HIL record, needs no chip.
fn uncharted_citations(
    uncharted: &[(String, BTreeSet<String>)],
    known: &BTreeSet<&str>,
) -> Vec<String> {
    uncharted
        .iter()
        .filter_map(|(location, block)| {
            block
                .iter()
                .find(|w| known.contains(w.as_str()))
                .map(|function| {
                    format!(
                        "{location}: SOURCE block cites `{function}` under a chip-neutral path but \
                     names no chip"
                    )
                })
        })
        .collect()
}

/// The chip a production scan attributes blocks to.
struct Scan<'a> {
    chip: &'a str,
    supported: &'a [String],
    /// Chips a citation may name.
    citable: &'a [String],
    /// How a text names the chip's artifacts.
    names: &'a Names,
}

/// The bare names of one text.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Bare {
    /// Where it was written.
    at: String,
    words: BTreeSet<String>,
    /// The artifacts among which they are read: those its text names, or those the
    /// sources beside it name where it names none.
    files: BTreeSet<String>,
}

/// What a production scan found.
#[derive(Default)]
struct Found {
    words: BTreeSet<String>,
    /// Copies cited by `artifact[member]::symbol`, by symbol.
    qualified: BTreeMap<String, BTreeSet<(String, String)>>,
    /// Where each qualified citation was written, for its diagnostics.
    qualified_at: Vec<(String, String, String, String)>,
    problems: Vec<String>,
    /// Location and identifiers of every neutral block that names no chip.
    uncharted: Vec<(String, BTreeSet<String>)>,
    /// Each citation by an artifact's hash: where it was written, the artifact and the
    /// function.
    hashed_at: Vec<(String, String, String)>,
    /// Each text's bare names.
    bare_at: Vec<Bare>,
}

impl Found {
    /// Record the citations of `text`, written at `location`: its
    /// `artifact[member]::symbol` copies, those by an artifact's hash, and its bare
    /// identifiers, read among the files that it names, or, if it names none, among those
    /// of the records it cites and of the records `beside` it.
    fn cite(&mut self, names: &Names, location: &str, text: &str, beside: &[String]) {
        let (rest, hashed) = names.hashed(text);
        for form in hashed {
            match form.artifact {
                Some(artifact) => {
                    self.hashed_at
                        .push((location.to_owned(), artifact, form.symbol.to_owned()));
                }
                None => self.problems.push(format!(
                    "{location}: cites `{}` of the file {}, a hash that no pin had",
                    form.symbol, form.hash
                )),
            }
        }
        let (bare, copies) = qualified_citations(&rest);
        let mut words = BTreeSet::new();
        identifiers(&bare, &mut words);
        self.words.extend(words.iter().cloned());
        self.bare_at.push(Bare {
            at: location.to_owned(),
            words,
            files: names.files(text, beside),
        });
        for (artifact, member, symbol) in copies {
            // An artifact may be named by its file: `libpp.a[pm.o]::f`.
            let artifact = names
                .artifact(&artifact)
                .map_or(artifact.clone(), str::to_owned);
            self.qualified_at.push((
                location.to_owned(),
                artifact.clone(),
                member.clone(),
                symbol.clone(),
            ));
            self.qualified
                .entry(symbol)
                .or_default()
                .insert((artifact, member));
        }
    }
}

/// The production files below `directory` (through the repository model's
/// file inventory; every file for `""`) and their `SOURCE` blocks.
fn production_words(
    scan: &Scan<'_>,
    repo: &crate::files::Files<'_>,
    directory: &str,
    found: &mut Found,
) -> Result<()> {
    use crate::markers::source::{Attribution, Syntax, attribute, blocks_in, place};
    let files: Box<dyn Iterator<Item = &str>> = if directory.is_empty() {
        Box::new(repo.files())
    } else {
        Box::new(repo.below(directory))
    };
    for file in files.filter(|file| !generated(file)) {
        let name = file.rsplit('/').next().unwrap_or(file);
        if let Some(syntax) = Syntax::of(name) {
            let relative = Path::new(file);
            let Some(place) = place(relative, scan.chip, scan.supported) else {
                continue;
            };
            let text = repo.read(file)?;
            let blocks = match blocks_in(&text, syntax) {
                Ok(blocks) => blocks,
                Err(malformed) => {
                    found.problems.push(format!(
                        "{}:{}: malformed SOURCE marker: {}",
                        relative.display(),
                        malformed.line,
                        malformed.reason
                    ));
                    continue;
                }
            };
            for block in blocks {
                match attribute(&block, place, scan.chip, scan.citable) {
                    Attribution::Cited => found.cite(
                        scan.names,
                        &format!("{}:{}", relative.display(), block.line),
                        &block.text,
                        &[],
                    ),
                    Attribution::NotCited => {}
                    Attribution::Uncharted => {
                        let mut words = BTreeSet::new();
                        identifiers(&block.text, &mut words);
                        found
                            .uncharted
                            .push((format!("{}:{}", relative.display(), block.line), words));
                    }
                    Attribution::Invalid(reason) => found.problems.push(format!(
                        "{}:{}: SOURCE block {reason}",
                        relative.display(),
                        block.line
                    )),
                }
            }
        }
    }
    Ok(())
}

/// One fetched vendor artifact, read.
struct Read {
    path: PathBuf,
    functions: Vec<Function>,
    objects: Vec<Object>,
}

/// Every fetched vendor artifact of `chip`, by its id, and the name of every symbol they
/// define.
fn pinned_code(root: &Path, chip: &str) -> Result<(BTreeMap<String, Read>, BTreeSet<String>)> {
    let mut out = BTreeMap::new();
    let mut symbols = BTreeSet::new();
    for artifact in oer_build_pins_artifacts::artifacts::pinned(root, chip)? {
        if artifact.firmware {
            continue;
        }
        let bytes = std::fs::read(&artifact.path)
            .map_err(|e| format!("{}: {e}", artifact.path.display()))?;
        if !oer_analysis_elf::is_binary(&bytes) {
            continue;
        }
        let (functions, defined) =
            oer_analysis_function_identity::fingerprint::functions_and_symbols(&bytes)?;
        symbols.extend(defined);
        out.insert(
            artifact.id,
            Read {
                path: artifact.path,
                functions,
                objects: oer_analysis_function_identity::fingerprint::objects(&bytes)?,
            },
        );
    }
    Ok((out, symbols))
}

/// The name by which each data object of one artifact is cited: its own, without the
/// number the compiler gave it where no other object of the artifact differs from it by
/// the number alone. That number moves with whatever the compiler numbered before.
fn cited_names(objects: &[Object]) -> Vec<(&Object, &str)> {
    let stem = |object: &Object| -> usize {
        let name = &object.name;
        name.rsplit_once('.')
            .filter(|(stem, number)| {
                !stem.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
            })
            .map_or(name.len(), |(stem, _)| stem.len())
    };
    let stemmed = |object: &'_ Object| object.name.get(..stem(object)).map(str::to_owned);
    let mut counts: BTreeMap<Option<String>, usize> = BTreeMap::new();
    for object in objects {
        let count = counts.entry(stemmed(object)).or_default();
        *count = count.saturating_add(1);
    }
    objects
        .iter()
        .map(|object| {
            let alone = counts.get(&stemmed(object)) == Some(&1);
            let name = alone
                .then(|| object.name.get(..stem(object)))
                .flatten()
                .unwrap_or(&object.name);
            (object, name)
        })
        .collect()
}

struct Survey {
    /// Malformed or wrongly attributed `SOURCE` blocks.
    citations: Vec<String>,
    registry: Vec<Entry>,
    /// Current definitions: (artifact, member, symbol) -> code.
    current: BTreeMap<(String, String, String), String>,
    /// Referenced names: bare cited identifiers that name a current or
    /// registered function, citing every copy.
    references: BTreeSet<String>,
    /// Copies cited by `artifact[member]::symbol`, by symbol.
    qualified: BTreeMap<String, BTreeSet<(String, String)>>,
    /// Each qualified citation with where it was written.
    qualified_at: Vec<(String, String, String, String)>,
    /// Each text's bare names, but for those that the files it names settled.
    bare_at: Vec<Bare>,
    /// Every cited identifier, whether or not it names a function.
    words: BTreeSet<String>,
    pinned: BTreeMap<String, Read>,
    /// Obfuscated vendor symbols the chip's vendor documents name that no
    /// pinned artifact defines.
    documents: Vec<String>,
}

fn survey(parent: oer_host_os_process::Parent, root: &Path, chip: &str) -> Result<Survey> {
    let registry = match std::fs::read_to_string(root.join(registry_path(root, chip)?)) {
        Ok(text) => oer_build_pins_artifacts::provenance::parse(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(error.into()),
    };
    let (pinned, defined) = pinned_code(root, chip)?;
    let mut current = BTreeMap::new();
    for (artifact, read) in &pinned {
        for f in &read.functions {
            current.insert(
                (artifact.clone(), f.member.clone(), f.name.clone()),
                f.code.clone(),
            );
        }
        for (object, name) in cited_names(&read.objects) {
            // A function's own constants lie in a section of its name: the name is the
            // function's, and the constants stand in the difference of two revisions.
            current
                .entry((artifact.clone(), object.member.clone(), name.to_owned()))
                .or_insert_with(|| object.content.clone());
        }
    }
    let supported = project::supported(root)?;
    let scanned = Project::new(root, chip)?;
    let repo = crate::files::Files::load(parent, &oer_host_os_files::Host, root)?;
    let citable = citable_chips(&repo);
    let file_of = |read: &Read| {
        let name = read.path.file_name().and_then(|name| name.to_str());
        name.unwrap_or_default().to_owned()
    };
    let files: Vec<(&String, String)> = pinned
        .iter()
        .map(|(id, read)| (id, file_of(read)))
        .collect();
    let mut names = Names::of(files.iter().map(|(id, file)| (id.as_str(), file.as_str())));
    names.learn(&std::fs::read_to_string(root.join(scanned.artifacts()))?)?;
    for text in names::history(parent, root, chip)? {
        names.learn(&text)?;
    }
    let descriptions =
        oer_build_registers_model::descriptions(&oer_host_os_files::Host, root, chip)?;
    for description in &descriptions {
        if let Some(id) = &description.id {
            names.record(id, &description.text);
        }
    }
    let mut found = Found::default();
    for directory in PRODUCTION {
        production_words(
            &Scan {
                chip: scanned.name(),
                supported: &supported,
                citable: &citable,
                names: &names,
            },
            &repo,
            directory,
            &mut found,
        )?;
    }
    for description in &descriptions {
        found.cite(
            &names,
            &description.file.display().to_string(),
            &description.text,
            &description.sources,
        );
    }
    let Found {
        words,
        qualified: forms,
        qualified_at: forms_at,
        problems: mut citations,
        uncharted,
        hashed_at,
        mut bare_at,
    } = found;
    // `libpp[pm.o]::f` names one copy; a form whose artifact is no pinned one cites `f`
    // bare.
    let mut qualified: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    for (symbol, copies) in forms {
        for (artifact, member) in copies {
            if pinned.contains_key(&artifact) {
                qualified
                    .entry(symbol.clone())
                    .or_default()
                    .insert((artifact, member));
            }
        }
    }
    let qualified_at = split_forms(
        forms_at,
        |artifact| pinned.contains_key(artifact),
        &mut bare_at,
    );
    let once: BTreeMap<&str, BTreeMap<&str, &str>> = pinned
        .iter()
        .map(|(id, read)| (id.as_str(), names::once(&read.functions)))
        .collect();
    for (at, artifact, symbol) in hashed_at {
        let member = once
            .get(artifact.as_str())
            .and_then(|members| members.get(symbol.as_str()).copied());
        match member {
            Some(member) => {
                qualified
                    .entry(symbol)
                    .or_default()
                    .insert((artifact, member.to_owned()));
            }
            None => citations.push(format!(
                "{at}: cites `{symbol}` of {artifact} by its hash, which defines it in no \
                 member or in several; cite `{artifact}[member]::{symbol}`"
            )),
        }
    }
    settle(&mut bare_at, &current, &mut qualified);

    let known: BTreeSet<&str> = current
        .keys()
        .map(|(_, _, name)| name.as_str())
        .chain(registry.iter().map(|e| e.symbol.as_str()))
        .collect();
    citations.extend(uncharted_citations(&uncharted, &known));
    let references = bare_at
        .iter()
        .flat_map(|bare| &bare.words)
        .filter(|w| known.contains(w.as_str()))
        .cloned()
        .collect();
    let documents = if pinned.is_empty() {
        vec![]
    } else {
        document_symbols(root, chip, &pinned, &defined)?
    };
    Ok(Survey {
        documents,
        registry,
        current,
        references,
        qualified,
        qualified_at,
        bare_at,
        words,
        pinned,
        citations,
    })
}

/// Settle the bare names of functions that several copies define by the files their text
/// names: a name whose copies lie in one of those files alone, once, is a citation of
/// that copy and no bare name any more.
fn settle(
    bare_at: &mut [Bare],
    current: &BTreeMap<(String, String, String), String>,
    qualified: &mut BTreeMap<String, BTreeSet<(String, String)>>,
) {
    let mut copies: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for (artifact, member, symbol) in current.keys() {
        copies.entry(symbol).or_default().push((artifact, member));
    }
    for bare in bare_at {
        let files = &bare.files;
        bare.words.retain(|word| {
            let Some(copies) = copies.get(word.as_str()).filter(|copies| copies.len() > 1) else {
                return true;
            };
            let mut named = copies
                .iter()
                .filter(|(artifact, _)| files.contains(*artifact));
            match (named.next(), named.next()) {
                (Some((artifact, member)), None) => {
                    qualified
                        .entry(word.clone())
                        .or_default()
                        .insert(((*artifact).to_owned(), (*member).to_owned()));
                    false
                }
                _ => true,
            }
        });
    }
}

impl Survey {
    /// Whether some citation names this copy: its bare name, or the copy.
    fn cites(&self, artifact: &str, member: &str, symbol: &str) -> bool {
        self.references.contains(symbol)
            || self
                .qualified
                .get(symbol)
                .is_some_and(|copies| copies.contains(&(artifact.to_owned(), member.to_owned())))
    }
}

/// Undefined obfuscated symbols of every document under `docs/vendor/<chip>`.
fn document_symbols(
    root: &Path,
    chip: &str,
    pinned: &BTreeMap<String, Read>,
    defined: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let directory = root.join("docs/vendor").join(chip);
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Ok(vec![]);
    };
    let artifacts = pinned.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut paths = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.retain(|path| path.extension().and_then(|e| e.to_str()) == Some("md"));
    paths.sort();
    let mut problems = vec![];
    for path in paths {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        problems.extend(docs::undefined_symbols(
            &relative.display().to_string(),
            &std::fs::read_to_string(&path)?,
            defined,
            &artifacts,
        ));
    }
    Ok(problems)
}

/// Every provenance violation of `chip`, one line each; Git starts under
/// `parent`.
pub fn violations(
    parent: oer_host_os_process::Parent,
    root: &Path,
    chip: &str,
) -> Result<Vec<String>> {
    Ok(problems_of(&survey(parent, root, chip)?))
}

/// The provenance problems of one survey.
fn problems_of(survey: &Survey) -> Vec<String> {
    let mut problems = survey.citations.clone();
    for (at, artifact, member, symbol) in &survey.qualified_at {
        if !survey
            .current
            .contains_key(&(artifact.clone(), member.clone(), symbol.clone()))
        {
            problems.push(format!(
                "{at}: cites {artifact}[{member}]::{symbol}, which no pinned artifact defines"
            ));
        }
    }
    problems.extend(survey.documents.iter().cloned());
    problems.extend(ambiguous_citations(survey));
    let registered: BTreeSet<(&str, &str, &str)> = survey
        .registry
        .iter()
        .map(|e| (e.artifact.as_str(), e.member.as_str(), e.symbol.as_str()))
        .collect();
    for entry in &survey.registry {
        let key = (
            entry.artifact.clone(),
            entry.member.clone(),
            entry.symbol.clone(),
        );
        if !survey.cites(&entry.artifact, &entry.member, &entry.symbol) {
            problems.push(format!(
                "{}[{}]::{} is registered but no longer cited; `cargo vendor-check provenance --accept {}[{}]::{}` removes it",
                entry.artifact, entry.member, entry.symbol, entry.artifact, entry.member, entry.symbol
            ));
        }
        match survey.current.get(&key) {
            None => problems.push(format!(
                "{}[{}]::{} is cited but absent from the pinned artifact; it was renamed or \
                 removed (see `cargo vendor-check diff`)",
                entry.artifact, entry.member, entry.symbol
            )),
            Some(code) if *code != entry.code => problems.push(format!(
                "{}[{}]::{} changed since its cited facts were reviewed",
                entry.artifact, entry.member, entry.symbol
            )),
            Some(_) => {}
        }
    }
    for (artifact, member, symbol) in survey.current.keys() {
        if survey.cites(artifact, member, symbol)
            && !registered.contains(&(artifact.as_str(), member.as_str(), symbol.as_str()))
        {
            problems.push(format!(
                "{artifact}[{member}]::{symbol} is cited but not registered"
            ));
        }
    }
    problems
}

/// The `artifact[member]::symbol` forms `forms_at` wrote whose artifact is
/// pinned, as qualified citations; a form naming any other artifact cites its symbol
/// bare, into `bare_at`.
fn split_forms(
    forms_at: Vec<(String, String, String, String)>,
    pinned: impl Fn(&str) -> bool,
    bare_at: &mut Vec<Bare>,
) -> Vec<(String, String, String, String)> {
    let (qualified, unpinned): (Vec<_>, Vec<_>) = forms_at
        .into_iter()
        .partition(|(_, artifact, _, _)| pinned(artifact));
    for (location, _, _, symbol) in unpinned {
        bare_at.push(Bare {
            at: location,
            words: BTreeSet::from([symbol]),
            files: BTreeSet::new(),
        });
    }
    qualified
}

/// A violation for every bare citation of a function several pinned
/// artifacts define: the fact names one of its copies.
fn ambiguous_citations(survey: &Survey) -> Vec<String> {
    let mut copies: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (artifact, member, symbol) in survey.current.keys() {
        copies
            .entry(symbol.as_str())
            .or_default()
            .push(format!("{artifact}[{member}]::{symbol}"));
    }
    let mut problems = vec![];
    for Bare { at, words, .. } in &survey.bare_at {
        for word in words {
            if let Some(copies) = copies.get(word.as_str()).filter(|c| c.len() > 1) {
                problems.push(format!(
                    "{at}: cites `{word}` bare, but {} pinned copies define it ({}); \
                     cite the copy the fact was read from",
                    copies.len(),
                    copies.join(", ")
                ));
            }
        }
    }
    problems
}

/// The check: fails with every violation.
pub fn check(parent: oer_host_os_process::Parent, root: &Path, chip: &str) -> Result<()> {
    let problems = violations(parent, root, chip)?;
    if problems.is_empty() {
        println!(
            "vendor provenance passed: {} cited functions",
            survey_count(root, chip)?
        );
        return Ok(());
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    Err(format!("{} vendor provenance violations", problems.len()).into())
}

fn survey_count(root: &Path, chip: &str) -> Result<usize> {
    Ok(oer_build_pins_artifacts::provenance::registered(root, chip)?.len())
}

/// Record reviewed fingerprints. `accept` names the functions whose pinned
/// code was reviewed, and each prints how its fingerprint moves. `rebuild` recomputes
/// the whole registry from the current citations, taking fingerprints from
/// the namesake files in `baseline` (the revision the facts were observed
/// in) where present.
pub fn update(
    parent: oer_host_os_process::Parent,
    root: &Path,
    chip: &str,
    accept: &[String],
    rebuild: bool,
    baseline: Option<PathBuf>,
) -> Result<()> {
    let survey = survey(parent, root, chip)?;
    let mut entries: BTreeSet<Entry> = if rebuild {
        BTreeSet::new()
    } else {
        survey.registry.iter().cloned().collect()
    };
    let current_entries = |symbol: &str| -> Vec<Entry> {
        survey
            .current
            .iter()
            .filter(|((_, _, name), _)| name == symbol)
            .map(|((artifact, member, name), code)| Entry {
                artifact: artifact.clone(),
                member: member.clone(),
                symbol: name.clone(),
                code: code.clone(),
            })
            .collect()
    };
    if rebuild {
        let mut baselines: BTreeMap<String, Vec<Function>> = BTreeMap::new();
        if let Some(directory) = &baseline {
            for (artifact, Read { path, .. }) in &survey.pinned {
                let Some(name) = path.file_name() else {
                    continue;
                };
                let old = directory.join(name);
                if old.is_file() {
                    baselines.insert(artifact.clone(), crate::diff::read(&old)?);
                }
            }
        }
        // Cited names only the baseline defines: renamed or removed since
        // their facts were observed.
        for (artifact, functions) in &baselines {
            for f in functions {
                if (survey.words.contains(&f.name) || survey.qualified.contains_key(&f.name))
                    && !survey.current.keys().any(|(_, _, name)| *name == f.name)
                {
                    entries.insert(Entry {
                        artifact: artifact.clone(),
                        member: f.member.clone(),
                        symbol: f.name.clone(),
                        code: f.code.clone(),
                    });
                }
            }
        }
        let cited = survey
            .references
            .iter()
            .chain(survey.qualified.keys())
            .collect::<BTreeSet<_>>();
        for symbol in cited {
            for entry in current_entries(symbol)
                .into_iter()
                .filter(|e| survey.cites(&e.artifact, &e.member, &e.symbol))
            {
                let observed = baselines.get(&entry.artifact).and_then(|functions| {
                    functions
                        .iter()
                        .find(|f| f.name == entry.symbol)
                        .map(|f| f.code.clone())
                });
                // A function the baseline lacks is new: its citation was
                // written against the current revision.
                let code = observed.unwrap_or_else(|| entry.code.clone());
                entries.insert(Entry { code, ..entry });
            }
        }
    }
    for accepted in accept {
        let (place, symbol) = accepted_function(accepted);
        let selected = |e: &Entry| {
            e.symbol == symbol && place.is_none_or(|(a, m)| e.artifact == a && e.member == m)
        };
        let previous: Vec<Entry> = entries.iter().filter(|e| selected(e)).cloned().collect();
        let registered = !previous.is_empty();
        entries.retain(|e| !selected(e));
        let defined: Vec<Entry> = current_entries(symbol)
            .into_iter()
            .filter(|e| selected(e))
            .collect();
        if defined.is_empty() && !registered {
            return Err(
                format!("{accepted}: neither registered nor defined by a pinned artifact").into(),
            );
        }
        let (current, uncited): (Vec<Entry>, Vec<Entry>) = defined
            .into_iter()
            .partition(|e| survey.cites(&e.artifact, &e.member, &e.symbol));
        if current.is_empty() {
            if uncited.is_empty() {
                println!("{accepted}: no pinned definition; its registration is removed");
            } else {
                for e in &uncited {
                    println!(
                        "{}[{}]::{}: no citation names this copy; its registration is removed",
                        e.artifact, e.member, e.symbol
                    );
                }
            }
        }
        for entry in &current {
            println!("{}", fingerprint_move(entry, &previous));
        }
        entries.extend(current);
    }
    let entries: Vec<Entry> = entries.into_iter().collect();
    std::fs::write(
        root.join(registry_path(root, chip)?),
        oer_build_pins_artifacts::provenance::render(&entries),
    )?;
    println!("{} registered functions", entries.len());
    Ok(())
}

/// How accepting `entry` moves its registered fingerprint, one line.
fn fingerprint_move(entry: &Entry, previous: &[Entry]) -> String {
    let name = format!("{}[{}]::{}", entry.artifact, entry.member, entry.symbol);
    match previous
        .iter()
        .find(|e| e.artifact == entry.artifact && e.member == entry.member)
    {
        None => format!("{name}: newly registered at {}", entry.code),
        Some(old) if old.code == entry.code => format!("{name}: unchanged at {}", entry.code),
        Some(old) => format!("{name}: {} -> {}", old.code, entry.code),
    }
}

/// The function an `--accept` argument names: a bare symbol, or the
/// `artifact[member]::symbol` form the check prints, which narrows it to
/// that artifact member.
fn accepted_function(accepted: &str) -> (Option<(&str, &str)>, &str) {
    let Some((place, symbol)) = accepted.rsplit_once("::") else {
        return (None, accepted);
    };
    match place
        .strip_suffix(']')
        .and_then(|place| place.split_once('['))
    {
        Some((artifact, member)) => (Some((artifact, member)), symbol),
        None => (None, accepted),
    }
}

mod docs;
mod names;

#[cfg(test)]
mod tests;
