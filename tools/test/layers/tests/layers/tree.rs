//! The workspace as the rules read it: its packages, their manifests and their edges.

use crate::test_support::TEST_SUPPORT;
use oer_os_files::{FileSystem, Host, Kind, Memory};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repository root")
}

/// What `path` names in the tree `fs` holds, through a symbolic link; `None`
/// where nothing answers.
pub(crate) fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

/// The text of the file `path` in the tree `fs` holds.
pub(crate) fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The synthetic trees' root.
pub(crate) const TREE: &str = "/tree";

/// A tree of `files`, each a path below [`TREE`] with its text.
pub(crate) fn tree(files: &[(&str, &str)]) -> Memory {
    let fs = Memory::new();
    for (path, text) in files {
        fs.put(&Path::new(TREE).join(path), text.as_bytes())
            .expect("fixture file");
    }
    fs
}

pub(crate) fn read_toml(path: &Path) -> toml::Value {
    toml::from_str(&std::fs::read_to_string(path).expect("read TOML"))
        .expect("valid repository TOML")
}

pub(crate) fn packages(root: &Path) -> BTreeMap<String, toml::Value> {
    let manifest = read_toml(&root.join("Cargo.toml"));
    manifest["workspace"]["members"]
        .as_array()
        .expect("explicit workspace members")
        .iter()
        .map(|member| {
            let path = member.as_str().expect("member path");
            (
                path.to_owned(),
                read_toml(&root.join(path).join("Cargo.toml")),
            )
        })
        .collect()
}

// Library and binary crate roots, including explicit paths and Cargo's auto bins.
pub(crate) fn crate_roots(directory: &Path, manifest: &toml::Value) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::new();
    let library = manifest
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    if directory.join(library).is_file() {
        roots.insert(directory.join(library));
    }
    if manifest["package"]
        .get("autobins")
        .and_then(toml::Value::as_bool)
        != Some(false)
    {
        if directory.join("src/main.rs").is_file() {
            roots.insert(directory.join("src/main.rs"));
        }
        if let Ok(entries) = std::fs::read_dir(directory.join("src/bin")) {
            for entry in entries {
                let path = entry.expect("bin entry").path();
                if path.is_dir() && path.join("main.rs").is_file() {
                    roots.insert(path.join("main.rs"));
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    roots.insert(path);
                } else {
                    // Not a source.
                }
            }
        }
    }
    for bin in manifest
        .get("bin")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(path) = bin.get("path").and_then(toml::Value::as_str) {
            roots.insert(directory.join(path));
        }
    }
    roots
}

pub(crate) fn normal_dependencies(
    manifest: &toml::Value,
    workspace: &toml::Value,
) -> BTreeSet<String> {
    scoped_dependencies(manifest, workspace, "dependencies")
}

/// The packages of a manifest's `table` (`dependencies` or
/// `build-dependencies`), including optional, target-specific, aliased and
/// inherited entries.
pub(crate) fn scoped_dependencies(
    manifest: &toml::Value,
    workspace: &toml::Value,
    table: &str,
) -> BTreeSet<String> {
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values());
    core::iter::once(manifest)
        .chain(targets)
        .filter_map(|scope| scope.get(table).and_then(toml::Value::as_table))
        .flat_map(|dependencies| dependencies.iter())
        .map(|(alias, spec)| {
            let spec = if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
                workspace
                    .get("dependencies")
                    .and_then(|dependencies| dependencies.get(alias))
                    .expect("inherited dependency exists")
            } else {
                spec
            };
            spec.get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(alias)
                .to_owned()
        })
        .collect()
}

/// The non-test source of the Rust files under `directory`: each file but a
/// test file (`tests.rs`, `*_tests.rs`, a `tests/` directory), up to its
/// first `#[cfg(test)]`.
pub(crate) fn production_sources(directory: &Path, found: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                production_sources(&path, found);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            let production = text.split("#[cfg(test)]").next().unwrap_or("").to_owned();
            found.push((path, production));
        } else {
            // Not a production source.
        }
    }
}

/// Every manifest under `directory`, `target` aside.
pub(crate) fn manifests(directory: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                manifests(&path, found);
            }
        } else if path.file_name().is_some_and(|name| name == "Cargo.toml") {
            found.push(path);
        } else {
            // Not a manifest.
        }
    }
}

pub(crate) fn workspace_dependency_graph() -> BTreeMap<String, BTreeSet<String>> {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    packages(&root)
        .values()
        .map(|manifest| {
            (
                manifest["package"]["name"]
                    .as_str()
                    .expect("name")
                    .to_owned(),
                normal_dependencies(manifest, &workspace["workspace"]),
            )
        })
        .collect()
}

