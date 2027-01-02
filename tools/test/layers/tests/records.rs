//! A record of a unit's block lies with the unit: one that only one unit's
//! files cite is that unit's (`ip/<vendor>/<unit>/facts/sources.toml`) and not
//! the chip's.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_host_os_files::{FileSystem, Host, Kind, Memory};

/// Every file of code, facts and prose below `directory`, without what a
/// build or a tool makes.
fn files(fs: &dyn FileSystem, directory: &Path, found: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("the tree is readable") {
        let path = directory.join(&name);
        if fs
            .metadata(&path)
            .is_ok_and(|metadata| metadata.kind == Kind::Directory)
        {
            if !["target", ".git", ".claude"].contains(&name.to_string_lossy().as_ref()) {
                files(fs, &path, found);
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

fn text(fs: &dyn FileSystem, path: &Path) -> String {
    String::from_utf8(fs.read(path).expect("a listed file")).expect("a text of the tree is UTF-8")
}

/// The unit `path` lies in, relative to the checkout.
fn unit(path: &Path) -> Option<PathBuf> {
    let parts = path.iter().take(3).collect::<Vec<_>>();
    (parts.len() == 3 && parts.first().is_some_and(|root| *root == "ip"))
        .then(|| parts.iter().collect())
}

/// The records of a chip's catalogs below `root` that the files of one unit
/// cite and no other file: each with the unit.
fn misplaced(fs: &dyn FileSystem, root: &Path) -> Vec<String> {
    let mut all = Vec::new();
    files(fs, root, &mut all);
    let (catalogs, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|path| {
        path.parent()
            .is_some_and(|parent| parent.ends_with("registers/evidence"))
    });
    let ids = catalogs
        .iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .flat_map(|path| {
            text(fs, path)
                .lines()
                .filter_map(|line| line.strip_prefix("id = \"")?.strip_suffix('"'))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect::<BTreeSet<_>>();
    let mut cited = BTreeMap::<String, BTreeSet<Option<PathBuf>>>::new();
    for path in &rest {
        let home = unit(path.strip_prefix(root).expect("below the root"));
        for word in text(fs, path)
            .split(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
            .filter(|word| ids.contains(*word))
        {
            cited
                .entry(word.to_owned())
                .or_default()
                .insert(home.clone());
        }
    }
    cited
        .into_iter()
        .filter_map(|(id, homes)| {
            let mut homes = homes.into_iter();
            match (homes.next(), homes.next()) {
                (Some(Some(unit)), None) => Some(format!("{id}: {}", unit.display())),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn a_record_that_one_unit_cites_lies_with_the_unit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let misplaced = misplaced(&Host, &root);
    assert!(misplaced.is_empty(), "{}", misplaced.join("\n"));
}

#[test]
fn a_record_is_the_chip_s_where_anybody_beside_one_unit_cites_it() {
    let fs = Memory::new();
    let root = Path::new("/r");
    let records = ["ONE", "AND_THE_ROOT", "TWO_UNITS", "NOBODY", "THE_CHIP"]
        .map(|id| format!("[[sources]]\nid = \"{id}\"\ndescription = \"{id}\"\n"))
        .concat();
    for (path, text) in [
        ("soc/v/c/registers/evidence/runs.toml", records.as_str()),
        ("soc/v/c/registers/evidence/README.md", "`ONE` of a run."),
        (
            "soc/v/c/registers/chip.toml",
            "sources = [\"AND_THE_ROOT\", \"THE_CHIP\"]",
        ),
        ("ip/v/a/block/src/lib.rs", "// SOURCE: ONE, AND_THE_ROOT."),
        ("ip/v/a/model/src/lib.rs", "// ONE; TWO_UNITS."),
        ("ip/v/b/block/README.md", "`TWO_UNITS`"),
        ("target/made.rs", "// ONE"),
    ] {
        fs.put(&root.join(path), text.as_bytes())
            .expect("a file in memory");
    }
    assert_eq!(misplaced(&fs, root), ["ONE: ip/v/a"]);
}
