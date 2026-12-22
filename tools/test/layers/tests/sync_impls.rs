#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "test code: a test may panic"
)]
//! Unsafe Sync/Send implementations belong to memory's two homes.
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Host, Kind, Memory};
use proc_macro2::{Delimiter, TokenStream, TokenTree};

// Exact lexical counts, including tests: remove or reduce an entry when its
// implementations move to one of `HOMES`. No new exceptions belong here.
const HOMES: [&str; 2] = ["portable/memory/dma", "portable/memory/placement"];
const EXCEPTIONS: &[(&str, usize)] = &[
    ("soc/espressif/family/platform/executor/src/task.rs", 1),
    // The waker cell's home: sharing it is the crate's whole purpose.
    ("portable/memory/waker/src/lib.rs", 1),
    // The hand-over's queue, moved from the memory core with its one
    // implementation: its slots are shared by its two ends.
    ("portable/memory/hand-over/src/queue.rs", 1),
    // The request slot, moved from the memory core: its one place is entered
    // by the side its state names.
    ("portable/memory/hand-over/src/request_slot.rs", 1),
    // The level task's place, moved from the memory core to its one
    // reader: its line's entry and its owner enter it at disjoint times.
    (
        "soc/espressif/family/platform/executor/src/level/place.rs",
        1,
    ),
    // The handler cell, moved from the memory core to the interrupt
    // table: the cell hands its value to the handler's context.
    (
        "soc/espressif/family/platform/interrupt-table/src/handler_cell.rs",
        2,
    ),
];

fn sync_or_send_trait<'a>(tokens: impl Iterator<Item = &'a TokenTree>) -> bool {
    let mut angles = 0_usize;
    let mut previous: Option<&TokenTree> = None;
    for token in tokens {
        match token {
            TokenTree::Ident(name) if angles == 0 && name == "for" => {
                return matches!(previous, Some(TokenTree::Ident(name)) if ["Sync", "Send", "r#Sync", "r#Send"].contains(&name.to_string().as_str()));
            }
            TokenTree::Group(group) if angles == 0 && group.delimiter() == Delimiter::Brace => {
                return false;
            }
            TokenTree::Punct(punct) => match punct.as_char() {
                '<' => angles += 1,
                '>' if !matches!(previous, Some(TokenTree::Punct(punct)) if punct.as_char() == '-') =>
                {
                    angles = angles.saturating_sub(1);
                }
                ';' if angles == 0 => return false,
                _ => {}
            },
            _ => {}
        }
        previous = Some(token);
    }
    false
}

