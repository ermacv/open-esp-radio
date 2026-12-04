#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "test code: a test may panic"
)]
//! Test code of `tools/` and `hil/` is hermetic (`CLAUDE.md` **Tests**): a
//! scan of every test region for the marks of a file the test creates,
//! process-wide state, real time, an external program and the network; of
//! production code for a path that exists for tests (`cfg(test)`); and of
//! the manifests for a `tempfile` development dependency (`README.md`,
//! Hermetic tests).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// What a mark shows a test may do that a hermetic test does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// It creates a file, a temporary one included.
    File,
    /// It changes process-wide state: the environment, the current
    /// directory, a static.
    ProcessState,
    /// Its verdict waits for real time.
    RealTime,
    /// It starts a program that is neither the package's own binary nor
    /// one of the pinned toolchain.
    Program,
    /// It reaches the network.
    Network,
    /// Production code holds a path that exists for tests.
    TestPath,
}

/// A mark the scan finds, by the name it reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Mark(&'static str);

/// The identifiers that are a mark wherever they stand in test code.
const WORDS: &[(&str, Kind)] = &[
    ("tempfile", Kind::File),
    ("NamedTempFile", Kind::File),
    ("TempDir", Kind::File),
    ("CARGO_TARGET_TMPDIR", Kind::File),
    ("OpenOptions", Kind::File),
    ("set_var", Kind::ProcessState),
    ("remove_var", Kind::ProcessState),
    ("set_current_dir", Kind::ProcessState),
    ("recv_timeout", Kind::RealTime),
    ("park_timeout", Kind::RealTime),
    ("wait_timeout", Kind::RealTime),
    ("wait_timeout_while", Kind::RealTime),
    ("TcpListener", Kind::Network),
    ("TcpStream", Kind::Network),
    ("UdpSocket", Kind::Network),
];

/// The paths that are a mark in test code, `Owner::name` by a path's last
/// two segments.
const PATHS: &[(&str, Kind)] = &[
    ("fs::write", Kind::File),
    ("fs::create_dir", Kind::File),
    ("fs::create_dir_all", Kind::File),
    ("fs::copy", Kind::File),
    ("fs::rename", Kind::File),
    ("fs::remove_file", Kind::File),
    ("fs::remove_dir", Kind::File),
    ("fs::remove_dir_all", Kind::File),
    ("fs::set_permissions", Kind::File),
    ("fs::symlink", Kind::File),
    ("fs::hard_link", Kind::File),
    ("File::create", Kind::File),
    ("File::create_new", Kind::File),
    ("thread::sleep", Kind::RealTime),
    ("Instant::now", Kind::RealTime),
    ("SystemTime::now", Kind::RealTime),
    ("Command::new", Kind::Program),
    ("Program::new", Kind::Program),
    ("UnixListener::bind", Kind::Network),
    ("UnixStream::connect", Kind::Network),
    ("UnixDatagram::bind", Kind::Network),
];

/// Whether the arguments `started` of a program's start name the
/// package's own binary (`env!("CARGO_BIN_EXE_…")`, the running test's
/// executable) or a program of the pinned toolchain (`env!("CARGO")`,
/// `oer_tools_repository_toolchain`).
fn own_or_pinned(started: TokenStream) -> bool {
    started.into_iter().any(|token| match token {
        TokenTree::Ident(word) => {
            let word = word.to_string();
            word == "current_exe" || word.contains("toolchain")
        }
        TokenTree::Literal(literal) => {
            let text = literal.to_string();
            text.starts_with("\"CARGO") || text == "\"/proc/self/exe\""
        }
        TokenTree::Group(group) => own_or_pinned(group.stream()),
        TokenTree::Punct(_) => false,
    })
}

/// The types whose static is shared state: a lock, a cell, an atomic.
const SHARED: &[&str] = &[
    "Mutex",
    "RwLock",
    "OnceLock",
    "OnceCell",
    "LazyLock",
    "Lazy",
    "Cell",
    "RefCell",
    "UnsafeCell",
    "Condvar",
];

/// The kind of a mark.
fn kind(mark: Mark) -> Kind {
    let Mark(name) = mark;
    if let Some((_, kind)) = WORDS.iter().find(|(word, _)| *word == name) {
        return *kind;
    }
    if let Some((_, kind)) = PATHS.iter().find(|(path, _)| *path == name) {
        return *kind;
    }
    match name {
        "static" => Kind::ProcessState,
        _ => Kind::TestPath,
    }
}

/// The files a scan reads: the checkout, or a tree held in memory.
trait Tree {
    fn read(&self, path: &Path) -> Option<String>;
    /// The entries of the directory `path`, sorted; none where it is
    /// missing.
    fn entries(&self, path: &Path) -> Vec<PathBuf>;
    fn is_file(&self, path: &Path) -> bool {
        self.read(path).is_some()
    }
}

/// The checkout, read only.
struct Checkout;

impl Tree for Checkout {
    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn entries(&self, path: &Path) -> Vec<PathBuf> {
        let mut entries = std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect::<Vec<_>>();
        entries.sort();
        entries
    }
}

/// A tree of files held in memory, by path.
struct Synthetic(BTreeMap<PathBuf, String>);

impl Synthetic {
    fn of(files: &[(&str, &str)]) -> Self {
        Self(
            files
                .iter()
                .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
                .collect(),
        )
    }
}

impl Tree for Synthetic {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.get(path).cloned()
    }

    fn entries(&self, path: &Path) -> Vec<PathBuf> {
        self.0
            .keys()
            .filter_map(|file| {
                let rest = file.strip_prefix(path).ok()?;
                let first = rest.components().next()?;
                Some(path.join(first))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// What a scan found: each mark in each file with its count, and the files
/// it could not read.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    marks: BTreeMap<(String, Mark), usize>,
    unreadable: BTreeSet<String>,
}

impl Found {
    fn mark(&mut self, file: &Path, mark: Mark) {
        *self
            .marks
            .entry((file.to_string_lossy().into_owned(), mark))
            .or_default() += 1;
    }
}

/// Whether a walked region is production code or test code.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
    Production,
    Test,
}

/// Where a walked module body is: a file's top, whose `#[path]` is relative
/// to the file's own directory, or an inline module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    FileTop,
    Inline,
}

