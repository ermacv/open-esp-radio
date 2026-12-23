#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "test code: a test may panic"
)]
//! An unsafe implementation of `Sync` or `Send` lies with its value, as every
//! block does; each is listed here by its file, its trait and its value.
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use oer_os_files::{FileSystem, Host, Kind, Memory};
use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// Every value of the repository that is shared or sent by an unsafe
/// implementation, tests and probes included: its file, the trait, the type.
/// A new one, or one in another file, is looked at. What each argues from
/// stands at its implementation.
const SHARED: &[(&str, &str, &str)] = &[
    ("portable/memory/dma/src/arena.rs", "Sync", "ArenaPlace"),
    (
        "portable/memory/hand-over/src/queue.rs",
        "Sync",
        "AffineSpscQueue",
    ),
    (
        "portable/memory/hand-over/src/request_slot.rs",
        "Sync",
        "RequestSlot",
    ),
    (
        "portable/memory/placement/src/claim_cell.rs",
        "Sync",
        "ClaimCell",
    ),
    (
        "portable/memory/placement/src/context_cell.rs",
        "Sync",
        "ContextCell",
    ),
    (
        "portable/memory/placement/src/once_value.rs",
        "Sync",
        "OnceValue",
    ),
    (
        "portable/memory/placement/src/retained.rs",
        "Sync",
        "RetainedStorage",
    ),
    (
        "portable/memory/placement/src/zeroed.rs",
        "Sync",
        "ZeroedStatic",
    ),
    ("portable/memory/waker/src/lib.rs", "Sync", "AtomicWaker"),
    (
        "soc/espressif/family/platform/executor/src/level/place.rs",
        "Sync",
        "LevelPlace",
    ),
    (
        "soc/espressif/family/platform/executor/src/task.rs",
        "Sync",
        "Task",
    ),
];

/// The trait and the type of an implementation whose tokens after
/// `unsafe impl` are `tokens`, where the trait is `Sync` or `Send`: a type by
/// its name, or by its first token where it has none (a tuple, a pointer).
fn sync_or_send<'a>(tokens: impl Iterator<Item = &'a TokenTree>) -> Option<(String, String)> {
    let mut angles = 0_usize;
    let mut previous: Option<&TokenTree> = None;
    let mut tokens = tokens.peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Ident(name) if angles == 0 && name == "for" => {
                let Some(TokenTree::Ident(shared)) = previous else {
                    return None;
                };
                let shared = shared.to_string();
                let shared = shared.trim_start_matches("r#");
                return ["Sync", "Send"]
                    .contains(&shared)
                    .then(|| (shared.to_owned(), type_name(&mut tokens)));
            }
            TokenTree::Group(group) if angles == 0 && group.delimiter() == Delimiter::Brace => {
                return None;
            }
            TokenTree::Punct(punct) => match punct.as_char() {
                '<' => angles += 1,
                '>' if !matches!(previous, Some(TokenTree::Punct(punct)) if punct.as_char() == '-') =>
                {
                    angles = angles.saturating_sub(1);
                }
                ';' if angles == 0 => return None,
                _ => {}
            },
            _ => {}
        }
        previous = Some(token);
    }
    None
}

/// The last name of the path `tokens` begin with, or their first token.
fn type_name<'a>(tokens: &mut impl Iterator<Item = &'a TokenTree>) -> String {
    let mut name = String::new();
    for token in tokens {
        match token {
            TokenTree::Ident(part) => name = part.to_string(),
            TokenTree::Punct(punct) if punct.as_char() == ':' => {}
            _ if name.is_empty() => return token.to_string(),
            _ => break,
        }
    }
    name
}

/// The unsafe implementations of `Sync` and `Send` among `tokens`, each with
/// its type.
fn implementations(tokens: TokenStream) -> Vec<(String, String)> {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut found = Vec::new();
    for (index, pair) in tokens.windows(2).enumerate() {
        if let [TokenTree::Ident(qualifier), TokenTree::Ident(keyword)] = pair
            && qualifier == "unsafe"
            && keyword == "impl"
        {
            found.extend(sync_or_send(tokens.iter().skip(index + 2)));
        }
    }
    for token in tokens {
        if let TokenTree::Group(group) = token {
            found.extend(implementations(group.stream()));
        }
    }
    found
}

