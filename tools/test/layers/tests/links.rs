//! A page's relative link leads to a file or a folder of the checkout, and its
//! anchor to a heading of that page. A move changes places, and no compiler
//! reads Markdown. A note outside the checkout is cited by a record of the
//! evidence alone.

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

/// The files of code, facts and prose below `directory`, without what a build
/// or a tool makes.
fn texts(fs: &dyn FileSystem, directory: &Path, found: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("the tree is readable") {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if !["target", ".git", ".claude"].contains(&name.to_string_lossy().as_ref()) {
                texts(fs, &path, found);
            }
        } else if path
            .extension()
            .is_some_and(|extension| ["md", "rs", "toml"].iter().any(|text| extension == *text))
        {
            found.push(path);
        } else {
            // Neither code, nor facts, nor prose.
        }
    }
}

/// Whether `path` holds the records of runs and readings, which may say where
/// the note of one lies.
fn holds_records(path: &Path) -> bool {
    path.parent()
        .is_some_and(|parent| parent.ends_with("registers/evidence"))
        || path.ends_with("facts/sources.toml")
}

/// The notes a line cites: their repository by its name, or a page of its
/// `research/`.
fn cites_a_note(line: &str) -> bool {
    line.contains(concat!("oer-", "notes"))
        || line
            .split(concat!("resear", "ch/"))
            .skip(1)
            .any(|after| after.starts_with(|first: char| first.is_ascii_alphanumeric()))
}

/// A task's number in `line`, outside the reason of a debt, whose step has no
/// other name. A reason is a lint's (`reason = "…"`), a row of the layer tests'
/// lists, a string that stands alone on its line, or the one place where those
/// lists and the registry of terminal sites name their steps.
fn names_a_task(path: &Path, line: &str) -> bool {
    let numbered = line.split(concat!("tas", "ks/")).skip(1).any(|after| {
        let after = after.strip_prefix('h').unwrap_or(after);
        after.starts_with(|first: char| first.is_ascii_digit())
    });
    let line = line.trim_start();
    let reason = line.starts_with("reason = \"")
        || path.ends_with("tools/test/layers/tests/layers.rs")
            && (line.starts_with('"') || line.starts_with("const BY_"))
        || path.ends_with("tools/test/layers/terminal-sites.toml")
            && line
                .split_once(" = \"")
                .is_some_and(|(_, step)| step.starts_with(concat!("tas", "ks/")));
    numbered && !reason
}

/// The lines that cite a note, by file, outside the records.
fn cited_notes(fs: &dyn FileSystem, root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    texts(fs, root, &mut files);
    files.sort();
    let mut cited = Vec::new();
    for path in files.iter().filter(|path| !holds_records(path)) {
        let text = read_to_string(fs, path).expect("a text of the tree is UTF-8");
        for (number, line) in (1..).zip(text.lines()) {
            if cites_a_note(line) || names_a_task(path, line) {
                let path = path.strip_prefix(root).expect("below the root");
                cited.push(format!("{}:{number}: {}", path.display(), line.trim()));
            }
        }
    }
    cited
}

/// Code, facts and pages cite a run or a reading by the `id` of its record
/// (`registers/evidence`, a unit's `facts/sources.toml`): the notes are not in
/// the checkout, so nobody else can read what they are cited for. A task's
/// number names a step, and stands in the reason of a debt too.
#[test]
fn a_note_outside_the_checkout_is_cited_by_a_record_alone() {
    let root = lexical(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let cited = cited_notes(&Host, &root);
    assert!(cited.is_empty(), "{}", cited.join("\n"));
}

#[test]
fn a_cited_note_is_found_in_code_facts_and_pages_and_not_in_a_record() {
    let note = concat!("(oer-", "notes)");
    let page = concat!("resear", "ch/1-a-page.md");
    let task = concat!("tas", "ks/1");
    let fs = Memory::new();
    let root = Path::new("/r");
    for (path, text) in [
        ("a/src/lib.rs", format!("//! Ours.\n//! {note}\n")),
        ("b/facts/chip.toml", format!("# {page}\n")),
        ("c/README.md", format!("A note, `{page}`.\n")),
        ("d/registers/evidence/runs.toml", format!("# {note}\n")),
        ("ip/e/facts/sources.toml", format!("# {note}\n")),
        ("target/made.md", format!("{note}\n")),
        (
            "g/src/lib.rs",
            format!("// Decided ({task}).\n    reason = \"{task} removes it\"\n"),
        ),
        (
            "tools/test/layers/tests/layers.rs",
            format!(
                "    // Of {task}.\n    \"{task}: a row's step\",\nconst BY_IT: &str = \"{task}\";\n"
            ),
        ),
        (
            "tools/test/layers/terminal-sites.toml",
            format!("it = \"{task}: the step\"\nproof = \"see {task}\"\n"),
        ),
        (
            "f/README.md",
            "Its research/ and nothing of it.\n".to_owned(),
        ),
    ] {
        fs.put(&root.join(path), text.as_bytes()).expect("a text");
    }
    let found: Vec<_> = cited_notes(&fs, root)
        .iter()
        .map(|line| line.split_once(": ").expect("a place").0.to_owned())
        .collect();
    assert_eq!(
        found,
        [
            "a/src/lib.rs:2",
            "b/facts/chip.toml:1",
            "c/README.md:1",
            "g/src/lib.rs:1",
            "tools/test/layers/terminal-sites.toml:2",
            "tools/test/layers/tests/layers.rs:1"
        ]
    );
}
