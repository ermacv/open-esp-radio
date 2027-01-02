//! The sans-IO crates, and what they never depend on.

use crate::boundary::below_the_boundary;
use crate::edges::forbidden_edges;
use crate::roles::{Role, role};
use crate::tree::{
    Member, normal_dependencies, packages, read_toml, root, workspace_dependency_graph,
    workspace_members,
};
use crate::units::beside_the_soc;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Whether the package of `manifest` is sans-IO: it says so itself,
/// `layer = "sans-io"` in `[package.metadata.open-radio]`.
pub(crate) fn sans_io(manifest: &toml::Value) -> bool {
    manifest
        .get("package")
        .and_then(|package| package.get("metadata"))
        .and_then(|metadata| metadata.get("open-radio"))
        .and_then(|open_radio| open_radio.get("layer"))
        .and_then(toml::Value::as_str)
        == Some("sans-io")
}

/// The values of `layer` in `[package.metadata.open-radio]`: `sans-io`,
/// which [`sans_io`] reads.
const LAYERS: &[&str] = &["sans-io"];

/// The pipeline refuses a key that nobody knows in the manifest of an image that it builds. Here every package of the
/// tree is held to the same names: a misspelt `layer` would take a crate out of the rules in silence.
#[test]
fn every_key_of_a_package_s_open_radio_table_is_a_known_one() {
    let mut declared = 0_usize;
    let mut refused = Vec::new();
    for (path, manifest) in packages(&root()) {
        let package = manifest.get("package");
        let Some(table) = package
            .and_then(|package| package.get("metadata"))
            .and_then(|metadata| metadata.get("open-radio"))
        else {
            continue;
        };
        declared += 1;
        let name = package
            .and_then(|package| package.get("name"))
            .and_then(toml::Value::as_str)
            .unwrap_or(&path);
        if let Err(error) = oer_build_image_build::manifest::check(name, table) {
            refused.push(std::format!("{path}: {error}"));
        }
    }
    assert!(declared > 0, "no package declares anything");
    assert!(refused.is_empty(), "{refused:#?}");
}

#[test]
fn every_declared_layer_is_a_known_one() {
    let unknown = packages(&root())
        .into_iter()
        .filter_map(|(path, manifest)| {
            let layer = manifest
                .get("package")?
                .get("metadata")?
                .get("open-radio")?
                .get("layer")?;
            (!layer.as_str().is_some_and(|layer| LAYERS.contains(&layer)))
                .then(|| std::format!("{path}: {layer}"))
        })
        .collect::<Vec<_>>();
    assert!(unknown.is_empty(), "unknown layers: {unknown:?}");
}

/// Whether the package at `path` must declare it is sans-IO: every package
/// under `protocols/`, those of a unit beside the SoC ([`beside_the_soc`]), a unit's order,
/// and every one under `portable/` above the unsafe boundary but the models,
/// which stand in for the hardware in a test.
fn must_be_sans_io(root: &Path, path: &str) -> bool {
    path.starts_with("protocols/")
        || beside_the_soc(root, path)
        || role(path) == Some(Role::UnitOrder)
        || (path.starts_with("portable/")
            && role(path) != Some(Role::TestSupport)
            && !below_the_boundary(path))
}

#[test]
fn every_protocol_part_and_portable_package_above_the_boundary_declares_it_is_sans_io() {
    let root = root();
    let undeclared = packages(&root)
        .into_iter()
        .filter(|(path, manifest)| must_be_sans_io(&root, path) && !sans_io(manifest))
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    assert!(
        undeclared.is_empty(),
        "packages under protocols/ or portable/ above the unsafe boundary, or of a unit \
         beside the SoC, without \
         `layer = \"sans-io\"`: {undeclared:?}"
    );
}

/// A package a sans-IO crate never reaches: a terminal-fault or platform
/// owner, by a part of its name, and the architecture's instructions
/// (`oer-portable-machine-riscv`) by its exact name. A package whose name merely
/// holds `riscv` is not one: the ISA string's reader
/// (`oer-portable-machine-isa`) is portable data, and the `riscv-*` crates of
/// `analysis` are host tools, which no product reaches
/// (`no_product_package_reaches_a_host_tool`).
fn forbidden_dependency(name: &str) -> bool {
    name.split('-')
        .any(|part| ["fatal", "reset", "pac", "mmio"].contains(&part))
        || (name.starts_with("oer-soc-")
            && (name.ends_with("-root") || name.ends_with("-platform")))
        || name.contains("retained-record")
        || name == "oer-portable-machine-riscv"
}

pub(crate) fn forbidden_paths(
    graph: &BTreeMap<String, BTreeSet<String>>,
    start: &str,
    forbidden: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut pending = vec![vec![start.to_owned()]];
    let mut visited = BTreeSet::new();
    let mut found = Vec::new();
    while let Some(path) = pending.pop() {
        let name = path.last().expect("nonempty dependency path");
        if !visited.insert(name.clone()) {
            continue;
        }
        if name != start && forbidden(name) {
            found.push(path.join(" -> "));
        } else if let Some(dependencies) = graph.get(name) {
            for dependency in dependencies {
                let mut next = path.clone();
                next.push(dependency.clone());
                pending.push(next);
            }
        } else {
            // Outside the graph: it leads nowhere.
        }
    }
    found.sort();
    found
}