/// Each workspace package's name and its directory below the root.
pub(crate) fn workspace_package_paths() -> BTreeMap<String, String> {
    packages(&root())
        .into_iter()
        .filter_map(|(path, manifest)| {
            let name = manifest.get("package")?.get("name")?.as_str()?;
            Some((name.to_owned(), path))
        })
        .collect()
}

/// A workspace package as the structure rules see it: its directory below the
/// root, its name, whether it builds a program, and the packages of its
/// normal dependencies (optional and target-specific ones included).
pub(crate) struct Member {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) executable: bool,
    pub(crate) dependencies: BTreeSet<String>,
    pub(crate) build_dependencies: BTreeSet<String>,
}

/// Whether the package has a binary target: `src/main.rs`, `src/bin/*` or a
/// `[[bin]]` entry.
pub(crate) fn has_binary(fs: &dyn FileSystem, directory: &Path, manifest: &toml::Value) -> bool {
    let autobins = manifest
        .get("package")
        .and_then(|package| package.get("autobins"))
        .and_then(toml::Value::as_bool)
        != Some(false);
    let automatic = autobins
        && (kind(fs, &directory.join("src/main.rs")) == Some(Kind::File)
            || fs
                .read_dir(&directory.join("src/bin"))
                .is_ok_and(|entries| !entries.is_empty()));
    automatic
        || manifest
            .get("bin")
            .and_then(toml::Value::as_array)
            .is_some_and(|bins| !bins.is_empty())
}

pub(crate) fn workspace_members() -> Vec<Member> {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"))
        .get("workspace")
        .cloned()
        .unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
    packages(&root)
        .into_iter()
        .map(|(path, manifest)| Member {
            executable: has_binary(&Host, &root.join(&path), &manifest),
            name: manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            dependencies: normal_dependencies(&manifest, &workspace),
            build_dependencies: scoped_dependencies(&manifest, &workspace, "build-dependencies"),
            path,
        })
        .collect()
}

/// What a test member builds: an executable or a library.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Built {
    Executable,
    Library,
}

pub(crate) fn member(path: &str, name: &str, built: Built, dependencies: &[&str]) -> Member {
    Member {
        path: path.to_owned(),
        name: name.to_owned(),
        executable: built == Built::Executable,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: BTreeSet::new(),
    }
}

/// A manifest's normal and build dependency entries, target-specific ones
/// included: `(alias, package, entry)`, an inherited entry read from the
/// workspace with the member's own keys over it.
pub(crate) fn dependency_entries(
    manifest: &toml::Value,
    workspace: &toml::Value,
) -> Vec<(String, String, toml::Table)> {
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values());
    core::iter::once(manifest)
        .chain(targets)
        .flat_map(|scope| {
            ["dependencies", "build-dependencies"]
                .into_iter()
                .filter_map(move |table| scope.get(table).and_then(toml::Value::as_table))
        })
        .flat_map(|dependencies| dependencies.iter())
        .map(|(alias, spec)| {
            let own = spec.as_table().cloned().unwrap_or_default();
            let mut entry = if own.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
                workspace
                    .get("dependencies")
                    .and_then(|dependencies| dependencies.get(alias))
                    .and_then(toml::Value::as_table)
                    .cloned()
                    .unwrap_or_default()
            } else {
                toml::Table::new()
            };
            for (key, value) in own {
                match (key.as_str(), entry.get_mut("features"), &value) {
                    ("features", Some(toml::Value::Array(features)), toml::Value::Array(more)) => {
                        features.extend(more.iter().cloned());
                    }
                    _ => {
                        entry.insert(key, value);
                    }
                }
            }
            let package = entry
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(alias)
                .to_owned();
            (alias.clone(), package, entry)
        })
        .collect()
}

/// Whether the feature value `entry` names the dependency `alias`: enables it
/// (`dep:alias`, `alias`) or one of its features (`alias/f`, `alias?/f`).
pub(crate) fn feature_names_dependency(entry: &str, alias: &str) -> bool {
    entry == alias
        || entry.strip_prefix("dep:") == Some(alias)
        || entry
            .split_once('/')
            .is_some_and(|(name, _)| name.strip_suffix('?').unwrap_or(name) == alias)
}

/// Whether the feature value `entry` enables a dependency's `test-support`.
pub(crate) fn feature_enables_test_support(entry: &str) -> bool {
    entry
        .split_once('/')
        .is_some_and(|(_, feature)| feature == TEST_SUPPORT)
}

/// Every Rust file under `directory`, `target` and `.git` aside.
pub(crate) fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if ![".git", "target"].contains(&entry.file_name().to_string_lossy().as_ref()) {
                rust_files(&path, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        } else {
            // Not a source.
        }
    }
}

/// Every file under `directory`, `target` and `.git` aside.
pub(crate) fn every_file(directory: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !["target", ".git"].contains(&entry.file_name().to_string_lossy().as_ref()) {
                every_file(&path, found);
            }
        } else {
            found.push(path);
        }
    }
}
