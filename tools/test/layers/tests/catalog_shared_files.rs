//! Every tracked ESP-IDF catalog entry (a `firmware.toml` in
//! `tools/lab/peers/<project>/` or `tools/vendor/references/<chip>/<project>/`)
//! names in its manifest's `shared` each file outside its directory that its
//! CMake files or sdkconfig defaults read, so the file takes part in its
//! build recipe (`tools/image/build`, `esp_idf::catalog`).
//!
//! The set of the catalog's projects and the files they read is the
//! subject: the catalog is the build's own reader
//! (`oer_tools_image_build::esp_idf::catalog::entries`), so every tracked
//! manifest is one the build accepts, each image named once. The test
//! walks the checkout through `Host`; the synthetic cases walk a `Memory`
//! tree the same way.
#![allow(clippy::expect_used, reason = "test code: a test may panic")]

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use oer_tools_image_build::esp_idf::catalog;
use oer_tools_os_durable::{FileSystem, Host, Kind, Memory};

/// `path` with its `.` and `..` resolved by its names alone.
fn normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

/// The paths a CMake file names in quotes and starting with `..`, and
/// the `SDKCONFIG_DEFAULTS` files it sets.
fn cmake_paths(cmake: &str) -> (Vec<String>, Vec<String>) {
    let quoted = |line: &str| -> Vec<String> {
        line.split('"')
            .skip(1)
            .step_by(2)
            .filter(|quoted| quoted.starts_with("../") || quoted.contains("}/../"))
            .map(|quoted| {
                quoted
                    .split_once("}/")
                    .map_or(quoted, |(_, path)| path)
                    .to_owned()
            })
            .collect()
    };
    let defaults = cmake
        .lines()
        .filter(|line| line.contains("SDKCONFIG_DEFAULTS"))
        .flat_map(quoted)
        .collect();
    (quoted(cmake), defaults)
}

/// The paths an sdkconfig defaults file names as quoted `CONFIG_`
/// values starting with `..`, relative to the project directory (as
/// ESP-IDF resolves `CONFIG_PARTITION_TABLE_CUSTOM_FILENAME`).
fn sdkconfig_paths(defaults: &str) -> Vec<String> {
    defaults
        .lines()
        .filter_map(|line| line.trim().strip_prefix("CONFIG_")?.split_once('='))
        .filter_map(|(_, value)| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|value| value.starts_with("../"))
        .map(str::to_owned)
        .collect()
}

/// Whether `path` is one of `files` or a directory holding one.
fn exists(files: &BTreeMap<PathBuf, String>, path: &Path) -> bool {
    files.contains_key(path) || files.keys().any(|file| file.starts_with(path))
}

/// Each file outside the project directory `project` (absolute and normal)
/// that its CMake files or sdkconfig defaults read and its `shared` files
/// do not name, or that cannot be found, in the files `files` holds by
/// their normal paths.
fn unnamed_outside_files(
    files: &BTreeMap<PathBuf, String>,
    project: &Path,
    shared: &[PathBuf],
) -> Vec<String> {
    let mut problems = Vec::new();
    let shared = shared
        .iter()
        .filter_map(|file| {
            let path = normal(&project.join(file));
            if exists(files, &path) {
                Some(path)
            } else {
                problems.push(format!("shared {}: not found", file.display()));
                None
            }
        })
        .collect::<Vec<_>>();
    let mut reads = Vec::new();
    let mut defaults = vec![project.join("sdkconfig.defaults")];
    for (directory, file) in [
        (project.to_owned(), "CMakeLists.txt"),
        (project.join("main"), "main/CMakeLists.txt"),
    ] {
        let Some(cmake) = files.get(&project.join(file)) else {
            continue;
        };
        let (paths, defaults_files) = cmake_paths(cmake);
        for path in paths {
            reads.push((format!("{file} names {path}"), directory.join(&path)));
        }
        defaults.extend(defaults_files.iter().map(|path| directory.join(path)));
    }
    for file in defaults {
        let Some(text) = files.get(&normal(&file)) else {
            continue;
        };
        for path in sdkconfig_paths(text) {
            reads.push((
                format!("{} names {path}", file.display()),
                project.join(&path),
            ));
        }
    }
    for (origin, path) in reads {
        let resolved = normal(&path);
        if !exists(files, &resolved) {
            problems.push(format!("{origin}: not found"));
            continue;
        }
        // A directory (a component's include path) is read through its
        // files, which name themselves.
        if files.contains_key(&resolved)
            && !resolved.starts_with(project)
            && !shared.contains(&resolved)
        {
            problems.push(format!("{origin}, which `shared` does not name"));
        }
    }
    problems
}

/// Every file below `directory` of the tree `fs` holds, by its path, with
/// its text where it is UTF-8 (empty otherwise).
fn files_below(fs: &dyn FileSystem, directory: &Path, files: &mut BTreeMap<PathBuf, String>) {
    let Ok(names) = fs.read_dir(directory) else {
        return;
    };
    for name in names {
        let path = directory.join(name);
        match fs.metadata(&path).map(|metadata| metadata.kind) {
            Ok(Kind::Directory) => files_below(fs, &path, files),
            Ok(Kind::File) => {
                let text = fs
                    .read(&path)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_default();
                files.insert(path, text);
            }
            _ => {}
        }
    }
}

/// What a project reads, from the trees of the peers, the references and
/// the chips' facts below `root` of the tree `fs` holds.
fn readable(fs: &dyn FileSystem, root: &Path) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    for tree in ["tools/lab/peers", "tools/vendor/references", "chips"] {
        files_below(fs, &root.join(tree), &mut files);
    }
    files
}