/// What an attribute's `cfg` says of tests.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// It names no test.
    None,
    /// Only for tests: `cfg(test)`, `cfg(all(test, …))`.
    Test,
    /// For tests and another configuration: `cfg(any(test, …))`, the same
    /// code in production under it, so production code.
    Support,
    /// Production but in tests: `not(test)` anywhere in it.
    NotTest,
}

fn mentions(tokens: TokenStream, word: &str) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ident == word,
        TokenTree::Group(group) => mentions(group.stream(), word),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

/// Whether `not(test)` stands anywhere in `tokens`.
fn negates_test(tokens: TokenStream) -> bool {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    tokens.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Ident(not) if not == "not" => matches!(
            tokens.get(at + 1),
            Some(TokenTree::Group(inner)) if mentions(inner.stream(), "test")
        ),
        TokenTree::Group(group) => negates_test(group.stream()),
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

/// What the outer attribute `attribute` gates.
fn gate(attribute: &TokenStream) -> Gate {
    let mut tokens = attribute.clone().into_iter();
    let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
        (tokens.next(), tokens.next())
    else {
        return Gate::None;
    };
    if name != "cfg" || !mentions(arguments.stream(), "test") {
        return Gate::None;
    }
    if negates_test(arguments.stream()) {
        return Gate::NotTest;
    }
    let mut predicate = arguments.stream().into_iter();
    match (predicate.next(), predicate.next()) {
        (Some(TokenTree::Ident(test)), None) if test == "test" => Gate::Test,
        (Some(TokenTree::Ident(any)), Some(TokenTree::Group(_))) if any == "any" => Gate::Support,
        _ => Gate::Test,
    }
}

/// Whether the outer attribute is `#[test]`.
fn test_attribute(attribute: &TokenStream) -> bool {
    let mut tokens = attribute.clone().into_iter();
    matches!(
        (tokens.next(), tokens.next()),
        (Some(TokenTree::Ident(test)), None) if test == "test"
    )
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

/// The marks at `tokens[at]` in test code.
fn test_marks(tokens: &[TokenTree], at: usize, file: &Path, found: &mut Found) {
    let Some(token) = tokens.get(at) else {
        return;
    };
    match token {
        TokenTree::Ident(word) => {
            let word = word.to_string();
            if let Some((name, _)) = WORDS.iter().find(|(name, _)| *name == word) {
                found.mark(file, Mark(name));
            }
            let owner = match (
                at.checked_sub(3).and_then(|at| tokens.get(at)),
                at.checked_sub(2).and_then(|at| tokens.get(at)),
                at.checked_sub(1).and_then(|at| tokens.get(at)),
            ) {
                (
                    Some(TokenTree::Ident(owner)),
                    Some(TokenTree::Punct(first)),
                    Some(TokenTree::Punct(second)),
                ) if first.as_char() == ':' && second.as_char() == ':' => Some(owner.to_string()),
                _ => None,
            };
            if let Some((path, kind)) = owner.and_then(|owner| {
                PATHS.iter().find(|(path, _)| {
                    path.split_once("::") == Some((owner.as_str(), word.as_str()))
                })
            }) {
                let own_or_pinned = matches!(
                    tokens.get(at + 1),
                    Some(TokenTree::Group(started)) if own_or_pinned(started.stream())
                );
                // `clap::Command` describes a command line; it starts nothing.
                let clap = matches!(
                    at.checked_sub(6).and_then(|at| tokens.get(at)),
                    Some(TokenTree::Ident(clap)) if clap == "clap"
                );
                if !(*kind == Kind::Program && (own_or_pinned || clap)) {
                    found.mark(file, Mark(path));
                }
            }
            if word == "static" && shared_static(tokens, at) {
                found.mark(file, Mark("static"));
            }
        }
        TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => {}
    }
}

/// Whether the `static` at `tokens[at]` is an item whose value is shared
/// state (`static mut`, a lock, a cell, an atomic), not a lifetime.
fn shared_static(tokens: &[TokenTree], at: usize) -> bool {
    if let Some(TokenTree::Punct(quote)) = at.checked_sub(1).and_then(|at| tokens.get(at))
        && quote.as_char() == '\''
    {
        return false;
    }
    tokens
        .iter()
        .skip(at + 1)
        .take_while(
            |token| !matches!(token, TokenTree::Punct(end) if matches!(end.as_char(), '=' | ';')),
        )
        .any(|token| match token {
            TokenTree::Ident(word) => {
                let word = word.to_string();
                word == "mut" || word.starts_with("Atomic") || SHARED.contains(&word.as_str())
            }
            TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => false,
        })
}

/// Whether `tokens[at]` begins `cfg!(…test…)` in production code.
fn cfg_macro_of_test(tokens: &[TokenTree], at: usize) -> bool {
    matches!(
        (tokens.get(at), tokens.get(at + 1), tokens.get(at + 2)),
        (
            Some(TokenTree::Ident(cfg)),
            Some(TokenTree::Punct(bang)),
            Some(TokenTree::Group(predicate)),
        ) if cfg == "cfg" && bang.as_char() == '!' && mentions(predicate.stream(), "test")
    )
}

/// The end (exclusive) of the item that begins at `tokens[start]`: past its
/// first brace body or its `;`.
fn item_end(tokens: &[TokenTree], start: usize) -> usize {
    let mut at = start;
    while let Some(token) = tokens.get(at) {
        at += 1;
        match token {
            TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => return at,
            TokenTree::Punct(end) if end.as_char() == ';' => return at,
            TokenTree::Group(_)
            | TokenTree::Punct(_)
            | TokenTree::Ident(_)
            | TokenTree::Literal(_) => {}
        }
    }
    at
}

/// A walk of one crate's modules.
struct Walk<'a, T: Tree> {
    tree: &'a T,
    root: &'a Path,
    found: &'a mut Found,
}

impl<T: Tree> Walk<'_, T> {
    fn relative(&self, file: &Path) -> PathBuf {
        file.strip_prefix(self.root).unwrap_or(file).to_path_buf()
    }

    /// Walk the tokens of one module body in `region`.
    fn body(
        &mut self,
        tokens: TokenStream,
        directory: &Path,
        file: &Path,
        nesting: Nesting,
        region: Region,
    ) {
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        let relative = self.relative(file);
        let mut index = 0;
        let mut attributes = Vec::new();
        while let Some(token) = tokens.get(index) {
            match token {
                TokenTree::Punct(hash) if hash.as_char() == '#' => {
                    if let Some(TokenTree::Group(attribute)) = tokens.get(index + 1)
                        && attribute.delimiter() == Delimiter::Bracket
                    {
                        attributes.push(attribute.stream());
                        index += 2;
                        continue;
                    }
                }
                // A visibility keeps the item's attributes: `#[cfg(test)] pub mod`.
                TokenTree::Ident(word) if word == "pub" => {
                    index += 1;
                    if let Some(TokenTree::Group(scope)) = tokens.get(index)
                        && scope.delimiter() == Delimiter::Parenthesis
                    {
                        index += 1;
                    }
                    continue;
                }
                TokenTree::Ident(_)
                | TokenTree::Punct(_)
                | TokenTree::Group(_)
                | TokenTree::Literal(_) => {}
            }
            let gates = attributes.iter().map(gate).collect::<Vec<_>>();
            let tested = gates.contains(&Gate::Test);
            if region == Region::Production && gates.contains(&Gate::NotTest) {
                self.found.mark(&relative, Mark("cfg(not(test))"));
            }
            if let TokenTree::Ident(word) = token
                && word == "mod"
            {
                let path = attributes.iter().find_map(path_attribute);
                attributes.clear();
                let inner = if tested { Region::Test } else { region };
                let (name, body) = (tokens.get(index + 1), tokens.get(index + 2));
                let (Some(TokenTree::Ident(name)), Some(body)) = (name, body) else {
                    index += 1;
                    continue;
                };
                index += 3;
                match body {
                    TokenTree::Group(inline) if inline.delimiter() == Delimiter::Brace => {
                        self.body(
                            inline.stream(),
                            &directory.join(name.to_string()),
                            file,
                            Nesting::Inline,
                            inner,
                        );
                    }
                    TokenTree::Group(_)
                    | TokenTree::Ident(_)
                    | TokenTree::Punct(_)
                    | TokenTree::Literal(_) => {
                        let child = match path {
                            Some(path) if nesting == Nesting::FileTop => {
                                file.parent().unwrap_or(directory).join(path)
                            }
                            Some(path) => directory.join(path),
                            None if self.tree.is_file(&directory.join(format!("{name}.rs"))) => {
                                directory.join(format!("{name}.rs"))
                            }
                            None => directory.join(name.to_string()).join("mod.rs"),
                        };
                        self.file(&child, inner);
                    }
                }
                continue;
            }
            let test_item = attributes.iter().any(test_attribute);
            attributes.clear();
            if region == Region::Production && (tested || test_item) {
                if gates.contains(&Gate::Test) {
                    self.found.mark(&relative, Mark("cfg(test) item"));
                }
                let end = item_end(&tokens, index);
                let item = tokens
                    .get(index..end)
                    .unwrap_or_default()
                    .iter()
                    .cloned()
                    .collect::<TokenStream>();
                self.body(item, directory, file, Nesting::Inline, Region::Test);
                index = end;
                continue;
            }
            match region {
                Region::Test => test_marks(&tokens, index, &relative, self.found),
                Region::Production => {
                    if cfg_macro_of_test(&tokens, index) {
                        self.found.mark(&relative, Mark("cfg!(test)"));
                    }
                }
            }
            if let TokenTree::Group(group) = token {
                self.body(group.stream(), directory, file, Nesting::Inline, region);
            }
            index += 1;
        }
    }

    /// Walk a module file: `lib.rs`, `main.rs` and `mod.rs` own their
    /// directory; another file `name.rs` owns `name/`.
    fn file(&mut self, file: &Path, region: Region) {
        let tokens = self
            .tree
            .read(file)
            .and_then(|source| source.parse::<TokenStream>().ok());
        let (Some(tokens), Some(stem), Some(parent)) = (tokens, file.file_stem(), file.parent())
        else {
            // A module the scan cannot read is reported, never skipped.
            let relative = self.relative(file).to_string_lossy().into_owned();
            self.found.unreadable.insert(relative);
            return;
        };
        let stem = stem.to_string_lossy();
        let directory = if ["lib", "mod", "main"].contains(&stem.as_ref()) {
            parent.to_path_buf()
        } else {
            parent.join(stem.as_ref())
        };
        self.body(tokens, &directory, file, Nesting::FileTop, region);
    }

    /// Walk a crate root, which owns its directory whatever its name.
    fn crate_root(&mut self, file: &Path, region: Region) {
        let tokens = self
            .tree
            .read(file)
            .and_then(|source| source.parse::<TokenStream>().ok());
        let (Some(tokens), Some(parent)) = (tokens, file.parent()) else {
            let relative = self.relative(file).to_string_lossy().into_owned();
            self.found.unreadable.insert(relative);
            return;
        };
        self.body(tokens, parent, file, Nesting::FileTop, region);
    }
}