/// What `path` names, through a symbolic link; `None` where nothing answers.
fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn sources(fs: &dyn FileSystem, directory: &Path, files: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("source tree is readable") {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if !["target", ".git"].contains(&name.to_string_lossy().as_ref()) {
                sources(fs, &path, files);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

/// How the unsafe `Sync` and `Send` implementations of the tree `fs` holds
/// below `root` differ from `listed`.
fn violations(fs: &dyn FileSystem, root: &Path, listed: &[(&str, &str, &str)]) -> Vec<String> {
    let mut files = Vec::new();
    sources(fs, root, &mut files);
    let mut found = Vec::new();
    for path in files {
        let text = read_to_string(fs, &path).expect("source is readable");
        if !text.contains("unsafe") {
            continue;
        }
        let relative = path.strip_prefix(root).expect("source is below root");
        for (shared, value) in implementations(text.parse().expect("Rust source tokenizes")) {
            found.push(format!("{}: {shared} for {value}", relative.display()));
        }
    }
    let listed = listed
        .iter()
        .map(|(file, shared, value)| format!("{file}: {shared} for {value}"))
        .collect::<BTreeSet<_>>();
    // A second implementation for one name in one file is as a new one.
    let mut seen = BTreeSet::new();
    let mut violations = Vec::new();
    for entry in found {
        if !listed.contains(&entry) {
            violations.push(format!("not listed: {entry}"));
        } else if !seen.insert(entry.clone()) {
            violations.push(format!("listed once and found again: {entry}"));
        } else {
            // Listed, and found the first time.
        }
    }
    violations.extend(
        listed
            .difference(&seen)
            .map(|entry| format!("gone, remove its entry: {entry}")),
    );
    violations.sort();
    violations
}

/// The synthetic tree's root.
const TREE: &str = "/tree";

/// A workspace of one package at `package` whose `file` holds `source`.
fn fixture(package: &str, file: &str, source: &str) -> Memory {
    let fs = Memory::new();
    let root = Path::new(TREE);
    fs.put(&root.join("Cargo.toml"), b"[workspace]\n")
        .expect("workspace manifest");
    let package = root.join(package);
    fs.put(
        &package.join("Cargo.toml"),
        b"[package]\nname = 'fixture'\n",
    )
    .expect("fixture manifest");
    fs.put(&package.join(file), source.as_bytes())
        .expect("fixture source");
    fs
}

#[test]
fn every_value_shared_by_an_unsafe_implementation_is_listed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let violations = violations(&Host, &root, SHARED);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// The file the fixtures' cell lies in.
const CELL: &str = "portable/memory/placement/src/cell.rs";

fn cell(source: &str) -> Memory {
    fixture("portable/memory/placement", "src/cell.rs", source)
}

#[test]
fn a_new_value_is_refused_in_a_home_of_cells_and_in_a_probe() {
    for (package, file) in [
        ("portable/memory/placement", "src/lib.rs"),
        ("portable/memory/dma", "tests/sharing.rs"),
        ("hil/probes/unreviewed", "src/main.rs"),
    ] {
        let fs = fixture(package, file, "struct Cell; unsafe impl Sync for Cell {}");
        assert_eq!(
            violations(&fs, Path::new(TREE), &[]),
            [format!("not listed: {package}/{file}: Sync for Cell")]
        );
    }
}

#[test]
fn another_trait_another_value_and_a_second_one_are_refused() {
    let listed: &[_] = &[(CELL, "Sync", "Cell")];
    let refused = |source: &str| violations(&cell(source), Path::new(TREE), listed);
    assert!(refused("unsafe impl<T: Send> Sync for Cell<T> {}").is_empty());
    assert_eq!(
        refused("unsafe impl Sync for Cell {} unsafe impl Send for Cell {}"),
        [format!("not listed: {CELL}: Send for Cell")]
    );
    assert_eq!(
        refused("unsafe impl Sync for Other {}"),
        [
            format!("gone, remove its entry: {CELL}: Sync for Cell"),
            format!("not listed: {CELL}: Sync for Other"),
        ]
    );
    assert_eq!(
        refused("unsafe impl Sync for Cell<u8> {} unsafe impl Sync for Cell<u16> {}"),
        [format!(
            "listed once and found again: {CELL}: Sync for Cell"
        )]
    );
}

#[test]
fn an_entry_goes_with_its_value_its_file_and_its_move() {
    let gone = [format!("gone, remove its entry: {CELL}: Sync for Cell")];
    let listed: &[_] = &[(CELL, "Sync", "Cell")];
    assert_eq!(
        violations(&cell("struct Cell;"), Path::new(TREE), listed),
        gone
    );
    let fs = cell("unsafe impl Sync for Cell {}");
    let root = Path::new(TREE);
    fs.rename(
        &root.join(CELL),
        &root.join("portable/memory/placement/src/other.rs"),
    )
    .expect("move source");
    assert_eq!(violations(&fs, root, listed).len(), 2);
}

#[test]
fn tokens_find_qualified_multiline_and_macro_impls_without_text_or_bounds() {
    let source = r##"
        // unsafe impl Sync for Comment {}
        /* unsafe impl Send for Comment {} */
        const EXAMPLE: &str = r#"unsafe impl Sync for String {}"#;
        const EXAMPLE2: &str = "unsafe impl Send for String {}";
        unsafe impl<T: for<'a> Fn(&'a ()) -> &'a (), const N: usize>
            ::core::marker::Sync for cells::Cell<T, N> {}
        unsafe impl<T: Bound<{ 1 }>> std::marker::Send for Cell<T> {}
        macro_rules! cell {
            () => { unsafe impl<T> Sync for Cell<T> {} };
        }
        #[cfg(test)] mod tests { unsafe impl Send for TestCell {} }
        unsafe impl core::marker::r#Sync for RawIdentCell {}
        unsafe impl r#Send for *mut u8 {}
        unsafe impl<T: Sync + Send> Other for Cell<T> {}
        impl<T: Sync> Other for Cell<T> {}
        impl Sync for Cell {}
    "##;
    let found = implementations(source.parse().expect("fixture tokenizes"))
        .into_iter()
        .map(|(shared, value)| format!("{shared} {value}"))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            "Sync Cell",
            "Send Cell",
            "Sync RawIdentCell",
            "Send *",
            "Sync Cell",
            "Send TestCell",
        ]
    );
}
