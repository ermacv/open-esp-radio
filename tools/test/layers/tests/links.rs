#![allow(clippy::expect_used, reason = "test code: a test may panic")]
//! A page's relative link leads to a file or a folder of the checkout, and its
//! anchor to a heading of that page. A move changes places, and no compiler
//! reads Markdown.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Component, Path, PathBuf},
};

use oer_os_files::{FileSystem, Host, Kind, Memory};

/// What `path` names, through a symbolic link; `None` where nothing answers.
fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The pages below `directory`, without what a build or a tool makes.
fn pages(fs: &dyn FileSystem, directory: &Path, found: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("the tree is readable") {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if !["target", ".git", ".claude"].contains(&name.to_string_lossy().as_ref()) {
                pages(fs, &path, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "md") {
            found.push(path);
        } else {
            // Not a page.
        }
    }
}

/// `path` without `.` and `..`.
fn lexical(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            other => plain.push(other),
        }
    }
    plain
}

/// The lines of `text` outside its fenced blocks: a link in code is no link.
fn prose(text: &str) -> impl Iterator<Item = &str> {
    let mut fenced = Fence::Closed;
    text.lines().filter(move |line| {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = match fenced {
                Fence::Closed => Fence::Open,
                Fence::Open => Fence::Closed,
            };
            return false;
        }
        matches!(fenced, Fence::Closed)
    })
}

/// Whether a line lies in a fenced block.
enum Fence {
    Open,
    Closed,
}

/// The targets of the inline links and of the reference definitions of a page.
fn links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in prose(text) {
        let mut rest = line;
        while let Some((_, after)) = rest.split_once("](") {
            let Some((target, tail)) = after.split_once(')') else {
                break;
            };
            found.push(target.split_whitespace().next().unwrap_or("").to_owned());
            rest = tail;
        }
        let defined = line
            .strip_prefix('[')
            .and_then(|line| line.split_once("]: "))
            .map(|(_, target)| target.trim());
        found.extend(defined.map(str::to_owned));
    }
    found
}

/// The anchors of a page: each heading in lower case, without its marks, its
/// spaces as hyphens, and a repeated one with its number.
fn anchors(text: &str) -> BTreeSet<String> {
    let mut seen = BTreeMap::<String, u32>::new();
    let mut found = BTreeSet::new();
    for line in prose(text) {
        let level = line.chars().take_while(|mark| *mark == '#').count();
        let Some(heading) = line.get(level..).filter(|rest| rest.starts_with(' ')) else {
            continue;
        };
        if level == 0 || level > 6 {
            continue;
        }
        let slug = heading
            .trim()
            .to_lowercase()
            .chars()
            .filter_map(|letter| match letter {
                ' ' => Some('-'),
                '-' | '_' => Some(letter),
                other if other.is_alphanumeric() => Some(other),
                _ => None,
            })
            .collect::<String>();
        let times = seen.entry(slug.clone()).or_default();
        found.insert(if *times == 0 {
            slug
        } else {
            format!("{slug}-{times}")
        });
        *times = times.saturating_add(1);
    }
    found
}

/// The links of the pages below `root` that lead nowhere, each with its page.
fn dead(fs: &dyn FileSystem, root: &Path) -> Vec<String> {
    let mut all = Vec::new();
    pages(fs, root, &mut all);
    let mut found = Vec::new();
    for page in &all {
        let text = read_to_string(fs, page).expect("a page is text");
        let here = page.parent().expect("a page lies in a folder");
        for link in links(&text) {
            if link.contains("://") || link.starts_with("mailto:") || link.contains('<') {
                continue;
            }
            let (path, anchor) = link.split_once('#').unwrap_or((&link, ""));
            let target = if path.is_empty() {
                page.clone()
            } else {
                lexical(&here.join(path))
            };
            let leads = match kind(fs, &target) {
                None => false,
                Some(_) if anchor.is_empty() => true,
                // An anchor of a source file is a line of the web's view.
                Some(_) if target.extension().is_none_or(|kind| kind != "md") => true,
                Some(_) => {
                    anchors(&read_to_string(fs, &target).expect("a page is text")).contains(anchor)
                }
            };
            if !leads {
                let page = page.strip_prefix(root).unwrap_or(page);
                found.push(format!("{}: {link}", page.display()));
            }
        }
    }
    found
}

#[test]
fn every_relative_link_of_a_page_leads_somewhere() {
    let root = lexical(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let found = dead(&Host, &root);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_link_is_dead_where_its_file_or_its_heading_is_gone() {
    let fs = Memory::new();
    let root = Path::new("/r");
    let put = |path: &str, text: &str| {
        fs.put(&root.join(path), text.as_bytes()).expect("a page");
    };
    put(
        "a/README.md",
        "# The `first` page: a title\n\n## Twice\n\n## Twice\n\n\
         [up](../b/page.md) [folder](../b) [web](https://example.org/x)\n\
         [own](#the-first-page-a-title) [second](#twice-1) [line](../b/code.rs#L3)\n\
         [heading](../b/page.md#what-it-holds)\n\n[named]: ../b/page.md\n\n\
         ```text\n[code](nowhere.md)\n```\n",
    );
    put("b/page.md", "# Page\n\n### What it holds\n");
    put("b/code.rs", "");
    assert_eq!(dead(&fs, root), Vec::<String>::new());
    put(
        "c/README.md",
        "[gone](../b/gone.md) [no heading](../b/page.md#other) [third](../a/README.md#twice-2)\n\n\
         [named]: ../b/gone.md\n",
    );
    assert_eq!(
        dead(&fs, root),
        [
            "c/README.md: ../b/gone.md",
            "c/README.md: ../b/page.md#other",
            "c/README.md: ../a/README.md#twice-2",
            "c/README.md: ../b/gone.md",
        ]
    );
}
