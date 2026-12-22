#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test code: a test may panic"
)]
//! `#[used]` names its outside reader. The attribute keeps a static the
//! image does not reference; that is right only where the reader is outside
//! the image (a loader, the hardware, a host tool reading the ELF), and the
//! comment above the attribute names it, beginning `USED-BY:`.
use std::{
    io,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Host, Kind, Memory};

/// The marker of the reader, in a comment above the attribute.
const MARKER: &str = "USED-BY:";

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
        } else {
            // Not Rust: the attribute is Rust's.
        }
    }
}

/// The attribute's lines of `text` (a line that is the attribute alone, or
/// the attribute in a generator's string) without a `USED-BY:` line in the
/// comments and attributes right above it, as `file:line`.
fn unnamed(file: &str, text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let attribute = concat!("#[", "used]");
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if !(trimmed == attribute
            || trimmed.starts_with(&format!("{attribute}\\n"))
            || trimmed.starts_with(&format!("{attribute} ")))
        {
            continue;
        }
        let named = lines[..index]
            .iter()
            .rev()
            .map(|above| above.trim_start())
            .take_while(|above| above.starts_with("//") || above.starts_with("#["))
            .any(|above| above.contains(MARKER));
        if !named {
            found.push(format!("{file}:{}", index.saturating_add(1)));
        }
    }
    found
}

/// Every `#[used]` below `root` that names no reader.
fn violations(fs: &dyn FileSystem, root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    sources(fs, root, &mut files);
    files.sort();
    let mut violations = Vec::new();
    for path in files {
        let text = read_to_string(fs, &path).expect("source is readable");
        let relative = path.strip_prefix(root).expect("source is below root");
        violations.extend(unnamed(&relative.to_string_lossy(), &text));
    }
    violations
}

#[test]
fn every_used_attribute_names_its_outside_reader() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    assert_eq!(violations(&Host, &root), Vec::<String>::new());
}

/// A tree of one file at `file` holding `source`.
fn fixture(file: &str, source: &str) -> Memory {
    let fs = Memory::new();
    fs.put(&Path::new("/tree").join(file), source.as_bytes())
        .expect("fixture source");
    fs
}

#[test]
fn an_attribute_without_a_reader_is_refused_with_its_line() {
    let source = format!(
        "// The board linker owns this section.\n{}\nstatic TABLE: [u8; 4] = [0; 4];\n",
        concat!("#[", "used]")
    );
    let fs = fixture("soc/espressif/a/src/lib.rs", &source);
    assert_eq!(
        violations(&fs, Path::new("/tree")),
        ["soc/espressif/a/src/lib.rs:2"]
    );
}

#[test]
fn a_named_reader_above_the_attribute_among_other_attributes_is_accepted() {
    let source = format!(
        "/// The table.\n// USED-BY: the image checks read it from the ELF.\n#[unsafe(link_section = \".x\")]\n    {}\nstatic TABLE: [u8; 4] = [0; 4];\n",
        concat!("#[", "used]")
    );
    let fs = fixture("soc/espressif/a/src/lib.rs", &source);
    assert!(violations(&fs, Path::new("/tree")).is_empty());
}

#[test]
fn a_reader_named_above_an_unrelated_item_does_not_cover_the_attribute() {
    let source = format!(
        "// USED-BY: the loader.\nstatic OTHER: u8 = 0;\n{}\nstatic TABLE: u8 = 0;\n",
        concat!("#[", "used]")
    );
    let fs = fixture("soc/espressif/a/src/lib.rs", &source);
    assert_eq!(
        violations(&fs, Path::new("/tree")),
        ["soc/espressif/a/src/lib.rs:3"]
    );
}

#[test]
fn a_generated_attribute_and_a_mention_in_prose() {
    // A generator writes the attribute into a string; prose that mentions it
    // is not one.
    let attribute = concat!("#[", "used]");
    let generated =
        format!("let text = \"\\\n             {attribute}\\n\\\n static T: u8 = 0;\";\n");
    let prose = format!("/// The table. `{attribute}` keeps it.\nstatic TABLE: u8 = 0;\n");
    assert_eq!(
        violations(
            &fixture("tools/g/src/lib.rs", &generated),
            Path::new("/tree")
        ),
        ["tools/g/src/lib.rs:2"]
    );
    assert!(violations(&fixture("tools/g/src/lib.rs", &prose), Path::new("/tree")).is_empty());
}
