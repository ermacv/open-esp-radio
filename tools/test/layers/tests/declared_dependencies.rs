//! A manifest says who uses what: every dependency a package of the computer's
//! roots declares, or one of what stands in for a thing in a test (the models of
//! `portable/`), is named by its sources of that kind.
//!
//! - a normal dependency by the production code of the library and the
//!   binaries: their modules from the crate roots, without the items
//!   configured for tests (`#[cfg(test)]`, `#[cfg(all(test, …))]`) and the
//!   files those load;
//! - a development dependency by `tests/`, `benches/`, `examples/` or the
//!   test code of `src/`;
//! - a build dependency by the build script.
//!
//! A crate is named by its library name (`md-5` is `md5`), a renamed
//! dependency by its new name, at the start of a path (`name::`), after
//! `use` or in `extern crate name`; comments and strings name nothing.
//! Manifests and sources are read as text, lexically: a local module that
//! shares a crate's name hides the crate, and `include!` is not followed.
//! No entry is excepted: every entry of those packages is named by its code.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Component, Path, PathBuf},
};

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};

/// The table of a manifest an entry is declared in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Normal,
    Dev,
    Build,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Normal, Self::Dev, Self::Build];

    fn table(self) -> &'static str {
        match self {
            Self::Normal => "dependencies",
            Self::Dev => "dev-dependencies",
            Self::Build => "build-dependencies",
        }
    }

    /// The code that must name an entry of this kind.
    fn code(self) -> Code {
        match self {
            Self::Normal => Code::Production,
            Self::Dev => Code::Test,
            Self::Build => Code::Build,
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Normal => "normal",
            Self::Dev => "dev",
            Self::Build => "build",
        })
    }
}

/// The kind of code a token belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Code {
    Production,
    Test,
    Build,
}

impl fmt::Display for Code {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Production => "production",
            Self::Test => "tests",
            Self::Build => "build script",
        })
    }
}

/// Registry packages whose library is not their name with `-` as `_`.
/// SOURCE: each package's own manifest, `[lib] name`.
const LIBRARY_NAMES: [(&str, &str); 1] = [("md-5", "md5")];

/// The sources of the packages scanned, by their path relative to the
/// repository's root, so that a `#[path]` may lead from one package into
/// another's directory.
type Files = BTreeMap<PathBuf, String>;

/// Each name a path starts with, and the kinds of code that name it.
type Names = BTreeMap<String, BTreeSet<Code>>;

/// What stops a scan: a file that cannot be read or parsed, or a module
/// whose file is not among the sources.
#[derive(Debug)]
struct Unreadable(String);

/// Where a module body lies: its file, the directory of its child modules,
/// whether it is the file's top, where a `#[path]` is relative to the
/// file's own directory, or an inline module, and how its file was reached.
struct Place<'a> {
    file: &'a Path,
    directory: PathBuf,
    nesting: Nesting,
    reached: Reached,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    FileTop,
    Inline,
}

/// How a file is reached: as a crate root, by a `mod` declaration (with or
/// without its `#[path]`), or listed with every file of its directory
/// (`tests/`, `benches/`, `examples/`), whose modules are walked as listed
/// files themselves and are not followed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    Root,
    Module,
    PathModule,
    Listed,
}

impl Place<'_> {
    /// The file of `mod name;` declared here, with its `#[path]`.
    fn child(&self, files: &Files, name: &str, path: Option<String>) -> Option<PathBuf> {
        match path {
            Some(path) if self.nesting == Nesting::FileTop => Some(lexical(
                &self.file.parent().unwrap_or(Path::new("")).join(path),
            )),
            Some(path) => Some(lexical(&self.directory.join(path))),
            None => [
                self.directory.join(format!("{name}.rs")),
                self.directory.join(name).join("mod.rs"),
            ]
            .into_iter()
            .find(|candidate| files.contains_key(candidate)),
        }
    }
}