#[test]
fn sans_io_has_no_normal_dependency_on_platform_or_terminal_fault_owners() {
    let packages = packages(&root());
    let graph = workspace_dependency_graph();
    let violations = packages
        .iter()
        .filter(|(_, manifest)| sans_io(manifest))
        .flat_map(|(_, manifest)| {
            forbidden_paths(
                &graph,
                manifest["package"]["name"].as_str().expect("name"),
                forbidden_dependency,
            )
        })
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "forbidden normal dependencies:\n{}",
        violations.join("\n")
    );
}

/// A protocol computes by the engines it is lent and names none: which one hashes, encrypts or
/// multiplies is the composition's word. What its tests lend is not its product's.
#[test]
fn no_protocol_reaches_a_software_engine_of_its_own() {
    let graph = workspace_dependency_graph();
    let violations = packages(&root())
        .iter()
        .filter(|(path, _)| path.starts_with("protocols/") && !path.contains("/testing/"))
        .flat_map(|(_, manifest)| {
            forbidden_paths(
                &graph,
                manifest["package"]["name"].as_str().expect("name"),
                |name| name.starts_with("oer-portable-crypto-software-"),
            )
        })
        .collect::<Vec<_>>();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn a_sans_io_package_reaches_the_isa_reader_and_neither_the_instructions_nor_a_riscv_tool() {
    let facts = "build/chip/facts";
    assert!(sans_io(&read_toml(&root().join(facts).join("Cargo.toml"))));
    let graph = |dependency: &str| {
        BTreeMap::from([
            ("facts".to_owned(), BTreeSet::from([dependency.to_owned()])),
            (dependency.to_owned(), BTreeSet::new()),
        ])
    };
    // The architecture's instructions: refused by name.
    assert_eq!(
        forbidden_paths(
            &graph("oer-portable-machine-riscv"),
            "facts",
            forbidden_dependency
        ),
        ["facts -> oer-portable-machine-riscv"]
    );
    // The ISA string's reader: taken.
    assert_eq!(
        forbidden_paths(
            &graph("oer-portable-machine-isa"),
            "facts",
            forbidden_dependency
        ),
        Vec::<String>::new()
    );
    // A riscv-* crate of the tools: not by its name any more, but by its
    // role: a sans-IO package, the facts' model among the tools, takes no
    // host tool.
    let decode = "analysis/riscv-decode";
    assert!(!forbidden_dependency("oer-analysis-riscv-decode"));
    let member = |path: &str, dependencies: &[&str]| Member {
        path: path.to_owned(),
        name: path.to_owned(),
        executable: false,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: BTreeSet::new(),
    };
    let isa = "portable/machine/isa";
    let members = [
        member(facts, &[isa, decode]),
        member(isa, &[]),
        member(decode, &[isa]),
    ];
    let sans_io_paths = BTreeSet::from([facts.to_owned(), isa.to_owned()]);
    assert_eq!(
        forbidden_edges(&members, sans_io_reaches_a_tool(&sans_io_paths)),
        BTreeSet::from([(facts.to_owned(), decode.to_owned())])
    );
    // The other parts still refuse.
    for name in [
        "oer-soc-espressif-esp32s31-root",
        "oer-soc-espressif-esp32s31-platform",
        "oer-portable-machine-mmio",
        "oer-soc-espressif-family-fatal",
    ] {
        assert!(forbidden_dependency(name), "{name}");
    }
}

/// A sans-IO package takes no host tool (role `Tool`) through a normal
/// dependency. A product package that is not sans-IO is held by
/// [`product_reaches_a_tool`]; this rule holds the sans-IO packages of
/// `tools/` (the facts' model) too.
fn sans_io_reaches_a_tool(sans_io: &BTreeSet<String>) -> impl Fn(&Member, &Member) -> bool + '_ {
    move |from, to| sans_io.contains(&from.path) && role(&to.path) == Some(Role::Tool)
}

#[test]
fn no_sans_io_package_reaches_a_host_tool() {
    let sans_io_paths = packages(&root())
        .into_iter()
        .filter(|(_, manifest)| sans_io(manifest))
        .map(|(path, _)| path)
        .collect::<BTreeSet<_>>();
    let found = forbidden_edges(&workspace_members(), sans_io_reaches_a_tool(&sans_io_paths));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn normal_dependency_graph_includes_aliases_inheritance_targets_and_optional_edges() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
alias = { workspace = true }
bridge = { version = "1", optional = true }
[dev-dependencies]
oer-portable-machine-mmio = "1"
[build-dependencies]
oer-portable-machine-riscv = "1"
[target.'cfg(target_os = "none")'.dependencies]
other = { package = "oer-chip-hal", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value =
        toml::from_str("[dependencies]\nalias = { package = 'oer-fatal', version = '1' }")
            .expect("workspace");
    assert_eq!(
        normal_dependencies(&manifest, &workspace),
        ["bridge", "oer-chip-hal", "oer-fatal"]
            .map(str::to_owned)
            .into()
    );
    let graph = BTreeMap::from([
        ("core".into(), BTreeSet::from(["bridge".into()])),
        (
            "bridge".into(),
            BTreeSet::from(["core".into(), "oer-retained-record".into()]),
        ),
    ]);
    assert_eq!(
        forbidden_paths(&graph, "core", forbidden_dependency),
        ["core -> bridge -> oer-retained-record"]
    );
    assert!(forbidden_paths(&graph, "unrelated", forbidden_dependency).is_empty());
}
