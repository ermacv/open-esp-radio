//! Every tracked ESP-IDF catalog entry (a `firmware.toml` in
//! `tools/lab/peers/<project>/` or `tools/vendor/references/<chip>/<project>/`)
//! names in its manifest's `shared` each file outside its directory that its
//! CMake files or sdkconfig defaults read, so the file takes part in its
//! build recipe (`tools/image/build`, `esp_idf::catalog`).
//!
//! The set of the catalog's projects and the files they read is the
//! subject: the test walks the checkout through `Host`; the synthetic
//! cases walk a `Memory` tree the same way.
#![allow(clippy::expect_used, reason = "test code: a test may panic")]

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Host, Kind, Memory};

/// A catalog manifest's name.
const MANIFEST: &str = "firmware.toml";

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

/// The directories in `directory` of the tree `fs` holds, sorted.
fn subdirectories(fs: &dyn FileSystem, directory: &Path) -> Vec<PathBuf> {
    let Ok(names) = fs.read_dir(directory) else {
        return Vec::new();
    };
    let mut directories = names
        .into_iter()
        .map(|name| directory.join(name))
        .filter(|path| {
            fs.kind(path)
                .is_ok_and(|kind| kind == Some(Kind::Directory))
        })
        .collect::<Vec<_>>();
    directories.sort();
    directories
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

/// The catalog's projects below the repository `root` of the tree `fs`
/// holds: the directories of the peers and of each chip's references that
/// hold a manifest.
fn projects(fs: &dyn FileSystem, root: &Path) -> Vec<PathBuf> {
    let mut projects = subdirectories(fs, &root.join("tools/lab/peers"));
    for chip in subdirectories(fs, &root.join("tools/vendor/references")) {
        projects.extend(subdirectories(fs, &chip));
    }
    projects
        .into_iter()
        .filter(|project| {
            fs.kind(&project.join(MANIFEST))
                .is_ok_and(|kind| kind == Some(Kind::File))
        })
        .collect()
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
    let projects = projects(&Host, &root);
    assert!(!projects.is_empty());
    let files = readable(&Host, &root);
    for project in projects {
        let manifest: toml::Value =
            toml::from_str(files.get(&project.join(MANIFEST)).expect("a manifest"))
                .expect("a valid manifest");
        let shared = manifest
            .get("shared")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .map(|file| PathBuf::from(file.as_str().expect("a shared path")))
            .collect::<Vec<_>>();
        let problems = unnamed_outside_files(&files, &project, &shared);
        assert!(problems.is_empty(), "{}: {problems:#?}", project.display());
    }
}

#[test]
fn the_outside_check_follows_sources_and_sdkconfig_references() {
    let root = Path::new("/r");
    let project = Path::new("/r/tools/lab/peers/peer");
    let table = "/r/chips/chip-a/facts/partitions/applications.csv";
    let reference = "../../../../chips/chip-a/facts/partitions/applications.csv";
    let check = |shared: &[&str], cmake: &str, main: &str, extra: &[(&str, &str)]| {
        let fs = Memory::new();
        let defaults = format!("CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=\"{reference}\"\n");
        let files = [
            (
                PathBuf::from(table),
                "ota_0, app, ota_0, 0x20000, 0x400000,\n",
            ),
            (project.join(MANIFEST), ""),
            (project.join("CMakeLists.txt"), cmake),
            (project.join("main/CMakeLists.txt"), main),
            (project.join("sdkconfig.defaults"), defaults.as_str()),
        ];
        let extra = extra
            .iter()
            .map(|(path, text)| (PathBuf::from(path), *text));
        for (path, text) in files.into_iter().chain(extra) {
            fs.put(&path, text.as_bytes()).expect("a file of the tree");
        }
        // The one project is the directory with a manifest.
        assert_eq!(projects(&fs, root), [project]);
        let shared = shared.iter().map(PathBuf::from).collect::<Vec<_>>();
        unnamed_outside_files(&readable(&fs, root), project, &shared)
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