/// `path` with its `.` and `..` resolved by their names, as a `#[path]`
/// that leaves its directory (`../../tests/support/x.rs`) is.
fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if resolved.file_name().is_some() => {
                resolved.pop();
            }
            other => resolved.push(other),
        }
    }
    resolved
}

/// Whether an outer attribute's tokens configure its item for tests only:
/// `cfg(test)` or a `cfg(all(test, ...))`.
fn test_only(attribute: &TokenStream) -> bool {
    let mut tokens = attribute.clone().into_iter();
    let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
        (tokens.next(), tokens.next())
    else {
        return false;
    };
    if name != "cfg" {
        return false;
    }
    let mut predicate = arguments.stream().into_iter();
    match (predicate.next(), predicate.next()) {
        (Some(TokenTree::Ident(test)), None) => test == "test",
        (Some(TokenTree::Ident(all)), Some(TokenTree::Group(terms))) if all == "all" => terms
            .stream()
            .into_iter()
            .any(|term| matches!(term, TokenTree::Ident(term) if term == "test")),
        _ => false,
    }
}

/// The `#[path = "..."]` of an outer attribute.
fn path_attribute(attribute: &TokenStream) -> Option<String> {
    let mut tokens = attribute.clone().into_iter();
    match (tokens.next(), tokens.next(), tokens.next()) {
        (
            Some(TokenTree::Ident(name)),
            Some(TokenTree::Punct(equals)),
            Some(TokenTree::Literal(path)),
        ) if name == "path" && equals.as_char() == '=' => {
            Some(path.to_string().trim_matches('"').to_owned())
        }
        _ => None,
    }
}

fn punct(token: Option<&TokenTree>, character: char) -> bool {
    matches!(token, Some(TokenTree::Punct(punct)) if punct.as_char() == character)
}

fn word(token: Option<&TokenTree>, expected: &str) -> bool {
    matches!(token, Some(TokenTree::Ident(word)) if word == expected)
}

/// The walk of one package: the names found and the files walked.
#[derive(Default)]
struct Walk {
    names: Names,
    /// Every identifier, wherever it stands, and the kinds of code that
    /// write it.
    words: Names,
    walked: BTreeSet<(PathBuf, Code)>,
}

impl Walk {
    /// Walk `file` as `code`, and the modules it loads.
    fn file(
        &mut self,
        files: &Files,
        file: &Path,
        reached: Reached,
        code: Code,
    ) -> Result<(), Unreadable> {
        if !self.walked.insert((file.to_path_buf(), code)) {
            return Ok(());
        }
        let text = files
            .get(file)
            .ok_or_else(|| Unreadable(format!("{}: no such source", file.display())))?;
        let tokens = text
            .parse::<TokenStream>()
            .map_err(|_| Unreadable(format!("{}: does not tokenize", file.display())))?;
        let owns_directory =
            reached != Reached::Module || file.file_name().is_some_and(|name| name == "mod.rs");
        let directory = match file.parent() {
            Some(parent) if owns_directory => parent.to_path_buf(),
            _ => file.with_extension(""),
        };
        let place = Place {
            file,
            directory,
            nesting: Nesting::FileTop,
            reached,
        };
        self.body(files, tokens, &place, code)
    }

