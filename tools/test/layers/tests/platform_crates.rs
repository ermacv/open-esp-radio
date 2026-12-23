#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "test code: a test may panic"
)]
//! No esp-* or vendor PAC dependency in the S31 workspace. Host espflash stays.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use oer_os_files::{FileSystem, Host, Kind, Memory};

/// Only build outputs and Git internals are skipped.
const SKIPPED: [&str; 2] = ["target", ".git"];

/// Where a manifest's package builds: the developer's machine allows the
/// host tools' image-format dependency.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Host,
    Target,
}

fn dependency_uses(name: &str, spec: &toml::Value, side: Side) -> usize {
    let package = spec
        .get("package")
        .and_then(toml::Value::as_str)
        .unwrap_or(name);
    let from_fork = spec
        .get("git")
        .and_then(toml::Value::as_str)
        .is_some_and(|url| url.contains("/esp-hal") || url.contains("/esp-pacs"));
    usize::from(
        package.starts_with("esp-")
            || package.starts_with("esp32")
            || from_fork
            || (package == "espflash" && side == Side::Target),
    )
}

fn manifest_uses(value: &toml::Value, side: Side) -> usize {
    let Some(table) = value.as_table() else {
        return 0;
    };
    let mut count = 0;
    for (key, child) in table {
        match (key.as_str(), child.as_table()) {
            ("dependencies" | "dev-dependencies" | "build-dependencies", Some(dependencies)) => {
                count += dependencies
                    .iter()
                    .map(|(name, spec)| dependency_uses(name, spec, side))
                    .sum::<usize>();
            }
            ("patch", Some(sources)) => {
                for patches in sources.values().filter_map(toml::Value::as_table) {
                    count += patches
                        .iter()
                        .map(|(name, spec)| dependency_uses(name, spec, side))
                        .sum::<usize>();
                }
            }
            _ => count += manifest_uses(child, side),
        }
    }
    count
}

fn visit(fs: &dyn FileSystem, directory: &Path, files: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("source tree is readable") {
        let path = directory.join(&name);
        let name = name.to_string_lossy();
        if fs
            .metadata(&path)
            .is_ok_and(|metadata| metadata.kind == Kind::Directory)
        {
            if !SKIPPED.contains(&name.as_ref()) {
                visit(fs, &path, files);
            }
        } else if name == "Cargo.toml" {
            files.push(path);
        }
    }
}

/// Uses per file below `root` in the tree `fs` holds, only files that have
/// any.
fn scan(fs: &dyn FileSystem, root: &Path) -> BTreeMap<String, usize> {
    let mut files = Vec::new();
    visit(fs, root, &mut files);
    files
        .into_iter()
        .filter_map(|path| {
            let text = String::from_utf8(fs.read(&path).ok()?).ok()?;
            let below = path.strip_prefix(root).expect("file is below root");
            let host = [
                "os", "tools", "build", "analysis", "board", "lab", "hil/host",
            ]
            .iter()
            .any(|root| below.starts_with(root));
            let side = if host { Side::Host } else { Side::Target };
            let count = manifest_uses(
                &toml::from_str::<toml::Value>(&text).expect("manifest parses"),
                side,
            );
            let relative = path.strip_prefix(root).expect("file is below root");
            (count != 0).then(|| (relative.to_string_lossy().into_owned(), count))
        })
        .collect()
}

#[test]
fn the_workspace_has_no_esp_dependencies() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let found = scan(&Host, &root);
    assert!(
        found.is_empty(),
        "esp-* and esp-pacs dependencies are forbidden: {found:?}"
    );
}

#[test]
fn aliases_target_dependencies_and_patches_cannot_hide_esp_packages() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
esp-hal = { workspace = true }
alias = { package = "esp-config", version = "1" }
espflash = "4"
[target.'cfg(target_os = "none")'.dependencies]
pac = { package = "esp32s31", version = "1" }
[patch.crates-io]
other = { git = "https://github.com/ermacv/esp-pacs" }
"#,
    )
    .expect("manifest");
    assert_eq!(manifest_uses(&manifest, Side::Host), 4);
}