/// The `.rs` roots of a target directory: its files and its directories'
/// `main.rs`.
fn target_roots(tree: &impl Tree, directory: &Path) -> Vec<PathBuf> {
    tree.entries(directory)
        .into_iter()
        .filter_map(|entry| {
            if entry.extension().is_some_and(|extension| extension == "rs") {
                Some(entry)
            } else {
                let main = entry.join("main.rs");
                tree.is_file(&main).then_some(main)
            }
        })
        .collect()
}

fn manifest_paths<'m>(manifest: &'m toml::Value, table: &str) -> impl Iterator<Item = &'m str> {
    manifest
        .get(table)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|target| target.get("path").and_then(toml::Value::as_str))
}

/// The production and test roots of the package in `directory`.
fn package_roots(
    tree: &impl Tree,
    directory: &Path,
    manifest: &toml::Value,
) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
    let mut production = BTreeSet::new();
    let library = manifest
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    production.insert(directory.join(library));
    production.insert(directory.join("src/main.rs"));
    production.extend(target_roots(tree, &directory.join("src/bin")));
    production.extend(manifest_paths(manifest, "bin").map(|path| directory.join(path)));
    let build = manifest
        .get("package")
        .and_then(|package| package.get("build"))
        .and_then(toml::Value::as_str)
        .unwrap_or("build.rs");
    production.insert(directory.join(build));
    production.retain(|root| tree.is_file(root));
    let mut tests = BTreeSet::new();
    for kind in ["tests", "benches"] {
        tests.extend(target_roots(tree, &directory.join(kind)));
    }
    for table in ["test", "bench"] {
        tests.extend(manifest_paths(manifest, table).map(|path| directory.join(path)));
    }
    tests.retain(|root| tree.is_file(root) && !production.contains(root));
    (production, tests)
}