    /// Walk one module body or group: names, items configured for tests,
    /// and the modules declared in it.
    fn body(
        &mut self,
        files: &Files,
        tokens: TokenStream,
        place: &Place<'_>,
        code: Code,
    ) -> Result<(), Unreadable> {
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        let mut tokens = tokens.iter().peekable();
        // The code of the body, and of the item being read.
        let mut body = code;
        let mut item = code;
        // The outer attributes of the item being read, and those whose
        // names are not yet taken: they are taken as the item's code once
        // all its attributes are read.
        let mut attributes = Vec::new();
        let mut unread = Vec::new();
        let mut previous: (Option<&TokenTree>, Option<&TokenTree>) = (None, None);
        while let Some(token) = tokens.next() {
            if punct(Some(token), '#') {
                let inner = tokens.next_if(|next| punct(Some(next), '!')).is_some();
                if let Some(TokenTree::Group(attribute)) = tokens.next_if(
                    |next| matches!(next, TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket),
                ) {
                    let attribute = attribute.stream();
                    if test_only(&attribute) {
                        item = Code::Test;
                        if inner {
                            body = Code::Test;
                        }
                    }
                    if inner {
                        self.body(files, attribute, place, body)?;
                    } else {
                        unread.push(attribute.clone());
                        attributes.push(attribute);
                    }
                    continue;
                }
            }
            for attribute in unread.drain(..) {
                self.body(files, attribute, place, item)?;
            }
            if word(Some(token), "mod")
                && let Some(TokenTree::Ident(name)) =
                    tokens.next_if(|next| matches!(next, TokenTree::Ident(_)))
            {
                let name = name.to_string();
                match tokens.next() {
                    Some(TokenTree::Group(inline)) if inline.delimiter() == Delimiter::Brace => {
                        let inline_place = Place {
                            file: place.file,
                            directory: place.directory.join(&name),
                            nesting: Nesting::Inline,
                            reached: place.reached,
                        };
                        self.body(files, inline.stream(), &inline_place, item)?;
                    }
                    Some(TokenTree::Punct(end))
                        if end.as_char() == ';' && place.reached != Reached::Listed =>
                    {
                        let path = attributes.iter().find_map(path_attribute);
                        let reached = match path {
                            Some(_) => Reached::PathModule,
                            None => Reached::Module,
                        };
                        let child = place.child(files, &name, path).ok_or_else(|| {
                            Unreadable(format!(
                                "{}: module `{name}` without its file",
                                place.file.display()
                            ))
                        })?;
                        self.file(files, &child, reached, item)?;
                    }
                    _ => {}
                }
                attributes.clear();
                item = body;
                previous = (None, None);
                continue;
            }
            if let TokenTree::Ident(ident) = token {
                self.words
                    .entry(ident.to_string())
                    .or_default()
                    .insert(item);
                let after_separator = punct(previous.0, ':') && punct(previous.1, ':');
                let before_separator = matches!(
                    tokens.peek(),
                    Some(TokenTree::Punct(colon)) if colon.as_char() == ':' && colon.spacing() == Spacing::Joint
                );
                let after_use = word(previous.0, "use");
                let after_extern_crate = word(previous.0, "crate") && word(previous.1, "extern");
                if (before_separator && !after_separator) || after_use || after_extern_crate {
                    self.names
                        .entry(ident.to_string())
                        .or_default()
                        .insert(item);
                }
            }
            if let TokenTree::Group(group) = token {
                self.body(files, group.stream(), place, item)?;
            }
            let ends_item = punct(Some(token), ';')
                || matches!(token, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace);
            if ends_item {
                attributes.clear();
                item = body;
            }
            previous = (Some(token), previous.0);
        }
        Ok(())
    }
}

/// The library and binary roots of the package at `directory`, the
/// explicit paths and Cargo's automatic binaries included.
fn production_roots(manifest: &toml::Value, directory: &Path, files: &Files) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::new();
    let library = manifest
        .get("lib")
        .and_then(|library| library.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    roots.insert(PathBuf::from(library));
    let automatic = manifest
        .get("package")
        .and_then(|package| package.get("autobins"))
        .and_then(toml::Value::as_bool)
        != Some(false);
    if automatic {
        roots.insert(PathBuf::from("src/main.rs"));
        roots.extend(
            files
                .keys()
                .filter_map(|path| path.strip_prefix(directory).ok())
                .filter(|path| {
                    let parts = path
                        .iter()
                        .filter_map(|part| part.to_str())
                        .collect::<Vec<_>>();
                    matches!(parts.as_slice(), ["src", "bin", file] if file.ends_with(".rs"))
                        || matches!(parts.as_slice(), ["src", "bin", _, "main.rs"])
                })
                .map(Path::to_path_buf),
        );
    }
    roots.extend(
        manifest
            .get("bin")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|bin| bin.get("path").and_then(toml::Value::as_str))
            .map(PathBuf::from),
    );
    roots
        .into_iter()
        .map(|root| lexical(&directory.join(root)))
        .filter(|root| files.contains_key(root))
        .collect()
}

