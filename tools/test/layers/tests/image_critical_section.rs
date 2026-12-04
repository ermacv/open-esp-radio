//! Every firmware package that reaches the platform runtime declares its
//! critical-section hart as the boot role, which the image pipeline
//! resolves from the chip facts (`tools/image/build`, `critical_section`).
//!
//! The set of the workspace's manifests is the subject: the test walks the
//! members of the root manifest through `Host`; the synthetic case walks a
//! `Memory` tree the same way.
#![allow(clippy::expect_used, reason = "test code: a test may panic")]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use oer_tools_os_durable::{FileSystem, Host, Memory};

/// The directories of image packages (`oer_tools_image_build::images`'s
/// `DIRECTORIES`), and the chips' bootstraps.
const IMAGE_DIRECTORIES: [&str; 3] = ["examples", "hil/images", "hil/probes"];

/// The package whose dependents are runtime images.
const RUNTIME: &str = "oer-chips-family-platform-runtime";

/// The key an image declares its critical-section hart by.
const KEY: &str = "critical-section-hart";

/// The `[package]` tables of the firmware members (`members`, by path, of
/// the workspace manifest `workspace`) that depend on the runtime, directly,
/// for a target, through the workspace's dependencies or through another
/// member.
fn runtime_images(
    workspace: &toml::Value,
    members: &BTreeMap<String, toml::Value>,
) -> Vec<toml::Value> {
    let inherited = workspace
        .get("workspace")
        .and_then(|table| table.get("dependencies"));
    let mut packages = BTreeMap::new();
    for (member, manifest) in members {
        let scopes = std::iter::once(manifest).chain(
            manifest
                .get("target")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(|targets| targets.values()),
        );
        let dependencies: Vec<String> = scopes
            .filter_map(|scope| scope.get("dependencies").and_then(toml::Value::as_table))
            .flat_map(|dependencies| dependencies.iter())
            .map(|(name, spec)| {
                let spec = if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
                    inherited
                        .and_then(|dependencies| dependencies.get(name))
                        .expect("an inherited dependency")
                } else {
                    spec
                };
                spec.get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(name)
                    .to_owned()
            })
            .collect();
        let firmware = IMAGE_DIRECTORIES
            .iter()
            .any(|images| Path::new(member).starts_with(images))
            || Path::new(member).ends_with("bootstrap");
        let package = manifest.get("package").expect("a package table");
        packages.insert(
            package
                .get("name")
                .and_then(toml::Value::as_str)
                .expect("package name")
                .to_owned(),
            (package.clone(), dependencies, firmware),
        );
    }
    packages
        .iter()
        .filter_map(|(name, (package, _, firmware))| {
            if !firmware {
                return None;
            }
            let mut pending = vec![name.as_str()];
            let mut visited = BTreeSet::new();
            while let Some(dependency) = pending.pop() {
                if dependency == RUNTIME {
                    return Some(package.clone());
                }
                if visited.insert(dependency)
                    && let Some((_, dependencies, _)) = packages.get(dependency)
                {
                    pending.extend(dependencies.iter().map(String::as_str));
                }
            }
            None
        })
        .collect()
}

/// The hart role `package` declares, if any.
fn declared(package: &toml::Value) -> Option<&str> {
    package
        .get("metadata")?
        .get("open-radio")?
        .get(KEY)?
        .as_str()
}

fn parse(text: &str) -> toml::Value {
    toml::from_str(text).expect("valid TOML")
}

/// The workspace manifest below `root` of the tree `fs` holds, and its
/// members' manifests by their paths.
fn manifests(fs: &dyn FileSystem, root: &Path) -> (toml::Value, BTreeMap<String, toml::Value>) {
    let read = |path: &Path| {
        parse(&String::from_utf8(fs.read(path).expect("read a manifest")).expect("UTF-8"))
    };
    let workspace = read(&root.join("Cargo.toml"));
    let members = workspace
        .get("workspace")
        .and_then(|table| table.get("members"))
        .and_then(toml::Value::as_array)
        .expect("members")
        .iter()
        .map(|member| {
            let member = member.as_str().expect("member path");
            (
                member.to_owned(),
                read(&root.join(member).join("Cargo.toml")),
            )
        })
        .collect();
    (workspace, members)
}

#[test]
fn every_runtime_dependent_image_declares_the_fact_derived_boot_role() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (workspace, members) = manifests(&Host, &root);
    let packages = runtime_images(&workspace, &members);
    assert!(!packages.is_empty());
    for package in packages {
        assert_eq!(
            declared(&package),
            Some("boot"),
            "{:?}",
            package.get("name")
        );
    }
}

#[test]
fn discovery_includes_new_target_and_inherited_dependencies_without_metadata() {
    let fs = Memory::new();
    let root = Path::new("/tree");
    let workspace = r#"
[workspace]
members = ["examples/new", "hil/probes/new", "tools/host", "chips/adapter"]
[workspace.dependencies]
rt = { package = "oer-chips-family-platform-runtime", version = "0.1" }
"#;
    fs.put(&root.join("Cargo.toml"), workspace.as_bytes())
        .expect("the workspace manifest");
    for (member, text) in [
        (
            "examples/new",
            r#"
[package]
name = "new-app"
[dependencies]
adapter = "0.1"
"#,
        ),
        (
            "hil/probes/new",
            r#"
[package]
name = "new-probe"
[target.'cfg(target_arch = "riscv32")'.dependencies]
rt = { package = "oer-chips-family-platform-runtime", version = "0.1" }
"#,
        ),
        (
            "chips/adapter",
            r#"
[package]
name = "adapter"
[dependencies]
rt.workspace = true
"#,
        ),
        (
            "tools/host",
            r#"
[package]
name = "host-tool"
[dependencies]
oer-chips-family-platform-runtime = "0.1"
"#,
        ),
    ] {
        fs.put(&root.join(member).join("Cargo.toml"), text.as_bytes())
            .expect("a member manifest");
    }
    let (workspace, members) = manifests(&fs, root);
    let packages = runtime_images(&workspace, &members);
    let names = packages
        .iter()
        .map(|package| {
            package
                .get("name")
                .and_then(toml::Value::as_str)
                .expect("name")
        })
        .collect::<BTreeSet<_>>();
    // The application through a member, the probe for its target; the host
    // tool and the library are no images.
    assert_eq!(names, BTreeSet::from(["new-app", "new-probe"]));
    // Neither declares its hart: the repository test refuses them.
    assert!(packages.iter().all(|package| declared(package).is_none()));
}