/// The packages under `scopes`, by path: the workspace's members and the
/// packages it excludes.
fn members(tree: &impl Tree, root: &Path, scopes: &[&str]) -> BTreeMap<String, toml::Value> {
    let workspace: toml::Value = toml::from_str(
        &tree
            .read(&root.join("Cargo.toml"))
            .expect("the workspace manifest"),
    )
    .expect("a valid workspace manifest");
    ["members", "exclude"]
        .into_iter()
        .filter_map(|list| workspace.get("workspace")?.get(list))
        .filter_map(toml::Value::as_array)
        .flatten()
        .filter_map(toml::Value::as_str)
        .filter(|path| scopes.iter().any(|scope| path.starts_with(scope)))
        .map(|path| {
            let manifest = tree
                .read(&root.join(path).join("Cargo.toml"))
                .expect("a member's manifest");
            (
                path.to_owned(),
                toml::from_str(&manifest).expect("a valid member manifest"),
            )
        })
        .collect()
}

/// Every mark in the test code and production code of the members under
/// `scopes`.
fn scan(tree: &impl Tree, root: &Path, scopes: &[&str]) -> Found {
    let mut found = Found::default();
    for (path, manifest) in members(tree, root, scopes) {
        let directory = root.join(&path);
        let (production, tests) = package_roots(tree, &directory, &manifest);
        let mut walk = Walk {
            tree,
            root,
            found: &mut found,
        };
        for file in production {
            walk.crate_root(&file, Region::Production);
        }
        for file in tests {
            walk.crate_root(&file, Region::Test);
        }
    }
    found
}

/// The members under `scopes` with `tempfile` among their development
/// dependencies, a target's included.
fn tempfile_dev_dependencies(tree: &impl Tree, root: &Path, scopes: &[&str]) -> BTreeSet<String> {
    members(tree, root, scopes)
        .into_iter()
        .filter(|(_, manifest)| {
            let targets = manifest
                .get("target")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(|targets| targets.values());
            std::iter::once(manifest)
                .chain(targets)
                .filter_map(|table| table.get("dev-dependencies"))
                .any(|dependencies| dependencies.get("tempfile").is_some())
        })
        .map(|(path, _)| path)
        .collect()
}

/// The roots whose test code the scan holds.
const SCOPES: &[&str] = &["tools/", "hil/"];