/// The build script of the package at `directory`: `package.build`, or
/// `build.rs` beside the manifest.
fn build_script(manifest: &toml::Value, directory: &Path, files: &Files) -> Option<PathBuf> {
    match manifest
        .get("package")
        .and_then(|package| package.get("build"))
    {
        Some(toml::Value::String(path)) => Some(lexical(&directory.join(path))),
        Some(_) => None,
        None => Some(directory.join("build.rs")).filter(|path| files.contains_key(path)),
    }
}

/// Every name the code of the package at `directory` starts a path with,
/// by kind of code.
fn names(manifest: &toml::Value, directory: &Path, files: &Files) -> Result<Names, Unreadable> {
    walk(manifest, directory, files).map(|walk| walk.names)
}

/// The walk of every source of the package at `directory`: its production
/// roots, its `tests/`, `benches/` and `examples/`, and its build script.
fn walk(manifest: &toml::Value, directory: &Path, files: &Files) -> Result<Walk, Unreadable> {
    let mut walk = Walk::default();
    for root in production_roots(manifest, directory, files) {
        walk.file(files, &root, Reached::Root, Code::Production)?;
    }
    let tests = files.keys().filter(|path| {
        path.strip_prefix(directory).is_ok_and(|path| {
            ["tests", "benches", "examples"]
                .iter()
                .any(|tests| path.starts_with(tests))
        })
    });
    for file in tests {
        walk.file(files, file, Reached::Listed, Code::Test)?;
    }
    if let Some(script) = build_script(manifest, directory, files) {
        walk.file(files, &script, Reached::Root, Code::Build)?;
    }
    Ok(walk)
}

/// One entry of a manifest: its kind, its key, and the name code gives it.
struct Entry {
    kind: Kind,
    key: String,
    name: String,
}

/// The entries of a manifest, target-specific and inherited ones included.
/// `libraries` maps a package to its library's name where that is not the
/// package's name with `-` as `_`.
fn entries(
    manifest: &toml::Value,
    workspace: &toml::Value,
    libraries: &BTreeMap<String, String>,
) -> Vec<Entry> {
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values());
    let scopes = core::iter::once(manifest)
        .chain(targets)
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    for kind in Kind::ALL {
        let tables = scopes
            .iter()
            .filter_map(|scope| scope.get(kind.table()).and_then(toml::Value::as_table));
        for (key, spec) in tables.flat_map(|table| table.iter()) {
            let inherited = spec.get("workspace").and_then(toml::Value::as_bool) == Some(true);
            let spec = workspace
                .get("workspace")
                .and_then(|workspace| workspace.get("dependencies"))
                .and_then(|dependencies| dependencies.get(key))
                .filter(|_| inherited)
                .unwrap_or(spec);
            let name = match spec.get("package").and_then(toml::Value::as_str) {
                Some(_) => key.replace('-', "_"),
                None => libraries
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| key.replace('-', "_")),
            };
            found.push(Entry {
                kind,
                key: key.clone(),
                name,
            });
        }
    }
    found
}

/// An entry no source of its kind names, with the code that names it.
struct Finding {
    kind: Kind,
    key: String,
    named_by: BTreeSet<Code>,
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}: named by ", self.kind, self.key)?;
        if self.named_by.is_empty() {
            return formatter.write_str("no code");
        }
        let mut separator = "";
        for code in &self.named_by {
            write!(formatter, "{separator}{code}")?;
            separator = ", ";
        }
        Ok(())
    }
}