#[test]
fn every_tracked_entry_names_the_outside_files_its_build_reads() {
    let root = Host
        .canonicalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .expect("repository root");
    let entries = catalog::entries(&Host, &root).expect("the build accepts the catalog");
    assert!(!entries.is_empty());
    let files = readable(&Host, &root);
    for entry in entries {
        let project = root.join(&entry.directory);
        let problems = unnamed_outside_files(&files, &project, &entry.shared);
        assert!(problems.is_empty(), "{}: {problems:#?}", project.display());
    }
}

/// The entries and the problems of the tree that `files` (path and text)
/// lay out below `root`, with the one project `project` whose manifest
/// names `shared`.
fn checked(
    root: &Path,
    project: &Path,
    shared: &[&str],
    files: &[(PathBuf, String)],
) -> Vec<String> {
    let fs = Memory::new();
    let shared = shared
        .iter()
        .map(|path| format!("{path:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let manifest = format!(
        "image = \"peer\"\nchip = \"esp32s31\"\npins = \"esp32s31\"\nshared = [{shared}]\n"
    );
    fs.put(&project.join("firmware.toml"), manifest.as_bytes())
        .expect("the manifest");
    for (path, text) in files {
        fs.put(path, text.as_bytes()).expect("a file of the tree");
    }
    let entries = catalog::entries(&fs, root).expect("the build accepts the catalog");
    assert_eq!(entries.len(), 1, "{entries:?}");
    let entry = entries.first().expect("one entry");
    assert_eq!(root.join(&entry.directory), project);
    unnamed_outside_files(&readable(&fs, root), project, &entry.shared)
}

#[test]
fn the_outside_check_follows_sources_and_sdkconfig_references() {
    let root = Path::new("/r");
    let project = Path::new("/r/tools/lab/peers/peer");
    let table = "/r/soc/espressif/chip-a/vendor/esp-idf/partitions/applications.csv";
    let reference = "../../../../soc/espressif/chip-a/vendor/esp-idf/partitions/applications.csv";
    let check = |shared: &[&str], cmake: &str, main: &str, extra: &[(&str, &str)]| {
        let files = [
            (
                PathBuf::from(table),
                "ota_0, app, ota_0, 0x20000, 0x400000,\n",
            ),
            (project.join("CMakeLists.txt"), cmake),
            (project.join("main/CMakeLists.txt"), main),
        ]
        .into_iter()
        .chain(
            extra
                .iter()
                .map(|(path, text)| (PathBuf::from(path), *text)),
        )
        .map(|(path, text)| (path, text.to_owned()))
        .chain([(
            project.join("sdkconfig.defaults"),
            format!("CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=\"{reference}\"\n"),
        )])
        .collect::<Vec<_>>();
        checked(root, project, shared, &files)
    };
    let problems = check(&[], "", "", &[]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems
            .first()
            .is_some_and(|problem| problem.contains("applications.csv")),
        "{problems:?}"
    );
    assert!(check(&[reference], "", "", &[]).is_empty());
    // A source outside the project, named or not.
    let source = [("/r/tools/lab/peers/other/main/x.c", "x")];
    let main = "idf_component_register(SRCS \"../../other/main/x.c\")\n";
    assert_eq!(check(&[reference], "", main, &source).len(), 1);
    let both = [reference, "../other/main/x.c"];
    assert!(check(&both, "", main, &source).is_empty());
    // A defaults file another project's CMake file names is read too.
    let defaults = format!("CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=\"{reference}\"\n");
    let other = [
        source.first().copied().expect("a source"),
        (
            "/r/tools/lab/peers/other/sdkconfig.defaults",
            defaults.as_str(),
        ),
    ];
    let cmake =
        "set(SDKCONFIG_DEFAULTS \"${CMAKE_CURRENT_LIST_DIR}/../other/sdkconfig.defaults\")\n";
    let problems = check(&both, cmake, main, &other);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems
            .first()
            .is_some_and(|problem| problem.contains("sdkconfig.defaults")),
        "{problems:?}"
    );
    let all = [
        reference,
        "../other/main/x.c",
        "../other/sdkconfig.defaults",
    ];
    assert!(check(&all, cmake, main, &other).is_empty());
    // A directory outside the project is found through its files, and
    // needs no name of its own.
    let include = "idf_component_register(INCLUDE_DIRS \"../../other/main\")\n";
    assert!(check(&[reference], "", include, &source).is_empty());
    assert_eq!(check(&[reference], "", include, &[]).len(), 1);
    // A shared file that does not exist is a problem too.
    assert!(
        check(&[reference, "../other/gone.c"], "", "", &[])
            .iter()
            .any(|problem| problem.contains("gone.c"))
    );
}

#[test]
fn a_manifest_the_build_refuses_fails_the_catalog() {
    let root = Path::new("/r");
    let fs = Memory::new();
    let valid = "image = \"peer\"\nchip = \"esp32s31\"\npins = \"esp32s31\"\n";
    fs.put(
        &root.join("tools/lab/peers/a/firmware.toml"),
        valid.as_bytes(),
    )
    .expect("a manifest");
    assert!(catalog::entries(&fs, root).is_ok());
    // A key the build does not know (a typo of `hold`).
    let unknown = format!("{valid}holds = \"x\"\n");
    fs.put(
        &root.join("tools/lab/peers/a/firmware.toml"),
        unknown.as_bytes(),
    )
    .expect("a manifest");
    assert!(catalog::entries(&fs, root).is_err());
    // An image named twice.
    fs.put(
        &root.join("tools/lab/peers/a/firmware.toml"),
        valid.as_bytes(),
    )
    .expect("a manifest");
    fs.put(
        &root.join("tools/vendor/references/esp32s31/b/firmware.toml"),
        valid.as_bytes(),
    )
    .expect("a manifest");
    assert!(catalog::entries(&fs, root).is_err());
}