fn implementations(tokens: TokenStream) -> usize {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut count = 0;
    for (index, pair) in tokens.windows(2).enumerate() {
        if let [TokenTree::Ident(qualifier), TokenTree::Ident(keyword)] = pair
            && qualifier == "unsafe"
            && keyword == "impl"
            && sync_or_send_trait(tokens.iter().skip(index + 2))
        {
            count += 1;
        }
    }
    for token in tokens {
        if let TokenTree::Group(group) = token {
            count += implementations(group.stream());
        }
    }
    count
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

/// The unsafe `Sync` and `Send` implementations of the tree `fs` holds below
/// `root` that `exceptions` does not list exactly.
fn violations(fs: &dyn FileSystem, root: &Path, exceptions: &[(&str, usize)]) -> Vec<String> {
    let mut files = Vec::new();
    sources(fs, root, &mut files);
    let mut actual = BTreeMap::new();
    for path in files {
        let owner = path
            .ancestors()
            .skip(1)
            .find(|directory| kind(fs, &directory.join("Cargo.toml")) == Some(Kind::File))
            .expect("each source has a package manifest");
        let package = owner.strip_prefix(root).expect("package is below root");
        if HOMES.iter().any(|home| package == Path::new(home)) {
            continue;
        }
        let text = read_to_string(fs, &path).expect("source is readable");
        if !text.contains("unsafe") {
            continue;
        }
        let count = implementations(text.parse().expect("Rust source tokenizes"));
        if count != 0 {
            let relative = path.strip_prefix(root).expect("source is below root");
            actual.insert(relative.to_string_lossy().into_owned(), count);
        }
    }
    let mut violations = Vec::new();
    for &(file, expected) in exceptions {
        let count = actual.remove(file).unwrap_or_default();
        if count != expected || expected == 0 {
            violations.push(format!(
                "{file}: expected {expected} unsafe Sync/Send impls, found {count}"
            ));
        }
    }
    for (file, count) in actual {
        violations.push(format!("{file}: {count} unlisted unsafe Sync/Send impls"));
    }
    violations.sort();
    violations
}

fn assert_sync_impl_boundary(fs: &dyn FileSystem, root: &Path, exceptions: &[(&str, usize)]) {
    assert_eq!(
        violations(fs, root, exceptions),
        Vec::<String>::new(),
        "unsafe Sync/Send implementation ownership"
    );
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
fn unsafe_sync_and_send_impls_stay_in_oer_memory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    assert_sync_impl_boundary(&Host, &root, EXCEPTIONS);
}

#[test]
#[should_panic(expected = "unsafe Sync/Send implementation ownership")]
fn a_new_crate_with_unsafe_sync_is_rejected_even_below_the_unsafe_boundary() {
    let fs = fixture(
        "hil/probes/unreviewed",
        "src/lib.rs",
        "struct Cell; unsafe impl Sync for Cell {}",
    );
    assert_sync_impl_boundary(&fs, Path::new(TREE), &[]);
}

#[test]
fn exception_counts_must_match_including_removed_files_and_zero_entries() {
    let file = "soc/espressif/family/platform/interrupt-table/src/signal.rs";
    let fs = fixture(
        "soc/espressif/family/platform/interrupt-table",
        "src/signal.rs",
        "struct Cell; unsafe impl Sync for Cell {}",
    );
    assert_sync_impl_boundary(&fs, Path::new(TREE), &[(file, 1)]);
    for expected in [0, 2] {
        assert_eq!(
            violations(&fs, Path::new(TREE), &[(file, expected)]),
            [format!(
                "{file}: expected {expected} unsafe Sync/Send impls, found 1"
            )]
        );
    }
    fs.put(&Path::new(TREE).join(file), b"struct Cell;")
        .expect("remove implementation");
    assert_eq!(
        violations(&fs, Path::new(TREE), &[(file, 1)]),
        [format!(
            "{file}: expected 1 unsafe Sync/Send impls, found 0"
        )]
    );
    fs.remove_file(&Path::new(TREE).join(file))
        .expect("remove source");
    assert_eq!(
        violations(&fs, Path::new(TREE), &[(file, 1)]),
        [format!(
            "{file}: expected 1 unsafe Sync/Send impls, found 0"
        )]
    );
    assert!(!violations(&fs, Path::new(TREE), &[(file, 0)]).is_empty());
}

#[test]
fn an_exception_does_not_allow_more_impls_or_another_file() {
    let file = "soc/espressif/family/platform/interrupt-table/src/signal.rs";
    let fs = fixture(
        "soc/espressif/family/platform/interrupt-table",
        "src/signal.rs",
        "struct Cell; unsafe impl Sync for Cell {} unsafe impl Send for Cell {}",
    );
    assert_eq!(
        violations(&fs, Path::new(TREE), &[(file, 1)]),
        [format!(
            "{file}: expected 1 unsafe Sync/Send impls, found 2"
        )]
    );
    fs.rename(
        &Path::new(TREE).join(file),
        &Path::new(TREE).join("soc/espressif/family/platform/interrupt-table/src/other.rs"),
    )
    .expect("move source");
    assert_eq!(violations(&fs, Path::new(TREE), &[(file, 2)]).len(), 2);
}

#[test]
fn memory_ownership_does_not_extend_to_other_packages_even_in_tests() {
    for package in [
        "portable/memory/dma",
        "portable/memory/placement",
        "portable/memory",
        "portable/memory/dma-extra",
        "portable/memory/placement/nested",
    ] {
        for file in ["src/lib.rs", "tests/sharing.rs"] {
            let fs = fixture(package, file, "struct Cell; unsafe impl Send for Cell {}");
            assert_eq!(
                violations(&fs, Path::new(TREE), &[]).is_empty(),
                HOMES.contains(&package)
            );
        }
    }
}

#[test]
fn tokens_find_qualified_multiline_and_macro_impls_without_counting_text_or_bounds() {
    let source = r##"
        // unsafe impl Sync for Comment {}
        /* unsafe impl Send for Comment {} */
        const EXAMPLE: &str = r#"unsafe impl Sync for String {}"#;
        const EXAMPLE2: &str = "unsafe impl Send for String {}";
        unsafe impl<T: for<'a> Fn(&'a ()) -> &'a (), const N: usize>
            ::core::marker::Sync for Cell<T, N> {}
        unsafe impl<T: Bound<{ 1 }>> std::marker::Send for Cell<T> {}
        macro_rules! cell {
            () => { unsafe impl<T> Sync for Cell<T> {} };
        }
        #[cfg(test)] mod tests { unsafe impl Send for TestCell {} }
        unsafe impl core::marker::r#Sync for RawIdentCell {}
        unsafe impl r#Send for RawIdentCell {}
        unsafe impl<T: Sync + Send> Other for Cell<T> {}
        impl<T: Sync> Other for Cell<T> {}
        impl Sync for Cell {}
    "##;
    assert_eq!(
        implementations(source.parse().expect("fixture tokenizes")),
        6
    );
}