/// The entries of the package at `directory` that no source of their kind
/// names.
fn findings(
    manifest: &toml::Value,
    directory: &Path,
    workspace: &toml::Value,
    libraries: &BTreeMap<String, String>,
    files: &Files,
) -> Result<Vec<Finding>, Unreadable> {
    let names = names(manifest, directory, files)?;
    Ok(entries(manifest, workspace, libraries)
        .into_iter()
        .filter_map(|entry| {
            let named_by = names.get(&entry.name).cloned().unwrap_or_default();
            (!named_by.contains(&entry.kind.code())).then_some(Finding {
                kind: entry.kind,
                key: entry.key,
                named_by,
            })
        })
        .collect())
}

/// Add the sources of the package at `root`'s `member` to `files`: every
/// `.rs` file but under `target`, by its path relative to `root`.
fn sources(root: &Path, member: &str, files: &mut Files) -> Result<(), Unreadable> {
    let unreadable = |path: &Path| {
        let path = path.display().to_string();
        move |error: std::io::Error| Unreadable(format!("{path}: {error}"))
    };
    let mut pending = vec![root.join(member)];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).map_err(unreadable(&next))? {
            let path = entry.map_err(unreadable(&next))?.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "target") {
                    pending.push(path);
                }
                continue;
            }
            if path.extension().is_some_and(|extension| extension == "rs")
                && let Ok(relative) = path.strip_prefix(root)
            {
                let text = std::fs::read_to_string(&path).map_err(unreadable(&path))?;
                files.insert(relative.to_path_buf(), text);
            }
        }
    }
    Ok(())
}

fn read_toml(path: &Path) -> Result<toml::Value, Unreadable> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| Unreadable(format!("{}: {error}", path.display())))?;
    toml::from_str(&text).map_err(|error| Unreadable(format!("{}: {error}", path.display())))
}

/// Every finding of the workspace's members below `prefix`, as
/// `path kind key: named by …`.
fn scan(root: &Path, prefix: &str) -> Result<BTreeSet<String>, Unreadable> {
    let (workspace, members) = members(root)?;
    let libraries = libraries(&members);
    let scanned = members
        .iter()
        .filter(|(member, _)| member.starts_with(prefix))
        .collect::<Vec<_>>();
    let mut files = Files::new();
    for (member, _) in &scanned {
        sources(root, member, &mut files)?;
    }
    let mut found = BTreeSet::new();
    for (member, manifest) in scanned {
        let findings = findings(manifest, Path::new(member), &workspace, &libraries, &files)
            .map_err(|Unreadable(reason)| Unreadable(format!("{member}: {reason}")))?;
        found.extend(findings.iter().map(|finding| format!("{member} {finding}")));
    }
    Ok(found)
}

/// The workspace's manifest and its members' manifests by their paths.
fn members(root: &Path) -> Result<(toml::Value, BTreeMap<String, toml::Value>), Unreadable> {
    let workspace = read_toml(&root.join("Cargo.toml"))?;
    let members = workspace
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(toml::Value::as_array)
        .ok_or_else(|| Unreadable("Cargo.toml: no explicit workspace members".to_owned()))?
        .iter()
        .filter_map(toml::Value::as_str)
        .map(|member| {
            let manifest = read_toml(&root.join(member).join("Cargo.toml"))?;
            Ok((member.to_owned(), manifest))
        })
        .collect::<Result<BTreeMap<_, _>, Unreadable>>()?;
    Ok((workspace, members))
}

/// The library names of the members and of [`LIBRARY_NAMES`] that are not
/// their package's name with `-` as `_`.
fn libraries(members: &BTreeMap<String, toml::Value>) -> BTreeMap<String, String> {
    members
        .values()
        .filter_map(|manifest| {
            let package = manifest.get("package")?.get("name")?.as_str()?;
            let library = manifest.get("lib")?.get("name")?.as_str()?;
            Some((package.to_owned(), library.to_owned()))
        })
        .chain(
            LIBRARY_NAMES
                .iter()
                .map(|(package, library)| ((*package).to_owned(), (*library).to_owned())),
        )
        .collect()
}