/// A site the tree still has against the rule: its file, its mark and
/// their count, the group of work it belongs to and the step that removes
/// it, or why it stays.
type Exception = (&'static str, &'static str, usize, &'static str);

/// Every site against the rule, each with what removes it. A new site, a
/// higher or lower count and an entry whose site is gone all fail, so the
/// list only shrinks.
const EXCEPTIONS: &[Exception] = &[
    (
        "hil/scenarios/wifi-access-point/src/main.rs",
        "thread::sleep",
        1,
        "hil (b): the scenarios' tests on values and the virtual clock",
    ),
    (
        "hil/scenarios/wifi-load/src/profile.rs",
        "fs::write",
        1,
        "hil (b): the scenarios' tests on values and the virtual clock",
    ),
    (
        "hil/scenarios/wifi-load/src/profile.rs",
        "tempfile",
        1,
        "hil (b): the scenarios' tests on values and the virtual clock",
    ),
    (
        "hil/scenarios/wifi-load/tests/peer_link.rs",
        "Command::new",
        3,
        "stays: the vendor UDP receiver's link test (CLAUDE.md Tests)",
    ),
    (
        "hil/scenarios/wifi-load/tests/peer_link.rs",
        "tempfile",
        1,
        "stays: the vendor UDP receiver's link test (CLAUDE.md Tests)",
    ),
    (
        "hil/scenarios/wifi-station/src/main.rs",
        "thread::sleep",
        1,
        "hil (b): the scenarios' tests on values and the virtual clock",
    ),
    (
        "tools/analysis/blobray-application/src/in_process.rs",
        "Instant::now",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/blobray-application/src/library/queries/tests.rs",
        "Instant::now",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/chip_facts.rs",
        "TempDir",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/chip_facts.rs",
        "fs::create_dir_all",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/chip_facts.rs",
        "fs::write",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/chip_facts.rs",
        "tempfile",
        4,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/main.rs",
        "Instant::now",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/main.rs",
        "fs::write",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/src/main.rs",
        "tempfile",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/analysis.rs",
        "Instant::now",
        3,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/callers.rs",
        "fs::write",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/callers.rs",
        "tempfile",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/data.rs",
        "Instant::now",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/flags.rs",
        "fs::write",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/flags.rs",
        "tempfile",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/inventory.rs",
        "Instant::now",
        3,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/read_uses.rs",
        "Command::new",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/read_uses.rs",
        "fs::write",
        4,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/cli/tests/read_uses.rs",
        "tempfile",
        3,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/riscv-analysis/src/values.rs",
        "cfg(test) item",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/riscv-decode/tests/llvm_reference.rs",
        "Command::new",
        2,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/riscv-decode/tests/llvm_reference.rs",
        "fs::write",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/analysis/riscv-decode/tests/llvm_reference.rs",
        "tempfile",
        1,
        "analysis, after tasks/h041",
    ),
    (
        "tools/chip/profile/src/lib.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/lib.rs",
        "fs::create_dir_all",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/lib.rs",
        "fs::write",
        9,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/lib.rs",
        "tempfile",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/policy.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/policy.rs",
        "fs::write",
        10,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/chip/profile/src/policy.rs",
        "tempfile",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "Command::new",
        1,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "Instant::now",
        2,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "fs::rename",
        1,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "fs::write",
        1,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "tempfile",
        1,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/hil/cli/tests/ending.rs",
        "thread::sleep",
        3,
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/image/build/src/around/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/around/tests.rs",
        "fs::remove_file",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/around/tests.rs",
        "fs::write",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/around/tests.rs",
        "tempfile",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/compiler.rs",
        "Command::new",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/compiler.rs",
        "Program::new",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/compiler.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/compiler.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/critical_section.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/critical_section.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/critical_section.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/partition_table/tests.rs",
        "NamedTempFile",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/partition_table/tests.rs",
        "fs::write",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/partition_table/tests.rs",
        "tempfile",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/tests.rs",
        "NamedTempFile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/tests.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/encode/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/catalog.rs",
        "fs::create_dir_all",
        10,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/catalog.rs",
        "fs::remove_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/catalog.rs",
        "fs::remove_file",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/catalog.rs",
        "fs::write",
        24,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/catalog.rs",
        "tempfile",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/mod.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/mod.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/esp_idf/mod.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/exclusion/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/images.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/images.rs",
        "fs::create_dir_all",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/images.rs",
        "fs::write",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/images.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::copy",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::create_dir",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::create_dir_all",
        6,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::hard_link",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::remove_file",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "fs::write",
        11,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/large_values/tests.rs",
        "tempfile",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/lib.rs",
        "cfg(test) item",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/probe.rs",
        "Program::new",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/probe.rs",
        "fs::write",
        7,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/probe.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/sizes/compare/tests.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/sizes/compare/tests.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/sizes/compare/tests.rs",
        "fs::write",
        7,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/sizes/compare/tests.rs",
        "tempfile",
        6,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/staged/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/staged/tests.rs",
        "fs::write",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/staged/tests.rs",
        "tempfile",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/strict.rs",
        "Program::new",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/strict.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/strict.rs",
        "fs::write",
        6,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/strict.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/tests.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/tests.rs",
        "fs::write",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/src/tests.rs",
        "tempfile",
        14,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/tests/payload.rs",
        "fs::write",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/build/tests/payload.rs",
        "tempfile",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/bundle/src/tests.rs",
        "fs::create_dir_all",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/bundle/src/tests.rs",
        "fs::write",
        10,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/bundle/src/tests.rs",
        "tempfile",
        11,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/copies/tests.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/copies/tests.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/critical_section/tests.rs",
        "Command::new",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/critical_section/tests.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/critical_section/tests.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/interrupts.rs",
        "cfg(test) item",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/strict/fingerprint.rs",
        "fs::remove_file",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/strict/fingerprint.rs",
        "fs::write",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/strict/fingerprint.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/strict/tests.rs",
        "fs::write",
        6,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/strict/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/tests.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/tests.rs",
        "fs::create_dir_all",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/tests.rs",
        "fs::write",
        16,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/linker/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/panics/tests.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/panics/tests.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/placement/tests.rs",
        "fs::write",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/placement/tests.rs",
        "tempfile",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/sizes/types.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/sizes/types.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack.rs",
        "cfg(test) item",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/contract.rs",
        "cfg(test) item",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/handoff_tests.rs",
        "NamedTempFile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/handoff_tests.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/handoff_tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/tests.rs",
        "TempDir",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/tests.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/tests.rs",
        "fs::create_dir_all",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/tests.rs",
        "fs::write",
        11,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/src/stack/tests.rs",
        "tempfile",
        8,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/tests/dwarf_aranges.rs",
        "Command::new",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/tests/dwarf_aranges.rs",
        "fs::copy",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/tests/dwarf_aranges.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/tests/irq_stack_layout.rs",
        "fs::write",
        7,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks/tests/irq_stack_layout.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/cli/src/image.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/cli/src/image.rs",
        "fs::create_dir_all",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/cli/src/image.rs",
        "fs::write",
        5,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/cli/src/image.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/esp-idf/src/lib.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/esp-idf/src/lib.rs",
        "fs::create_dir_all",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/esp-idf/src/lib.rs",
        "fs::write",
        19,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/esp-idf/src/lib.rs",
        "tempfile",
        6,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/large-values/tests/compiler.rs",
        "Command::new",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/large-values/tests/compiler.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/large-values/tests/compiler.rs",
        "tempfile",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/dwarf/locations.rs",
        "cfg(test) item",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests.rs",
        "Command::new",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests.rs",
        "fs::write",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests/compiled_frames.rs",
        "Command::new",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/tests/compiled_frames.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/trap_exit_tests.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack/src/trap_exit_tests.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/lab/fixture/src/admission.rs",
        "cfg(test) item",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "fs::remove_file",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "fs::rename",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "fs::set_permissions",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "fs::symlink",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "fs::write",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/launcher.rs",
        "tempfile",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/prepare.rs",
        "fs::set_permissions",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/prepare.rs",
        "fs::write",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/prepare.rs",
        "tempfile",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "OpenOptions",
        2,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "TempDir",
        3,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::copy",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::create_dir",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::create_dir_all",
        3,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::remove_dir",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::remove_dir_all",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::remove_file",
        10,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::set_permissions",
        25,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::symlink",
        7,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "fs::write",
        16,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "static",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/tests.rs",
        "tempfile",
        29,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/transaction.rs",
        "cfg(test) item",
        2,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/transaction.rs",
        "fs::create_dir_all",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/transaction.rs",
        "fs::set_permissions",
        2,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/fixture/src/transaction.rs",
        "fs::write",
        1,
        "lab (c), #1644: the fixture on the file system seam",
    ),
    (
        "tools/lab/model/src/convert.rs",
        "cfg(test) item",
        1,
        "lab: the helper into the test module",
    ),
    (
        "tools/lab/service/src/service.rs",
        "cfg(test) item",
        5,
        "lab, a candidate task: the recovery's `published` hook a value the service's caller passes, a closed enum (none in production, a recorder in tests)",
    ),
    (
        "tools/os/process/src/grace.rs",
        "cfg(test) item",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/lock/tests.rs",
        "OpenOptions",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/lock/tests.rs",
        "fs::remove_file",
        3,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/lock/tests.rs",
        "fs::rename",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/lock/tests.rs",
        "fs::write",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/lock/tests.rs",
        "tempfile",
        8,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "Instant::now",
        12,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "fs::rename",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "fs::write",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "recv_timeout",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "tempfile",
        6,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/owned/tests.rs",
        "thread::sleep",
        11,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/src/proc.rs",
        "cfg(test) item",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/lock.rs",
        "OpenOptions",
        2,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/lock.rs",
        "tempfile",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "Command::new",
        2,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "Instant::now",
        23,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "Program::new",
        4,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "fs::rename",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "fs::write",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "tempfile",
        1,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/os/process/tests/stub.rs",
        "thread::sleep",
        12,
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "TempDir",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "cfg(test) item",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "fs::create_dir",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "fs::create_dir_all",
        5,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "fs::remove_file",
        3,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "fs::write",
        6,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts.rs",
        "tempfile",
        6,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts/project.rs",
        "TempDir",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/artifacts/project.rs",
        "tempfile",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/lib.rs",
        "fs::create_dir_all",
        2,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/lib.rs",
        "fs::write",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/pins/artifacts/src/lib.rs",
        "tempfile",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/registers/generate/src/checks/inventory/uses/tests.rs",
        "tempfile",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/host.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/host.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/signatures/cases.rs",
        "cfg(test) item",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/signatures/headers.rs",
        "cfg(test) item",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/signatures/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/generate/src/signatures/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_model/topology.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_model/topology.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_render/tests.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_render/tests.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_render/tests.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_render/tests.rs",
        "fs::write",
        7,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/chip_render/tests.rs",
        "tempfile",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/descriptions.rs",
        "fs::create_dir_all",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/descriptions.rs",
        "fs::write",
        3,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/descriptions.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/layouts/tests.rs",
        "fs::create_dir",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/layouts/tests.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/src/layouts/tests.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_model.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_model.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_model.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_model.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_model/controls.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_policy.rs",
        "TempDir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_policy.rs",
        "fs::create_dir_all",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_policy.rs",
        "fs::write",
        4,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model/tests/chip_policy.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/regulatory/generate/src/render.rs",
        "Command::new",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/regulatory/generate/src/render.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/regulatory/generate/src/render.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/repository/checkout/src/checkout.rs",
        "fs::create_dir_all",
        2,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/repository/checkout/src/checkout.rs",
        "fs::write",
        2,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/repository/checkout/src/checkout.rs",
        "tempfile",
        2,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/repository/toolchain/src/tests.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/repository/toolchain/src/tests.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/layers/tests/instructions.rs",
        "fs::create_dir_all",
        3,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/instructions.rs",
        "fs::write",
        7,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/instructions.rs",
        "tempfile",
        3,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/layers.rs",
        "Command::new",
        1,
        "stays: the pinned rustc's cfg set is the subject; resolved by path after tasks/h042",
    ),
    (
        "tools/test/layers/tests/layers.rs",
        "fs::create_dir_all",
        5,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/layers.rs",
        "fs::write",
        16,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/layers.rs",
        "tempfile",
        9,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/platform_crates.rs",
        "fs::create_dir_all",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/platform_crates.rs",
        "fs::write",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/platform_crates.rs",
        "tempfile",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "TempDir",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "fs::create_dir_all",
        2,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "fs::remove_file",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "fs::rename",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "fs::write",
        4,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/sync_impls.rs",
        "tempfile",
        2,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/terminal_sites.rs",
        "fs::create_dir_all",
        2,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/terminal_sites.rs",
        "fs::remove_file",
        1,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/terminal_sites.rs",
        "fs::write",
        13,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/layers/tests/terminal_sites.rs",
        "tempfile",
        2,
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/ui-cases/src/lib.rs",
        "fs::write",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/ui-cases/src/lib.rs",
        "tempfile",
        2,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/ui-cases/tests/chip.rs",
        "Command::new",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/ui-cases/tests/chip.rs",
        "fs::create_dir",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/ui-cases/tests/chip.rs",
        "fs::write",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/ui-cases/tests/chip.rs",
        "tempfile",
        1,
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/vendor/provenance/src/registry/tests.rs",
        "fs::create_dir",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/vendor/provenance/src/registry/tests.rs",
        "fs::create_dir_all",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/vendor/provenance/src/registry/tests.rs",
        "fs::rename",
        1,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/vendor/provenance/src/registry/tests.rs",
        "fs::write",
        6,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/vendor/provenance/src/registry/tests.rs",
        "tempfile",
        5,
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
];

/// The members with `tempfile` among their development dependencies, each
/// with the step that removes it.
const TEMPFILE_DEV_DEPENDENCIES: &[(&str, &str)] = &[
    (
        "hil/scenarios/wifi-load",
        "stays: the vendor UDP receiver's link test (CLAUDE.md Tests); `profile.rs`'s test is hil (b)",
    ),
    ("tools/analysis/cli", "analysis, after tasks/h041"),
    ("tools/analysis/riscv-decode", "analysis, after tasks/h041"),
    (
        "tools/chip/profile",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/hil/cli",
        "hil (b): the link's and the harness's clock a value; the own binary's roles without files",
    ),
    (
        "tools/image/bundle",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/checks",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/cli",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/esp-idf",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/large-values",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/image/stack",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/os/process",
        "os/process, after tasks/h039: the own binary's roles without files",
    ),
    (
        "tools/pins/artifacts",
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/registers/generate",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/registers/model",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/regulatory/generate",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/repository/checkout",
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
    (
        "tools/repository/toolchain",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/test/layers",
        "test/layers, a step of its own: the layer tests read through a tree value, as hermetic_tests.rs does",
    ),
    (
        "tools/test/ui-cases",
        "toolchain, image and registers, after tasks/h042",
    ),
    (
        "tools/vendor/provenance",
        "group (e), after tasks/h042: pins, vendor and repository read through a value the caller passes",
    ),
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repository root")
}

/// The differences between what a scan found and `known`, each a line.
fn differences(found: &Found, known: &[Exception]) -> Vec<String> {
    let known = known
        .iter()
        .map(|(file, mark, count, _)| ((String::from(*file), *mark), *count))
        .collect::<BTreeMap<_, _>>();
    let found = found
        .marks
        .iter()
        .map(|((file, Mark(mark)), count)| ((file.clone(), *mark), *count))
        .collect::<BTreeMap<_, _>>();
    let mut lines = Vec::new();
    for ((file, mark), count) in &found {
        match known.get(&(file.clone(), *mark)) {
            Some(listed) if listed == count => {}
            Some(listed) => lines.push(format!("{file}: {mark} {count}, listed {listed}")),
            None => lines.push(format!(
                "{file}: {mark} {count}, new ({:?})",
                kind(Mark(mark))
            )),
        }
    }
    for ((file, mark), count) in &known {
        if !found.contains_key(&(file.clone(), *mark)) {
            lines.push(format!("{file}: {mark} {count}, listed but gone"));
        }
    }
    lines
}

#[test]
fn test_code_creates_no_file_and_reaches_no_shared_state_time_program_or_network() {
    let root = root();
    let found = scan(&Checkout, &root, SCOPES);
    assert!(
        found.unreadable.is_empty(),
        "modules the scan cannot read: {:?}",
        found.unreadable
    );
    let differences = differences(&found, EXCEPTIONS);
    assert!(
        differences.is_empty(),
        "test code against CLAUDE.md Tests (tools/test/layers/README.md, Hermetic tests):\n{}",
        differences.join("\n")
    );
}

#[test]
fn no_member_takes_tempfile_for_its_tests_but_a_listed_one() {
    let root = root();
    let found = tempfile_dev_dependencies(&Checkout, &root, SCOPES);
    let listed = TEMPFILE_DEV_DEPENDENCIES
        .iter()
        .map(|(path, _)| String::from(*path))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        found, listed,
        "tempfile development dependencies (tools/test/layers/README.md, Hermetic tests)"
    );
}

#[test]
fn every_exception_names_its_group_and_step() {
    for (file, mark, count, step) in EXCEPTIONS {
        assert!(*count > 0 && !step.is_empty(), "{file}: {mark}");
    }
    for (path, step) in TEMPFILE_DEV_DEPENDENCIES {
        assert!(!step.is_empty(), "{path}");
    }
}

/// A workspace of one member, `tools/a`, with `files` beside its manifest.
fn workspace(manifest: &str, files: &[(&str, &str)]) -> Synthetic {
    let tree = [
        (
            "/w/Cargo.toml",
            "[workspace]\nmembers = [\"tools/a\"]\nexclude = [\"portable/b\"]\n",
        ),
        (
            "/w/portable/b/Cargo.toml",
            "[package]\nname = \"b\"\n[dev-dependencies]\ntempfile = \"3\"\n",
        ),
        (
            "/w/portable/b/src/lib.rs",
            "#[test] fn t() { std::fs::write(\"x\", b\"\").unwrap(); }\n",
        ),
    ];
    let manifest = format!("[package]\nname = \"a\"\n{manifest}");
    let mut owned = vec![(String::from("/w/tools/a/Cargo.toml"), manifest)];
    owned.extend(
        files
            .iter()
            .map(|(path, text)| (format!("/w/tools/a/{path}"), (*text).to_owned())),
    );
    let mut synthetic = Synthetic::of(&tree);
    synthetic.0.extend(
        owned
            .into_iter()
            .map(|(path, text)| (PathBuf::from(path), text)),
    );
    synthetic
}

fn marks(tree: &Synthetic) -> Vec<(String, &'static str)> {
    let found = scan(tree, Path::new("/w"), SCOPES);
    assert!(found.unreadable.is_empty(), "{:?}", found.unreadable);
    found
        .marks
        .into_iter()
        .flat_map(|((file, Mark(mark)), count)| std::iter::repeat_n((file, mark), count))
        .collect()
}

fn at(file: &str, mark: &'static str) -> (String, &'static str) {
    (String::from(file), mark)
}

#[test]
fn the_scan_marks_test_modules_test_items_and_test_targets_and_skips_production() {
    let tree = workspace(
        "",
        &[
            (
                "src/lib.rs",
                "mod store;\n\
                 pub fn save() { std::fs::write(\"state\", b\"\").ok(); }\n\
                 #[cfg(test)]\n\
                 mod tests {\n\
                     #[test]\n\
                     fn writes() { std::fs::write(\"x\", b\"\").unwrap(); }\n\
                 }\n\
                 #[test]\n\
                 fn sleeps() { std::thread::sleep(std::time::Duration::from_millis(1)); }\n",
            ),
            (
                "src/store.rs",
                "pub fn keep() { let _ = std::fs::File::create(\"kept\"); }\n\
                 #[cfg(test)]\n\
                 #[path = \"store_tests.rs\"]\n\
                 mod tests;\n",
            ),
            (
                "src/store_tests.rs",
                "#[test] fn t() { let directory = tempfile::tempdir(); }\n",
            ),
            (
                "tests/run.rs",
                "mod common;\n#[test] fn t() { std::env::set_var(\"A\", \"1\"); }\n",
            ),
            (
                "tests/common/mod.rs",
                "pub fn now() -> std::time::Instant { std::time::Instant::now() }\n",
            ),
        ],
    );
    assert_eq!(
        marks(&tree),
        [
            at("tools/a/src/lib.rs", "fs::write"),
            at("tools/a/src/lib.rs", "thread::sleep"),
            at("tools/a/src/store_tests.rs", "tempfile"),
            at("tools/a/tests/common/mod.rs", "Instant::now"),
            at("tools/a/tests/run.rs", "set_var"),
        ]
    );
}

#[test]
fn a_program_of_its_own_or_of_the_pinned_toolchain_is_no_mark_and_another_is() {
    let tests = "#[test] fn own() { std::process::Command::new(env!(\"CARGO_BIN_EXE_a\")); }\n\
         #[test] fn cargo() { std::process::Command::new(env!(\"CARGO\")); }\n\
         #[test] fn exe() { Command::new(std::env::current_exe().unwrap()); }\n\
         #[test] fn rustc() { Command::new(oer_tools_repository_toolchain::program(Tool::Rustc)); }\n\
         #[test] fn shell() { Command::new(\"sh\"); }\n\
         #[test] fn line() { clap::Command::new(\"tool\"); }\n\
         #[test] fn helper() { Program::new(&helper); }\n";
    let tree = workspace("", &[("tests/run.rs", tests)]);
    assert_eq!(
        marks(&tree),
        [
            at("tools/a/tests/run.rs", "Command::new"),
            at("tools/a/tests/run.rs", "Program::new"),
        ]
    );
}

#[test]
fn a_shared_static_is_a_mark_and_a_constant_or_a_lifetime_is_not() {
    let tree = workspace(
        "",
        &[(
            "tests/run.rs",
            "static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());\n\
             static COUNT: AtomicUsize = AtomicUsize::new(0);\n\
             static mut RAW: u8 = 0;\n\
             static NAMES: &[&str] = &[\"a\"];\n\
             fn name() -> &'static str { \"a\" }\n",
        )],
    );
    assert_eq!(marks(&tree), vec![at("tools/a/tests/run.rs", "static"); 3]);
}

#[test]
fn a_path_for_tests_in_production_is_a_mark_and_a_feature_gate_is_not() {
    let tree = workspace(
        "",
        &[(
            "src/lib.rs",
            "#[cfg(test)] fn only_in_tests() {}\n\
             #[cfg(not(test))] fn never_in_tests() {}\n\
             #[cfg(any(test, feature = \"test-support\"))] pub mod support { pub fn s() { std::fs::write(\"s\", b\"\").ok(); } }\n\
             #[cfg(any(test, feature = \"test-support\"))] pub use support::s;\n\
             #[cfg_attr(test, allow(clippy::unwrap_used))] fn lint() {}\n\
             pub fn notify() { if cfg!(test) { return; } }\n\
             #[cfg(test)] mod tests {}\n",
        )],
    );
    assert_eq!(
        marks(&tree),
        [
            at("tools/a/src/lib.rs", "cfg!(test)"),
            at("tools/a/src/lib.rs", "cfg(not(test))"),
            at("tools/a/src/lib.rs", "cfg(test) item"),
        ]
    );
}

#[test]
fn the_network_and_the_marks_of_each_kind_are_found_by_path_and_word() {
    let tree = workspace(
        "",
        &[(
            "tests/run.rs",
            "use std::os::unix::fs::symlink;\n\
             #[test] fn t() {\n\
                 let listener = std::net::TcpListener::bind(address);\n\
                 let unix = UnixListener::bind(path);\n\
                 let pair = UnixStream::pair();\n\
                 let answer = receiver.recv_timeout(bound);\n\
                 fs::create_dir_all(path);\n\
                 let memory = fs.create_dir(path);\n\
             }\n",
        )],
    );
    assert_eq!(
        marks(&tree),
        [
            at("tools/a/tests/run.rs", "TcpListener"),
            at("tools/a/tests/run.rs", "UnixListener::bind"),
            at("tools/a/tests/run.rs", "fs::create_dir_all"),
            at("tools/a/tests/run.rs", "fs::symlink"),
            at("tools/a/tests/run.rs", "recv_timeout"),
        ]
    );
}

#[test]
fn an_unreadable_module_is_reported_never_skipped() {
    let tree = workspace("", &[("src/lib.rs", "#[cfg(test)] mod tests;\n")]);
    let found = scan(&tree, Path::new("/w"), SCOPES);
    assert_eq!(
        found.unreadable,
        BTreeSet::from([String::from("tools/a/src/tests/mod.rs")])
    );
}

#[test]
fn a_tempfile_dev_dependency_is_found_in_a_target_table_too() {
    let tree = workspace(
        "[target.'cfg(unix)'.dev-dependencies]\ntempfile = \"3\"\n",
        &[("src/lib.rs", "")],
    );
    assert_eq!(
        tempfile_dev_dependencies(&tree, Path::new("/w"), &[""]),
        BTreeSet::from([String::from("portable/b"), String::from("tools/a")])
    );
    assert_eq!(
        tempfile_dev_dependencies(&tree, Path::new("/w"), SCOPES),
        BTreeSet::from([String::from("tools/a")])
    );
}

#[test]
fn a_listed_site_must_match_its_count_and_a_gone_one_fails() {
    let mut found = Found::default();
    found.mark(Path::new("tools/a/src/lib.rs"), Mark("tempfile"));
    found.mark(Path::new("tools/a/src/lib.rs"), Mark("tempfile"));
    assert!(differences(&found, &[("tools/a/src/lib.rs", "tempfile", 2, "step")]).is_empty());
    assert_eq!(
        differences(&found, &[("tools/a/src/lib.rs", "tempfile", 1, "step")]),
        ["tools/a/src/lib.rs: tempfile 2, listed 1"]
    );
    assert_eq!(
        differences(
            &Found::default(),
            &[("tools/a/src/lib.rs", "tempfile", 1, "step")]
        ),
        ["tools/a/src/lib.rs: tempfile 1, listed but gone"]
    );
    assert_eq!(
        differences(&found, &[]),
        ["tools/a/src/lib.rs: tempfile 2, new (File)"]
    );
}