#[test]
fn host_espflash_and_our_packages_are_allowed() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
espflash = "4"
oer-soc-espressif-family-boot = { path = "boot" }
"#,
    )
    .expect("manifest");
    assert_eq!(manifest_uses(&manifest, Side::Host), 0);
}

#[test]
fn espflash_is_a_host_tool_only() {
    let manifest: toml::Value =
        toml::from_str("[dependencies]\nespflash = \"4\"\n").expect("manifest");
    assert_eq!(manifest_uses(&manifest, Side::Target), 1);
}

/// The `esp-*` packages host `espflash` pulls in, which no other package may
/// depend on:
/// - `esp-idf-part`: the image format (ESP-IDF partition tables and images);
/// - `esp-metadata-generated`: its chip metadata (the memory regions by which
///   espflash places an image's segments).
const ESPFLASH_ONLY: [&str; 2] = ["esp-idf-part", "esp-metadata-generated"];

/// What the lock `text` holds against the rule: each package other than
/// `espflash` that depends on one of [`ESPFLASH_ONLY`], and each other
/// `esp-*` or `esp32*` package.
fn lock_refusals(text: &str) -> Vec<String> {
    let lock: toml::Value = toml::from_str(text).expect("lock parses");
    let packages = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .expect("locked packages");
    let mut refusals = Vec::new();
    for package in packages {
        let name = package
            .get("name")
            .and_then(toml::Value::as_str)
            .expect("package name");
        if name == "espflash" {
            continue;
        }
        let dependencies = package
            .get("dependencies")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .filter_map(|dependency| dependency.split(' ').next());
        for dependency in dependencies {
            if ESPFLASH_ONLY.contains(&dependency) {
                refusals.push(format!("{name} depends on {dependency}"));
            }
        }
        if !ESPFLASH_ONLY.contains(&name) && (name.starts_with("esp-") || name.starts_with("esp32"))
        {
            refusals.push(format!("forbidden locked package: {name}"));
        }
    }
    refusals
}

#[test]
fn the_lock_has_no_vendor_platform_packages() {
    assert_eq!(
        lock_refusals(include_str!("../../../../Cargo.lock")),
        Vec::<String>::new()
    );
}

#[test]
fn only_espflash_depends_on_its_two_host_packages_and_no_other_esp_package_is_locked() {
    let espflash = r#"version = 4

[[package]]
name = "espflash"
version = "4.7.0"
dependencies = ["esp-idf-part", "esp-metadata-generated"]

[[package]]
name = "esp-idf-part"
version = "0.6.0"

[[package]]
name = "esp-metadata-generated"
version = "0.5.3"
"#;
    assert_eq!(lock_refusals(espflash), Vec::<String>::new());
    for dependency in ESPFLASH_ONLY {
        let lock = format!(
            "{espflash}\n[[package]]\nname = \"oer-tools-other\"\nversion = \"0.1.0\"\ndependencies = [\"{dependency} 0.1.0\"]\n"
        );
        assert_eq!(
            lock_refusals(&lock),
            [format!("oer-tools-other depends on {dependency}")]
        );
    }
    for name in ["esp-hal", "esp32s3"] {
        let lock = format!("{espflash}\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n");
        assert_eq!(
            lock_refusals(&lock),
            [format!("forbidden locked package: {name}")]
        );
    }
}

#[test]
fn facts_and_raw_pac_manifests_cannot_hide_platform_dependencies() {
    let fs = Memory::new();
    let root = Path::new("/tree");
    for path in ["soc/espressif/facts", "soc/espressif/pac-raw"] {
        fs.put(
            &root.join(path).join("Cargo.toml"),
            b"[dependencies]\nesp-config = \"1\"\n",
        )
        .expect("manifest");
    }
    assert_eq!(scan(&fs, root).len(), 2);
}