/// The members, of the whole workspace, that declare a dependency whose
/// library is `library` and write `word` in their production code, as
/// `path`.
fn production_writers(root: &Path, library: &str, word: &str) -> Result<Vec<String>, Unreadable> {
    let (workspace, members) = members(root)?;
    let libraries = libraries(&members);
    let mut found = Vec::new();
    for (member, manifest) in &members {
        if !entries(manifest, &workspace, &libraries)
            .iter()
            .any(|entry| entry.name == library)
        {
            continue;
        }
        let mut files = Files::new();
        sources(root, member, &mut files)?;
        let walk = walk(manifest, Path::new(member), &files)
            .map_err(|Unreadable(reason)| Unreadable(format!("{member}: {reason}")))?;
        if walk
            .words
            .get(word)
            .is_some_and(|codes| codes.contains(&Code::Production))
        {
            found.push(member.clone());
        }
    }
    Ok(found)
}

#[test]
fn every_dependency_a_tool_declares_is_named_by_its_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let found: Vec<_> = [
        "host-os/",
        "tools/",
        "build/",
        "analysis/",
        "board/",
        "lab/",
        "hil/host/",
        "portable/machine/model",
        "portable/time/model",
    ]
    .into_iter()
    .flat_map(|host| scan(&root, host).unwrap_or_else(|Unreadable(reason)| panic!("{reason}")))
    .collect();
    assert!(
        found.is_empty(),
        "declared and not named by code of their kind (remove the entry, or move it to the \
         table its code needs):\n{}",
        found.join("\n")
    );
}

/// `oer-host-os-process` hands a tool's `main` its parent through `route`;
/// its one other maker, `Parent::test_owner`, exists only for tests
/// (`layers/test_support.rs`' `a_right_is_forged_only_by_tests` holds its feature to
/// the dev-dependencies). No package that depends on the crate writes its
/// name in production code; the crate's own definition, behind that
/// feature, is not a dependent's.
#[test]
fn only_tests_name_the_test_owner() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let found = production_writers(&root, "oer_host_os_process", "test_owner")
        .unwrap_or_else(|Unreadable(reason)| panic!("{reason}"));
    assert!(
        found.is_empty(),
        "production code names `test_owner`: {found:?}"
    );
}

/// A word is production code's where it stands outside test code, and
/// tests' inside a `#[cfg(test)]` module or under `tests/`.
#[test]
fn a_word_belongs_to_the_code_it_stands_in() {
    let files = [
        (
            "src/lib.rs",
            "pub fn f() { g(); }\n#[cfg(test)]\nmod tests { fn t() { Parent::test_owner(); } }\n",
        ),
        (
            "tests/run.rs",
            "#[test] fn t() { x::Parent::test_owner(); }\n",
        ),
    ]
    .iter()
    .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
    .collect::<Files>();
    let manifest = toml::from_str::<toml::Value>("[package]\nname = \"p\"\n")
        .unwrap_or_else(|error| panic!("manifest: {error}"));
    let walked = walk(&manifest, Path::new(""), &files)
        .unwrap_or_else(|Unreadable(reason)| panic!("{reason}"));
    assert_eq!(
        walked.words.get("test_owner"),
        Some(&BTreeSet::from([Code::Test]))
    );
    assert_eq!(
        walked.words.get("g"),
        Some(&BTreeSet::from([Code::Production]))
    );
}

/// The findings of a package given as a manifest and its sources, under a
/// workspace that names one renamed and one plain inherited dependency.
fn package(manifest: &str, files: &[(&str, &str)]) -> Result<Vec<String>, Unreadable> {
    let manifest = toml::from_str::<toml::Value>(manifest)
        .map_err(|error| Unreadable(format!("manifest: {error}")))?;
    let workspace = toml::from_str::<toml::Value>(
        "[workspace.dependencies]\nshared = { package = \"shared-package\", version = \"1\" }\nplain = \"1\"\n",
    )
    .map_err(|error| Unreadable(format!("workspace: {error}")))?;
    let libraries = LIBRARY_NAMES
        .iter()
        .map(|(package, library)| ((*package).to_owned(), (*library).to_owned()))
        .collect();
    let files = files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
        .collect();
    Ok(
        findings(&manifest, Path::new(""), &workspace, &libraries, &files)?
            .iter()
            .map(ToString::to_string)
            .collect(),
    )
}

#[test]
fn a_used_entry_is_not_found_and_an_unused_one_is() {
    let found = package(
        "[dependencies]\nserde_json = \"1\"\nhex = \"0.4\"\n",
        &[(
            "src/lib.rs",
            "pub fn f() -> serde_json::Value { serde_json::Value::Null }\n",
        )],
    )
    .expect("the package scans");
    assert_eq!(found, ["normal hex: named by no code"]);
}

#[test]
fn comments_strings_fields_and_inner_path_segments_name_no_crate() {
    let found = package(
        "[dependencies]\ntoml = \"1\"\n",
        &[(
            "src/lib.rs",
            "//! toml::Value\n/// toml::from_str\n// toml::de\npub const P: &str = \"toml::x\";\n\
             pub fn f(s: S) { s.toml; crate::toml::g(); self::toml::h(); }\n",
        )],
    )
    .expect("the package scans");
    assert_eq!(found, ["normal toml: named by no code"]);
}

#[test]
fn a_use_and_an_extern_crate_name_a_crate() {
    let found = package(
        "[dependencies]\nhex = \"0.4\"\nlinked = \"1\"\nsha2 = \"0.10\"\n",
        &[(
            "src/main.rs",
            "use hex;\nextern crate linked as _;\nuse sha2::Digest as _;\nfn main() {}\n",
        )],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_dev_entry_used_only_by_tests_is_not_found() {
    let found = package(
        "[dependencies]\nserde = \"1\"\n[dev-dependencies]\ntempfile = \"3\"\nobject = \"0.39\"\nproptest = \"1\"\n",
        &[
            (
                "src/lib.rs",
                "use serde::Serialize;\n#[cfg(test)]\nmod tests;\n",
            ),
            (
                "src/tests.rs",
                "fn f() { let _ = object::read::File::parse; }\n",
            ),
            ("tests/run.rs", "#[test] fn t() { tempfile::tempdir(); }\n"),
            ("benches/b.rs", "fn b() { proptest::x(); }\n"),
        ],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_normal_entry_named_only_by_tests_is_found_as_theirs() {
    let found = package(
        "[dependencies]\nhex = \"0.4\"\nsha2 = \"0.10\"\nzeroize = \"1\"\n",
        &[
            (
                "src/lib.rs",
                "pub fn f() {}\n#[cfg(test)]\nmod tests { fn t() { hex::encode([]); } }\n\
                 #[cfg(all(test, unix))]\nfn only() { sha2::x(); }\nmod more;\n",
            ),
            (
                "src/more.rs",
                "#[cfg(test)]\n#[path = \"other.rs\"]\nmod checks;\n",
            ),
            ("src/other.rs", "fn c() { zeroize::x(); }\n"),
        ],
    )
    .expect("the package scans");
    assert_eq!(
        found,
        [
            "normal hex: named by tests",
            "normal sha2: named by tests",
            "normal zeroize: named by tests"
        ]
    );
}

#[test]
fn a_dev_entry_named_only_by_production_code_is_found() {
    let found = package(
        "[dependencies]\nclap = \"4\"\n[dev-dependencies]\nclap = { version = \"4\", features = [\"env\"] }\ntoml = \"1\"\n",
        &[("src/main.rs", "fn main() { clap::x(); toml::y(); }\n")],
    )
    .expect("the package scans");
    assert_eq!(
        found,
        [
            "dev clap: named by production",
            "dev toml: named by production"
        ]
    );
}

#[test]
fn a_renamed_entry_is_named_by_its_new_name() {
    let found = package(
        "[dependencies]\njson = { package = \"serde_json\", version = \"1\" }\nold = { package = \"other\", version = \"1\" }\nshared = { workspace = true }\nplain = { workspace = true }\n",
        &[(
            "src/lib.rs",
            "pub fn f() { json::x(); other::y(); shared_package::z(); shared::w(); plain::v(); }\n",
        )],
    )
    .expect("the package scans");
    assert_eq!(found, ["normal old: named by no code"]);
}

#[test]
fn a_package_is_named_by_its_library_name() {
    let found = package(
        "[dependencies]\nmd-5 = \"0.10\"\nserde-json = \"1\"\n",
        &[("src/lib.rs", "pub fn f() { md5::x(); serde_json::y(); }\n")],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
    let found = package(
        "[dependencies]\nmd-5 = \"0.10\"\n",
        &[("src/lib.rs", "pub fn f() { md_5::x(); }\n")],
    )
    .expect("the package scans");
    assert_eq!(found, ["normal md-5: named by no code"]);
}

#[test]
fn a_build_entry_is_named_by_the_build_script_and_a_target_entry_counts() {
    let found = package(
        "[build-dependencies]\ncc = \"1\"\nunused = \"1\"\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n",
        &[
            ("build.rs", "fn main() { cc::Build::new(); }\n"),
            ("src/lib.rs", "pub fn f() { libc::x(); }\n"),
        ],
    )
    .expect("the package scans");
    assert_eq!(found, ["build unused: named by no code"]);
}

#[test]
fn binaries_and_their_modules_are_production_code() {
    let found = package(
        "[package]\nname = \"p\"\n[dependencies]\na = \"1\"\nb = \"1\"\nc = \"1\"\nd = \"1\"\n[[bin]]\nname = \"x\"\npath = \"tool/x.rs\"\n",
        &[
            ("src/bin/one.rs", "mod helper;\nfn main() { a::x(); }\n"),
            ("src/bin/helper.rs", "fn h() { b::x(); }\n"),
            ("src/bin/two/main.rs", "fn main() { c::x(); }\n"),
            ("tool/x.rs", "fn main() { d::x(); }\n"),
        ],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn an_inner_test_configuration_makes_its_file_test_code() {
    let found = package(
        "[dependencies]\nhex = \"0.4\"\n",
        &[
            ("src/lib.rs", "mod checks;\n"),
            ("src/checks.rs", "#![cfg(test)]\nfn t() { hex::x(); }\n"),
        ],
    )
    .expect("the package scans");
    assert_eq!(found, ["normal hex: named by tests"]);
}

#[test]
fn a_path_module_may_leave_its_directory() {
    let found = package(
        "[dependencies]\nhex = \"0.4\"\n[dev-dependencies]\nsha2 = \"0.10\"\n",
        &[
            (
                "src/lib.rs",
                "mod inner { #[path = \"../../tests/support/shared.rs\"] mod shared; }\n",
            ),
            ("tests/support/shared.rs", "pub fn s() { hex::x(); }\n"),
            ("tests/t.rs", "fn t() { sha2::y(); }\n"),
        ],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_module_without_its_file_stops_the_scan() {
    let manifest = toml::from_str::<toml::Value>("[dependencies]\n").expect("manifest");
    let files = Files::from([(PathBuf::from("src/lib.rs"), "mod gone;\n".to_owned())]);
    let result = findings(
        &manifest,
        Path::new(""),
        &manifest,
        &BTreeMap::new(),
        &files,
    );
    assert!(matches!(result, Err(Unreadable(reason)) if reason.contains("gone")));
}

#[test]
fn an_attribute_names_a_crate_as_its_item_does() {
    let found = package(
        "[dependencies]\nthiserror = \"2\"\nclap = { version = \"4\", optional = true }\n[dev-dependencies]\npostcard-schema = \"0.2\"\n",
        &[(
            "src/lib.rs",
            "#[derive(Debug, thiserror::Error)]\npub enum E {}\n#[cfg(feature = \"clap\")]\n\
             #[derive(clap::Args)]\npub struct A;\n#[derive(postcard_schema::Schema)]\n#[cfg(test)]\nstruct T;\n",
        )],
    )
    .expect("the package scans");
    assert!(found.is_empty(), "{}", found.join("\n"));
}
