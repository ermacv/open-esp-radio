#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    elided_lifetimes_in_paths,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test code: a test may panic"
)]
//! Structural rules read from package manifests and sources: names, the
//! unsafe boundary, layer roles and their dependencies, protocol core/runtime
//! isolation from backends, and the HAL's atoms (`README.md`).

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use oer_os_files::{FileSystem, Host, Kind, Memory};
use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// Whether the crate root `source` takes an unstable feature, always or under
/// a condition.
fn takes_a_feature(source: &str) -> bool {
    fn names_a_feature(tokens: TokenStream) -> bool {
        let mut before = None;
        tokens.into_iter().any(|token| {
            let TokenTree::Group(group) = &token else {
                before = Some(token.to_string());
                return false;
            };
            group.delimiter() == Delimiter::Parenthesis
                && (before.as_deref() == Some("feature") || names_a_feature(group.stream()))
        })
    }
    let tokens: Vec<_> = source
        .parse::<TokenStream>()
        .expect("the crate root's tokens")
        .into_iter()
        .collect();
    tokens.windows(3).any(|window| match window {
        [
            TokenTree::Punct(hash),
            TokenTree::Punct(bang),
            TokenTree::Group(attribute),
        ] => hash.as_char() == '#' && bang.as_char() == '!' && names_a_feature(attribute.stream()),
        _ => false,
    })
}

/// `RUSTC_BOOTSTRAP` of `.cargo/config.toml` lists the crates that may take an
/// unstable feature when Cargo is run plainly, as CI's Clippy for the chip
/// runs it. A crate that takes one and is not listed builds as an image, whose
/// pipeline sets the variable itself, and fails there; a listed one that takes
/// none has a right it does not need.
#[test]
fn the_unstable_features_are_let_to_the_crates_that_take_them() {
    let root = root();
    let config = read_toml(&root.join(".cargo/config.toml"));
    let listed: BTreeSet<_> = config["env"]["RUSTC_BOOTSTRAP"]
        .as_str()
        .expect("the list of crates")
        .split(',')
        .map(str::to_owned)
        .collect();
    let taking: BTreeSet<_> = packages(&root)
        .into_iter()
        .filter(|(path, _)| {
            ["src/lib.rs", "src/main.rs"].iter().any(|file| {
                std::fs::read_to_string(root.join(path).join(file))
                    .is_ok_and(|source| takes_a_feature(&source))
            })
        })
        .map(|(path, _)| expected_name(&path).replace('-', "_"))
        .collect();
    assert_eq!(listed, taking, "RUSTC_BOOTSTRAP against the crates' roots");
}

#[test]
fn a_feature_is_seen_plain_and_under_a_condition_and_no_cargo_feature_is_one() {
    for source in [
        "#![feature(rustc_private)]",
        "#![no_std]\n#![cfg_attr(target_arch = \"riscv32\", feature(type_alias_impl_trait))]",
    ] {
        assert!(takes_a_feature(source), "{source}");
    }
    for source in [
        "#![cfg_attr(not(feature = \"group\"), no_std)]",
        "// #![feature(never_type)]\n#[cfg(feature = \"group\")]\nmod group;",
    ] {
        assert!(!takes_a_feature(source), "{source}");
    }
}

/// The name of the package at `path`: `oer-` and its whole path, the root
/// included; the application entry (`oer/`) is `oer`.
fn expected_name(path: &str) -> String {
    if path == "oer" {
        return "oer".to_owned();
    }
    format!("oer-{}", path.replace('/', "-"))
}

#[test]
fn the_name_follows_the_path() {
    for (path, name) in [
        ("portable/time/values", "oer-portable-time-values"),
        (
            "protocols/ieee80211/core/roles/sta",
            "oer-protocols-ieee80211-core-roles-sta",
        ),
        (
            "soc/espressif/esp32s31/drivers/radio/ieee80211",
            "oer-soc-espressif-esp32s31-drivers-radio-ieee80211",
        ),
        (
            "hil/probes/esp32s31-boot-smoke",
            "oer-hil-probes-esp32s31-boot-smoke",
        ),
        ("hil/scenarios/aes", "oer-hil-scenarios-aes"),
        ("hil/services/aes", "oer-hil-services-aes"),
        ("hil/scenarios/radio-pair", "oer-hil-scenarios-radio-pair"),
        ("hil/services/radio-pair", "oer-hil-services-radio-pair"),
        ("build/image/build", "oer-build-image-build"),
        ("build/image/bundle", "oer-build-image-bundle"),
        ("tools/fw", "oer-tools-fw"),
        (
            "build/image/compiler-facts",
            "oer-build-image-compiler-facts",
        ),
    ] {
        assert_eq!(expected_name(path), name);
    }
}

#[test]
fn compiler_imports_stay_in_the_reporter_and_its_private_bridge() {
    let manifest: toml::Value = toml::from_str(include_str!(
        "../../../../build/image/compiler-facts/Cargo.toml"
    ))
    .expect("the compiler reporter has a manifest");
    assert_eq!(
        manifest["package"]["name"].as_str(),
        Some(expected_name("build/image/compiler-facts").as_str())
    );
    let main = include_str!("../../../../build/image/compiler-facts/src/main.rs");
    assert!(main.contains("#![forbid(unsafe_code)]"));
    assert!(main.contains("#![feature(rustc_private)]"));
    for source in [
        main,
        include_str!("../../../../build/image/compiler-facts/src/report.rs"),
        include_str!("../../../../build/image/compiler-facts/build.rs"),
    ] {
        assert!(!source.contains("rustc_internal::"));
        for line in source
            .lines()
            .filter(|line| line.starts_with("extern crate rustc_"))
        {
            assert_eq!(line, "extern crate rustc_public;");
        }
    }
    let bridge = include_str!("../../../../build/image/compiler-facts/src/bridge.rs");
    assert!(bridge.contains("extern crate rustc_driver;"));
    assert!(!bridge.contains(".layout()") && !bridge.contains("instance_mir"));
}

/// The packages below the unsafe boundary, by directory or, ending in `/`, by
/// a folder of packages. `docs/unsafe.md` says of each what its blocks argue
/// from; every other package forbids unsafe code. The owner alone adds one.
const BELOW_THE_BOUNDARY: &[&str] = &[
    "soc/espressif/esp32s31/pac",
    "soc/espressif/esp32s31/hal",
    "soc/espressif/esp32s31/platform/board",
    "soc/espressif/family/platform/bootstrap",
    "soc/espressif/family/contracts/layout",
    "soc/espressif/family/platform/runtime",
    "soc/espressif/family/platform/executor",
    "portable/memory/dma",
    "portable/memory/hand-over",
    "portable/memory/placement",
    "portable/memory/waker",
    "portable/machine/mmio",
    "portable/machine/riscv",
    "soc/espressif/family/interrupt-table",
    "os/process",
    "os/serial",
    "soc/espressif/esp32s31/bootstrap",
    "soc/espressif/esp32s31/drivers/psram",
    "hil/probes/",
];

/// The homes whose library's tests Miri does not run, by the boundary's
/// entry, each with why. Every other one is run by CI's `miri` job, a new one
/// from the day it is below the boundary.
const OUTSIDE_MIRI: &[(&str, &str)] = &[
    (
        "soc/espressif/esp32s31/pac",
        "its library has no test: its one block is the chip's claim",
    ),
    (
        "soc/espressif/esp32s31/hal",
        "the receive ring's tests write as the hardware by the static's own pointer, which the \
         arena's exclusive borrow forbids them, and its 725 tests would take some quarter of an hour",
    ),
    (
        "soc/espressif/esp32s31/platform/board",
        "its library has no test: its blocks are the chip's",
    ),
    (
        "os/process",
        "its tests start processes and join their pipes, which Miri does not run",
    ),
    ("os/serial", "its library has no test: it opens a port"),
    (
        "soc/espressif/esp32s31/bootstrap",
        "it is built for the chip alone",
    ),
    (
        "soc/espressif/esp32s31/drivers/psram",
        "its one block is the slice over the mapped window, which its tests do not make, and \
         they take some five minutes",
    ),
    ("hil/probes/", "a probe is built for the chip alone"),
];

/// The packages, by name, whose tests Miri runs: those below the boundary
/// that [`OUTSIDE_MIRI`] does not name.
fn miri_packages() -> Vec<String> {
    packages(&root())
        .into_iter()
        .filter(|(path, _)| {
            below_the_boundary(path)
                && !OUTSIDE_MIRI.iter().any(|(entry, _)| {
                    path == entry || path.starts_with(entry) && entry.ends_with('/')
                })
        })
        .filter_map(|(_, manifest)| {
            Some(manifest.get("package")?.get("name")?.as_str()?.to_owned())
        })
        .collect()
}

#[test]
fn every_home_outside_miri_is_a_home_and_some_are_inside() {
    for (entry, why) in OUTSIDE_MIRI {
        assert!(
            BELOW_THE_BOUNDARY.contains(entry),
            "{entry} is not below the boundary: its entry goes"
        );
        assert!(!why.is_empty());
    }
    let packages = miri_packages();
    for home in ["oer-portable-memory-dma", "oer-portable-memory-placement"] {
        assert!(packages.iter().any(|package| package == home), "{home}");
    }
}

/// CI's `miri` job reads what this prints, a line `miri: <package>` each.
#[test]
#[ignore = "prints the packages whose tests CI runs under Miri"]
fn print_the_packages_miri_runs() {
    for package in miri_packages() {
        std::println!("miri: {package}");
    }
}

fn below_the_boundary(package: &str) -> bool {
    BELOW_THE_BOUNDARY
        .iter()
        .any(|entry| match entry.strip_suffix('/') {
            Some(domain) => package.starts_with(entry) || package == domain,
            None => package == *entry,
        })
}

/// The packages the page on `unsafe` lists as holding it.
fn listed_homes(page: &str) -> BTreeSet<&str> {
    page.lines()
        .skip_while(|line| *line != "| Directory | What its blocks argue from |")
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| Some(line.strip_prefix("| `")?.split_once('`')?.0))
        .collect()
}

/// `CLAUDE.md` hands the list of the packages that hold `unsafe` to
/// `docs/unsafe.md`: the page and the boundary are one list.
#[test]
fn the_page_on_unsafe_lists_the_packages_that_hold_it() {
    let page = include_str!("../../../../docs/unsafe.md");
    assert_eq!(
        listed_homes(page),
        BELOW_THE_BOUNDARY.iter().copied().collect::<BTreeSet<_>>()
    );
    assert_eq!(
        listed_homes(
            "| Directory | What its blocks argue from |\n| --- | --- |\n| `a/b` | x |\n| `c/` | y |\n\n| `d` | z |\n"
        ),
        BTreeSet::from(["a/b", "c/"])
    );
    assert!(listed_homes("| Directory | Holds |\n| --- | --- |\n| `a/b` | x |\n").is_empty());
}

#[test]
fn the_boundary_is_named_by_package_or_domain() {
    for package in [
        "soc/espressif/esp32s31/hal",
        "soc/espressif/family/platform/runtime",
        "os/serial",
        "hil/probes/esp32s31-case-c-sender",
    ] {
        assert!(below_the_boundary(package), "{package}");
    }
    for package in [
        "soc/espressif/esp32s31/drivers/radio/ieee80211",
        "soc/espressif/esp32s31/drivers/radio/phy",
        "portable/records/trace",
        "portable/time/embassy",
        "portable/memory/hot",
        "portable/interrupt-table",
        "os/files",
        "hil/host/link",
        "examples/example",
        "hil/images/aes",
        "lab/fixture-helpers",
    ] {
        assert!(!below_the_boundary(package), "{package}");
    }
}

/// Whether the package of `manifest` is sans-IO: it says so itself,
/// `layer = "sans-io"` in `[package.metadata.open-radio]`.
fn sans_io(manifest: &toml::Value) -> bool {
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
/// under `protocols/`, those of a unit beside the SoC ([`beside_the_soc`]),
/// and every one under `portable/` above the unsafe boundary but the models,
/// which stand in for the hardware in a test.
fn must_be_sans_io(root: &Path, path: &str) -> bool {
    path.starts_with("protocols/")
        || beside_the_soc(root, path)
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

/// Whether the type file `facts` of a unit is of a part that lies beside
/// the SoC: its registers are reached by commands, by index, and it says so.
/// The registers of a block inside a SoC are MMIO, and its file says no space.
fn is_beside_the_soc(facts: &toml::Value) -> bool {
    let space = facts
        .get("type")
        .and_then(|header| header.get("space"))
        .and_then(toml::Value::as_str);
    assert!(
        matches!(space, None | Some("byte-registers")),
        "the space {space:?} has no rule"
    );
    space.is_some()
}

/// Whether the package at `path` is of a unit whose facts say that it lies
/// beside the SoC.
fn beside_the_soc(root: &Path, path: &str) -> bool {
    let ["ip", vendor, unit, _] = path.split('/').collect::<Vec<_>>()[..] else {
        return false;
    };
    is_beside_the_soc(&read_toml(
        &root
            .join("ip")
            .join(vendor)
            .join(unit)
            .join("facts/type.toml"),
    ))
}

/// The edges a unit beside the SoC may not have: its packages stand on
/// `portable/` above the unsafe boundary and on themselves, so they access no
/// register and execute no instruction of a chip; and the PAC, which holds
/// what is reached by MMIO, does not stand on them.
fn beside_the_soc_on_a_chip(beside: impl Fn(&str) -> bool) -> impl Fn(&Member, &Member) -> bool {
    move |from, to| {
        let of_unit = |path: &str| path.rsplit_once('/').map(|(unit, _)| unit.to_owned());
        if beside(&from.path) {
            role(&to.path) != Some(Role::Portable) && of_unit(&from.path) != of_unit(&to.path)
        } else {
            role(&from.path) == Some(Role::Pac) && beside(&to.path)
        }
    }
}

#[test]
fn a_unit_beside_the_soc_reaches_no_chip() {
    let root = root();
    let members = workspace_members();
    // The facts say it of two, and of no other.
    let beside: Vec<_> = members
        .iter()
        .filter(|member| beside_the_soc(&root, &member.path))
        .map(|member| member.path.as_str())
        .collect();
    assert_eq!(
        beside,
        [
            "ip/ap-memory/octal-psram/block",
            "ip/ap-memory/octal-psram/model",
            "ip/jedec/spi-nor/block",
        ]
    );
    let found = forbidden_edges(
        &members,
        beside_the_soc_on_a_chip(|path| beside_the_soc(&root, path)),
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_space_of_a_unit_s_type_decides_and_the_edges_to_a_chip_are_refused() {
    let of = |text: &str| is_beside_the_soc(&toml::from_str(text).expect("a type file"));
    assert!(of("[type]\nspace = \"byte-registers\""));
    assert!(!of("[type]\nname = \"TIMG\""));
    let part = "ip/v/part/block";
    let forbidden = beside_the_soc_on_a_chip(|path| path.starts_with("ip/v/part/"));
    let edge = |from: &str, to: &str| {
        let member = |path: &str| member(path, path, Built::Library, &[]);
        forbidden(&member(from), &member(to))
    };
    for to in [
        "portable/machine/mmio",
        "portable/machine/riscv",
        "soc/espressif/esp32s31/pac",
        "portable/machine/model",
        "ip/espressif/timg/block",
    ] {
        assert!(edge(part, to), "{to}");
        assert!(edge("ip/v/part/model", to), "{to}");
    }
    assert!(!edge(part, "portable/bus/contracts/command-port"));
    assert!(!edge("ip/v/part/model", part));
    assert!(edge("soc/espressif/esp32s31/pac", part));
    assert!(!edge(
        "soc/espressif/esp32s31/pac",
        "ip/espressif/timg/block"
    ));
    assert!(!edge("ip/espressif/timg/block", "portable/machine/mmio"));
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repository root")
}

/// What `path` names in the tree `fs` holds, through a symbolic link; `None`
/// where nothing answers.
fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

/// The text of the file `path` in the tree `fs` holds.
fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The synthetic trees' root.
const TREE: &str = "/tree";

/// A tree of `files`, each a path below [`TREE`] with its text.
fn tree(files: &[(&str, &str)]) -> Memory {
    let fs = Memory::new();
    for (path, text) in files {
        fs.put(&Path::new(TREE).join(path), text.as_bytes())
            .expect("fixture file");
    }
    fs
}

fn read_toml(path: &Path) -> toml::Value {
    toml::from_str(&std::fs::read_to_string(path).expect("read TOML"))
        .expect("valid repository TOML")
}

fn packages(root: &Path) -> BTreeMap<String, toml::Value> {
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
fn crate_roots(directory: &Path, manifest: &toml::Value) -> BTreeSet<PathBuf> {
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

// Inspect unconditional inner attributes only: comments, strings, nested modules
// and cfg_attr(test, ...) must not establish a production crate policy.
fn root_lint(source: &str, level: &str, lint: &str) -> bool {
    let tokens = source
        .parse::<TokenStream>()
        .expect("Rust root tokenizes")
        .into_iter()
        .collect::<Vec<_>>();
    tokens.windows(3).any(|window| {
        let [
            TokenTree::Punct(hash),
            TokenTree::Punct(bang),
            TokenTree::Group(attribute),
        ] = window
        else {
            return false;
        };
        if hash.as_char() != '#'
            || bang.as_char() != '!'
            || attribute.delimiter() != Delimiter::Bracket
        {
            return false;
        }
        let mut parts = attribute.stream().into_iter();
        let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
            (parts.next(), parts.next())
        else {
            return false;
        };
        name == level
            && arguments.delimiter() == Delimiter::Parenthesis
            && arguments
                .stream()
                .to_string()
                .split(',')
                .any(|argument| argument.split_whitespace().collect::<String>() == lint)
    })
}

#[test]
fn every_crate_above_the_unsafe_boundary_forbids_unsafe_code() {
    let root = root();
    let mut missing = Vec::new();
    for (package, manifest) in packages(&root) {
        if below_the_boundary(&package) && !sans_io(&manifest) {
            continue;
        }
        let roots = crate_roots(&root.join(&package), &manifest);
        assert!(!roots.is_empty(), "{package}: no library or binary roots");
        for path in roots {
            let source = std::fs::read_to_string(&path).expect("crate root");
            if !root_lint(&source, "forbid", "unsafe_code") {
                missing.push(
                    path.strip_prefix(&root)
                        .expect("root is below repository")
                        .display()
                        .to_string(),
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing #![forbid(unsafe_code)]:\n{}",
        missing.join("\n")
    );
}

#[test]
fn root_policy_is_an_unconditional_inner_attribute() {
    assert!(root_lint(
        "#![forbid(unused, unsafe_code)]",
        "forbid",
        "unsafe_code"
    ));
    assert!(root_lint(
        "#![deny(clippy::disallowed_methods)]",
        "deny",
        "clippy::disallowed_methods"
    ));
    for source in [
        "// #![forbid(unsafe_code)]",
        "const DOC: &str = \"#![forbid(unsafe_code)]\";",
        "mod nested { #![forbid(unsafe_code)] }",
        "#![cfg_attr(test, forbid(unsafe_code))]",
        "#[forbid(unsafe_code)] fn f() {}",
    ] {
        assert!(!root_lint(source, "forbid", "unsafe_code"));
    }
}

fn normal_dependencies(manifest: &toml::Value, workspace: &toml::Value) -> BTreeSet<String> {
    scoped_dependencies(manifest, workspace, "dependencies")
}

/// The packages of a manifest's `table` (`dependencies` or
/// `build-dependencies`), including optional, target-specific, aliased and
/// inherited entries.
fn scoped_dependencies(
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

/// The words of `source` that name an architecture: a RISC-V name
/// (`riscv`, `rv32`, `rv64` in any case, as a word or a part of one), a
/// machine constant (`EM_*`), a header flag of one (`EF_*`) or a
/// relocation type (`R_<ARCH>_*`).
fn architecture_names(source: &str) -> Vec<String> {
    source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| {
            let lower = word.to_ascii_lowercase();
            lower.contains("riscv")
                || lower.contains("rv32")
                || lower.contains("rv64")
                || word.starts_with("EM_")
                || word.starts_with("EF_")
                || (word.starts_with("R_")
                    && word.get(2..).is_some_and(|rest| {
                        rest.contains('_') && rest.starts_with(|c: char| c.is_ascii_uppercase())
                    }))
        })
        .map(str::to_owned)
        .collect()
}

/// The non-test source of the Rust files under `directory`: each file but a
/// test file (`tests.rs`, `*_tests.rs`, a `tests/` directory), up to its
/// first `#[cfg(test)]`.
fn production_sources(directory: &Path, found: &mut Vec<(PathBuf, String)>) {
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
        }
    }
}

/// The ELF crate names no architecture: what one architecture gives an ELF
/// file (its relocations, functions, attributes, machine) is its reader's,
/// `analysis/riscv-program` for RV32.
#[test]
fn the_elf_crate_names_no_architecture() {
    let mut sources = Vec::new();
    production_sources(&root().join("analysis/elf/src"), &mut sources);
    assert!(!sources.is_empty(), "the ELF crate has sources");
    let named: Vec<String> = sources
        .iter()
        .flat_map(|(path, text)| {
            architecture_names(text)
                .into_iter()
                .map(move |word| format!("{}: {word}", path.display()))
        })
        .collect();
    assert!(named.is_empty(), "{named:#?}");
}

#[test]
fn an_architecture_is_named_by_its_words_and_constants() {
    for named in [
        "pub mod rv32;",
        "object::Architecture::Riscv32",
        "use crate::riscv;",
        "elf::EM_RISCV.0",
        "EF_RISCV_RVE",
        "R_RISCV_HI20",
        "R_ARM_ABS32",
        "\"rv64imac\"",
    ] {
        assert!(!architecture_names(named).is_empty(), "{named}");
    }
    for clean in [
        "pub fn relocations(&self, index: usize)",
        "R_ = 1; RVALUE",
        "fn header(&self) -> Header",
        "e_machine",
    ] {
        assert!(architecture_names(clean).is_empty(), "{clean}");
    }
}

/// Every manifest under `directory`, `target` aside.
fn manifests(directory: &Path, found: &mut Vec<PathBuf>) {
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
        }
    }
}

/// "Portable protocols take no `critical-section` and no blocking mutex"
/// (`CLAUDE.md`, Execution), read from the manifests: no crate under
/// `protocols/`, in the workspace or outside it, names `critical-section`
/// or `embassy-sync` among its direct dependencies or dev-dependencies,
/// target-specific ones included. A dependency's own dependencies are not
/// read: the rule states what a protocol takes itself.
#[test]
fn no_protocol_names_a_critical_section_or_a_blocking_mutex() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let mut found = Vec::new();
    manifests(&root.join("protocols"), &mut found);
    assert!(!found.is_empty(), "the protocols have manifests");
    let offending: Vec<String> = found
        .iter()
        .flat_map(|path| {
            let manifest = read_toml(path);
            let named: BTreeSet<String> = ["dependencies", "dev-dependencies"]
                .into_iter()
                .flat_map(|table| scoped_dependencies(&manifest, &workspace, table))
                .filter(|name| name == "critical-section" || name == "embassy-sync")
                .collect();
            let relative = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .display()
                .to_string();
            named
                .into_iter()
                .map(move |name| std::format!("{relative}: {name}"))
        })
        .collect();
    assert!(offending.is_empty(), "{offending:#?}");
}

/// smoltcp is a second reading of the standards that the network's tests
/// check ours against: its one user is `protocols/network/testing/model`,
/// among its dev-dependencies, so no package that another may depend on
/// brings it. Its version is one, and its default features are off.
#[test]
fn smoltcp_is_the_peer_of_the_networks_tests_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let mut asked = Vec::new();
    for (path, manifest) in packages(&root) {
        for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
            if scoped_dependencies(&manifest, &workspace["workspace"], table)
                .iter()
                .any(|name| name == "smoltcp")
            {
                asked.push(std::format!("{path}: {table}"));
            }
        }
    }
    assert_eq!(asked, ["protocols/network/testing/model: dev-dependencies"]);
    let manifest = read_toml(&root.join("protocols/network/testing/model/Cargo.toml"));
    let entry = &manifest["dev-dependencies"]["smoltcp"];
    assert!(
        entry["version"]
            .as_str()
            .is_some_and(|version| version.starts_with('='))
    );
    assert_eq!(entry["default-features"].as_bool(), Some(false));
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
        .any(|part| ["fatal", "reset", "hal", "pac", "mmio"].contains(&part))
        || name.contains("retained-record")
        || name == "oer-portable-machine-riscv"
}

fn forbidden_paths(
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
        }
    }
    found.sort();
    found
}

#[test]
fn sans_io_has_no_normal_dependency_on_platform_or_terminal_fault_owners() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let packages = packages(&root);
    let graph = packages
        .values()
        .map(|manifest| {
            (
                manifest["package"]["name"]
                    .as_str()
                    .expect("package name")
                    .to_owned(),
                normal_dependencies(manifest, &workspace["workspace"]),
            )
        })
        .collect();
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
        "oer-soc-espressif-esp32s31-hal",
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

fn lint_paths(config: &toml::Value, key: &str) -> BTreeSet<String> {
    config
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("path").and_then(toml::Value::as_str))
                .expect("lint entry has a path")
                .to_owned()
        })
        .collect()
}

fn missing_lints(config: &toml::Value, required: &toml::Value, key: &str) -> BTreeSet<String> {
    lint_paths(required, key)
        .difference(&lint_paths(config, key))
        .cloned()
        .collect()
}

fn clippy_configs(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("source tree") {
        let entry = entry.expect("source entry");
        let path = entry.path();
        if path.is_dir() {
            if ![".git", "target"].contains(&entry.file_name().to_string_lossy().as_ref()) {
                clippy_configs(&path, found);
            }
        } else if entry.file_name() == "clippy.toml" {
            found.push(path);
        }
    }
}

/// The common method bans: the root's entries that carry their reason. The
/// rest of the root's list is the catalogue of methods that panic.
fn common_method_bans(root: &toml::Value) -> BTreeSet<String> {
    root.get("disallowed-methods")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("path").and_then(toml::Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// The common method bans a `clippy.toml` lacks.
fn lost_method_bans(config: &toml::Value, common: &toml::Value) -> BTreeSet<String> {
    common_method_bans(common)
        .difference(&lint_paths(config, "disallowed-methods"))
        .cloned()
        .collect::<BTreeSet<_>>()
}

#[test]
fn every_clippy_config_retains_all_common_method_bans() {
    let root = root();
    let common = read_toml(&root.join("clippy.toml"));
    let mut configs = Vec::new();
    clippy_configs(&root, &mut configs);
    let missing = configs
        .into_iter()
        .filter_map(|path| {
            let missing = lost_method_bans(&read_toml(&path), &common);
            (!missing.is_empty()).then(|| format!("{}: {missing:?}", path.display()))
        })
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "lost common method bans:\n{}",
        missing.join("\n")
    );
}

#[test]
/// The root's `clippy.toml` holds the bans for every product crate: a
/// sans-IO package has no configuration of its own, and a local file of
/// another package names in its first line what removes it.
fn a_local_clippy_configuration_is_the_exception_and_names_its_step() {
    let root = root();
    let mut problems = Vec::new();
    for (package, manifest) in packages(&root) {
        let path = root.join(&package).join("clippy.toml");
        if !path.is_file() {
            continue;
        }
        if sans_io(&manifest) && !package.split('/').any(|part| part == "testing") {
            problems.push(std::format!(
                "{package}: a sans-IO package has no clippy.toml"
            ));
        }
        let text = std::fs::read_to_string(&path).expect("read clippy.toml");
        if !text.starts_with("# ") {
            problems.push(std::format!(
                "{package}: its clippy.toml does not name in its first line what removes it"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The lists of a `clippy.toml` whose entries are bans.
const BAN_LISTS: [&str; 4] = [
    "disallowed-methods",
    "disallowed-macros",
    "disallowed-types",
    "await-holding-invalid-types",
];

/// The bans a configuration holds, each as `list: path`.
fn bans(config: &toml::Value) -> BTreeSet<String> {
    BAN_LISTS
        .iter()
        .flat_map(|list| {
            lint_paths(config, list)
                .into_iter()
                .map(move |path| std::format!("{list}: {path}"))
        })
        .collect()
}

/// The paths a local file's first line names as its debt, each written in
/// backticks. The first line is the file's leading comment, continued over
/// its `#` lines up to the first line that is not a comment.
fn named_debts(text: &str) -> BTreeSet<String> {
    let first = text
        .lines()
        .take_while(|line| line.starts_with('#'))
        .map(|line| line.trim_start_matches('#'))
        .collect::<Vec<_>>()
        .join(" ");
    first
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The root's bans a local file lacks and its first line does not name as
/// its debt.
fn unnamed_lost_bans(local: &str, root: &toml::Value) -> BTreeSet<String> {
    let config: toml::Value = toml::from_str(local).expect("valid clippy.toml");
    let debts = named_debts(local);
    bans(root)
        .difference(&bans(&config))
        .filter(|ban| {
            let path = ban.split_once(": ").map_or(ban.as_str(), |(_, path)| path);
            !debts.contains(path)
        })
        .cloned()
        .collect()
}

/// Clippy reads the nearest `clippy.toml` and never merges two, so a local
/// file of a product package carries every ban of the root's: a ban it
/// lacks is named in its first line as its debt, with the step that removes
/// it. The host code (`on_the_developers_machine`) reads `tools/clippy.toml`,
/// which is outside this rule.
#[test]
fn every_local_clippy_config_carries_every_root_ban_or_names_it_as_debt() {
    let root = root();
    let common = read_toml(&root.join("clippy.toml"));
    let mut configs = Vec::new();
    clippy_configs(&root, &mut configs);
    let lost = configs
        .into_iter()
        .filter(|path| {
            let relative = path.strip_prefix(&root).expect("a file below the root");
            relative != Path::new("clippy.toml")
                && !on_the_developers_machine(&relative.to_string_lossy())
        })
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).expect("read clippy.toml");
            let lost = unnamed_lost_bans(&text, &common);
            (!lost.is_empty()).then(|| std::format!("{}: {lost:?}", path.display()))
        })
        .collect::<Vec<_>>();
    assert!(
        lost.is_empty(),
        "root bans a local clippy.toml lacks without naming them as debt:\n{}",
        lost.join("\n")
    );
}

#[test]
fn a_lost_root_ban_fails_unless_the_first_line_names_it() {
    let root: toml::Value = toml::from_str(
        "disallowed-macros = ['core::assert']\n\
         disallowed-types = [{ path = 'core::cell::RefCell', reason = 'one owner' }]\n\
         await-holding-invalid-types = [\n\
             { path = 'critical_section::CriticalSection', reason = 'no wait' },\n\
         ]",
    )
    .expect("root config");
    let body = "await-holding-invalid-types = ['critical_section::CriticalSection']";
    let lacking = std::format!("# Removed by step 9.\n{body}");
    assert_eq!(
        unnamed_lost_bans(&lacking, &root),
        BTreeSet::from([
            "disallowed-macros: core::assert".to_owned(),
            "disallowed-types: core::cell::RefCell".to_owned(),
        ]),
        "a ban the file lacks and does not name"
    );
    let named = std::format!(
        "# Removed by step 9: its `core::assert`s and its\n# `core::cell::RefCell`.\n{body}"
    );
    assert!(
        unnamed_lost_bans(&named, &root).is_empty(),
        "the first line, over two comment lines, names both as debt"
    );
    let later =
        std::format!("# Removed by step 9.\n\n# `core::assert` `core::cell::RefCell`\n{body}");
    assert_eq!(
        unnamed_lost_bans(&later, &root).len(),
        2,
        "a comment after the first line names no debt"
    );
    let complete = std::format!(
        "# Removed by step 9.\n\
         disallowed-macros = ['core::assert']\n\
         disallowed-types = ['core::cell::RefCell']\n{body}"
    );
    assert!(
        unnamed_lost_bans(&complete, &root).is_empty(),
        "a file with every ban, written as plain strings, lacks none"
    );
}

#[test]
fn lint_catalogue_comparison_accepts_tables_and_strings_and_rejects_missing_paths() {
    let common: toml::Value = toml::from_str(
        "disallowed-methods = [{ path = 'oer_portable_machine_mmio::assume_owned', reason = 'ownership' }]",
    )
    .expect("common config");
    let complete: toml::Value = toml::from_str(
        "disallowed-methods = ['oer_portable_machine_mmio::assume_owned', 'slice::split_at']",
    )
    .expect("complete config");
    assert!(missing_lints(&complete, &common, "disallowed-methods").is_empty());
    let empty: toml::Value = toml::from_str("").expect("empty config");
    assert_eq!(
        missing_lints(&empty, &common, "disallowed-methods"),
        BTreeSet::from(["oer_portable_machine_mmio::assume_owned".into()])
    );
    // The common bans are the reasoned entries; the catalogue's strings
    // are not among them.
    assert_eq!(
        common_method_bans(&complete),
        BTreeSet::new(),
        "a plain catalogue entry is no common ban"
    );
    assert_eq!(
        common_method_bans(&common),
        BTreeSet::from(["oer_portable_machine_mmio::assume_owned".into()])
    );
}

/// Protocol roles follow the leaf directory, including nested protocols such
/// as ieee80211. Shared radio, network and HIL vocabulary and the bridges
/// between formats are infrastructure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProtocolRole {
    Wire,
    Cipher,
    /// A contract below the port and its backends, under `contracts/`: the
    /// owner of what a protocol installs and a backend programs.
    Contract,
    Port,
    Core,
    /// A backend conformance suite under `testing/`: cases and observation
    /// checks over the port, which backends and models run.
    Conformance,
    Model,
    Runtime,
}

fn protocol_role(path: &str) -> Option<ProtocolRole> {
    let protocol = path.strip_prefix("protocols/")?;
    if ["radio", "network", "hil", "bridges"].contains(&protocol.split('/').next()?) {
        return None;
    }
    let leaf = protocol.rsplit('/').next()?;
    match (protocol.rsplit('/').nth(1), leaf) {
        // The contract with what lies below the protocol's software, which a
        // chip's driver or a host model fulfils.
        (Some("contracts"), "lower-mac") => return Some(ProtocolRole::Port),
        (Some("contracts"), _) => return Some(ProtocolRole::Contract),
        (Some("testing"), "conformance") => return Some(ProtocolRole::Conformance),
        _ => {}
    }
    Some(match leaf {
        // A HIL binding is no protocol layer.
        "hil" => return None,
        "wire" => ProtocolRole::Wire,
        "cipher" => ProtocolRole::Cipher,
        "model" => ProtocolRole::Model,
        "runtime" => ProtocolRole::Runtime,
        _ => ProtocolRole::Core,
    })
}

/// The layer of a workspace package (`docs/architecture.md`, Layers), which
/// its path says ([`role_of_path`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Role {
    /// Values, tables and pure functions about the hardware, without access
    /// to it.
    Facts,
    /// The generated register model and its one claim.
    Pac,
    /// Owners, partitions, typestate and single hardware atoms over the PAC.
    Hal,
    /// `soc/<vendor>/<soc>/ip/*/block`: one IP block's devices and their atoms, each
    /// device over one PAC partition. It names no other block.
    Ip,
    /// `ip/<vendor>/<unit>/block`: a block inside a SoC bound to no chip, its
    /// registers rendered from its own facts beside it. It stands on
    /// `portable/` alone: the chip's PAC makes its instances and claims
    /// their words.
    Unit,
    /// A chip driver on `ip` alone: its sequence, waits and failure over its
    /// blocks' devices, given every wanted value by its caller. It names no
    /// HAL item.
    IpDriver,
    /// The operations of a block or subsystem: sequences, waits, errors and
    /// recovery, over a register port or HAL atoms. Family or chip.
    HardwareDriver,
    /// A chip's implementation of a protocol port or a family engine contract
    /// over its HAL: the protocol's backend on this chip.
    ChipAdapter,
    /// Family policy that sits above the backend with the protocol cores.
    CoreSidePolicy,
    /// Family platform contracts that the HAL implements or names: the
    /// platform port, the interrupt table and the staged layout.
    PlatformContract,
    /// Startup order, staging, entry, executor and the board's platform data.
    Platform,
    /// The chip's side of an image: it may assemble runtimes and backends.
    Composition,
    /// A family's application entry: for the chip its feature selects, it
    /// places drivers, the composition and their tasks for an image.
    Sdk,
    /// An instrumentation event vocabulary: values, no owner.
    ObservationContract,
    /// The HIL framing, envelope and message skeleton.
    HilProtocol,
    /// The device-side HIL library: transport, services, lifecycle.
    HilAgent,
    /// The dictionary of one HIL service.
    HilBinding,
    /// The HIL agent on a family's application entry: the console, boot
    /// evidence and request hand-over of a test image built on the SDK.
    HilSdkAgent,
    /// A HIL test image.
    HilImage,
    Protocol(ProtocolRole),
    /// `protocols/radio/*` and `protocols/network/*`: vocabulary shared by the
    /// protocols.
    SharedVocabulary,
    /// `protocols/bridges/*`: the one place two protocols' codecs meet.
    Bridge,
    Portable,
    /// `portable/time/embassy`, the adapter of the executor's clock.
    EmbassyAdapter,
    /// `portable/machine/mmio` and `portable/machine/riscv`: volatile register access and
    /// architectural instructions.
    HardwareAccess,
    /// A host library that only tests build into a product package: what it
    /// gives is reached through that package's `test-support` feature
    /// ([`test_support_breaches`]).
    TestSupport,
    /// `soc/<vendor>/<soc>/ip/<block>/model`: a block's host model, which answers
    /// the writes to that block's words over the PAC and the journal; like
    /// test support, a product package takes it only as a dev-dependency.
    BlockModel,
    /// The host model of a unit, which names no chip (`ip/<vendor>/<unit>/model`).
    /// Like test support, a product package takes it only as a
    /// dev-dependency.
    UnitModel,
    /// `soc/<vendor>/<soc>/testing/models`: a chip's device models over the
    /// register journal, read by the tests of more than one crate. Like
    /// test support, a product package takes it only as a dev-dependency or
    /// the HAL under its `test-support` feature ([`test_support_breaches`]).
    ChipModels,
    Image,
    Tool,
}

/// The packages whose path does not say their role yet, with what ends it.
/// The list only shrinks.
const ROLES_BESIDE_THE_PATH: &[(&str, Role, &str)] = &[
    (
        "soc/espressif/esp32s31/drivers/aes",
        Role::HardwareDriver,
        "tasks/715: the driver over its block, as the other drivers",
    ),
    (
        "soc/espressif/family/radio/ieee80211/policy",
        Role::CoreSidePolicy,
        "tasks/725, 5: the selection of a rate takes what it needs of it",
    ),
];

/// The groups of `portable/`, a subject and its question each: what data is
/// said in, what time it is and who waits, how the processor is spoken to,
/// where memory lies and who may touch it, how a device beside the chip is
/// spoken to, what is computed and by whom, what is told outside. A subject's
/// interfaces are its `contracts/`, what stands in for it in a test its
/// `model`.
const PORTABLE_GROUPS: [&str; 7] = [
    "values", "time", "machine", "memory", "bus", "crypto", "records",
];

/// Whether `path` is an image package: an example, a HIL image or probe, or
/// a chip's bootstrap.
fn image_path(path: &str) -> bool {
    ["examples/", "hil/images/", "hil/probes/"]
        .iter()
        .any(|root| path.starts_with(root))
        || (path.starts_with("soc/")
            && !path.starts_with("soc/espressif/family/")
            && path.ends_with("/bootstrap"))
}

/// The role of the package at `path`: what its path says, or its row of
/// [`ROLES_BESIDE_THE_PATH`].
fn role(path: &str) -> Option<Role> {
    ROLES_BESIDE_THE_PATH
        .iter()
        .find_map(|(listed, role, _)| (*listed == path).then_some(*role))
        .or_else(|| role_of_path(path))
}

/// The role a path says: a folder is what its code knows, so its place is
/// its role. A path no rule knows has none, whatever its last word is.
fn role_of_path(path: &str) -> Option<Role> {
    let parts = path.split('/').collect::<Vec<_>>();
    Some(match parts.as_slice() {
        // A unit's or a block's directory holds its parts.
        ["ip", _, _, "block"] => Role::Unit,
        ["ip", _, _, "model"] => Role::UnitModel,
        ["soc", _, _, "ip", _, "block"] => Role::Ip,
        ["soc", _, _, "ip", _, "model"] => Role::BlockModel,
        // What every chip of a vendor's family shares.
        ["soc", _, "family", "registers", _] => Role::Facts,
        ["soc", _, "family", "boot"]
        | ["soc", _, "family", "drivers", _]
        | ["soc", _, "family", "radio", ..] => Role::HardwareDriver,
        // The interrupt table is a contract and the mechanism that makes its
        // proofs: what a driver asks for and what gives it are one package.
        ["soc", _, "family", "contracts", _] | ["soc", _, "family", "interrupt-table"] => {
            Role::PlatformContract
        }
        // One chip.
        ["soc", _, _, "knowledge"] => Role::Facts,
        ["soc", _, _, "pac"] => Role::Pac,
        ["soc", _, _, "hal"] => Role::Hal,
        // The radio's drivers stand on the HAL until its blocks have
        // devices; what serves a protocol's port is an adapter.
        ["soc", _, _, "drivers", "radio", "phy"] => Role::HardwareDriver,
        ["soc", _, _, "drivers", "radio", ..] => Role::ChipAdapter,
        ["soc", _, _, "drivers", _] => Role::IpDriver,
        ["soc", _, _, "composition"] => Role::Composition,
        ["soc", _, _, "bootstrap"] => Role::Image,
        ["soc", _, _, "testing", "models"] => Role::ChipModels,
        // Either.
        ["soc", _, _, "platform", _] => Role::Platform,
        ["soc", _, _, "entry"] | ["oer"] => Role::Sdk,
        ["protocols", "hil", "protocol"] => Role::HilProtocol,
        ["protocols", "hil", "agent"] => Role::HilAgent,
        ["protocols", "radio" | "network", ..] => Role::SharedVocabulary,
        ["protocols", "bridges", ..] => Role::Bridge,
        ["protocols", ..] => Role::Protocol(protocol_role(path)?),
        ["portable", _, "model"] => Role::TestSupport,
        ["portable", "time", "embassy"] => Role::EmbassyAdapter,
        // The names of an ISA are a library's, not an instruction.
        ["portable", "machine", "isa"] => Role::Portable,
        ["portable", "machine", ..] => Role::HardwareAccess,
        ["portable", group, ..] if PORTABLE_GROUPS.contains(group) => Role::Portable,
        ["hil", "agent"] => Role::HilSdkAgent,
        ["hil", "services", _] => Role::HilBinding,
        ["hil", "images", _] => Role::HilImage,
        ["hil", "probes", _] | ["examples", ..] => Role::Image,
        ["hil", "scenarios" | "host", _]
        | ["tools" | "build" | "analysis" | "board" | "lab" | "os", ..] => Role::Tool,
        _ => return None,
    })
}

/// Whether a package of role `from` may take a direct normal dependency on
/// the workspace package at `to_path` of role `to`. Roles outside `soc/`
/// and HIL keep their own rules and are not limited here.
fn role_allows(from: Role, to: Role, to_path: &str) -> bool {
    use ProtocolRole::{Cipher, Contract, Core, Port, Runtime, Wire};
    let family_driver = to == Role::HardwareDriver && to_path.starts_with("soc/espressif/family/");
    // What a driver or an adapter stands on.
    let below_a_driver = matches!(
        to,
        Role::Hal
            | Role::Ip
            | Role::HardwareDriver
            | Role::PlatformContract
            | Role::Facts
            | Role::ObservationContract
            | Role::SharedVocabulary
            | Role::Portable
            | Role::Protocol(Wire | Port | Cipher | Contract)
    );
    // Everything a composition may assemble: runtimes and backends together,
    // the chip's drivers on its IP blocks among them.
    let assembled = matches!(
        to,
        Role::Hal
            | Role::HardwareDriver
            | Role::IpDriver
            | Role::ChipAdapter
            | Role::CoreSidePolicy
            | Role::PlatformContract
            | Role::Platform
            | Role::Facts
            | Role::ObservationContract
            | Role::Protocol(_)
            | Role::SharedVocabulary
            | Role::Portable
            | Role::EmbassyAdapter
            | Role::HardwareAccess
    );
    match from {
        Role::Facts => matches!(
            to,
            Role::Facts | Role::SharedVocabulary | Role::Portable | Role::Protocol(Wire)
        ),
        Role::ObservationContract => matches!(
            to,
            Role::ObservationContract
                | Role::Facts
                | Role::SharedVocabulary
                | Role::Portable
                | Role::Protocol(Wire | Port)
        ),
        // The PAC gives the units their instances and claims their words.
        Role::Pac => matches!(
            to,
            Role::Unit | Role::Facts | Role::Portable | Role::HardwareAccess
        ),
        // A unit is bound to no chip: no PAC, no chip's facts, no other
        // block.
        Role::Unit => matches!(to, Role::Portable | Role::HardwareAccess),
        // A block stands on its PAC partitions alone: no other block, no HAL.
        // A block's device, and the family's register vocabulary its
        // transactions are typed by (the analog bus's fields).
        Role::Ip => matches!(
            to,
            Role::Pac | Role::Facts | Role::Portable | Role::HardwareAccess
        ),
        // A driver on blocks: their devices and their placements, the family's
        // waits, and values.
        // The units beside the SoC it joins to them, too, wired where the
        // chip's facts say (the rendered facts' values).
        Role::IpDriver => {
            family_driver
                || matches!(
                    to,
                    Role::Ip | Role::Unit | Role::Facts | Role::Portable | Role::HardwareAccess
                )
        }
        Role::PlatformContract => matches!(
            to,
            Role::PlatformContract | Role::Facts | Role::Portable | Role::HardwareAccess
        ),
        // The HAL implements the register ports of the family drivers; it
        // runs no chip driver and no protocol. It alone takes test support,
        // under its `test-support` feature.
        Role::Hal => {
            family_driver
                || matches!(
                    to,
                    Role::Pac
                        | Role::Ip
                        | Role::Unit
                        | Role::PlatformContract
                        | Role::Facts
                        | Role::Portable
                        | Role::HardwareAccess
                        | Role::TestSupport
                        | Role::ChipModels
                )
        }
        // Test support records what hooked placements load and store, and
        // takes the tests' time.
        Role::TestSupport => {
            matches!(to, Role::HardwareAccess | Role::Portable) || to_path == "portable/time/model"
        }
        // A chip's models answer the journal over the PAC's words, and
        // read the commands of a unit beside the SoC as the unit builds them.
        // The chip's composition of its units' host models.
        Role::ChipModels => matches!(
            to,
            Role::Pac
                | Role::Unit
                | Role::BlockModel
                | Role::UnitModel
                | Role::Portable
                | Role::HardwareAccess
                | Role::TestSupport
        ),
        // A block's model reads the block's words through the PAC's
        // accessors and answers the journal.
        Role::BlockModel => matches!(
            to,
            Role::Pac | Role::Ip | Role::Portable | Role::HardwareAccess | Role::TestSupport
        ),
        // A unit's model has its unit's accessors and commands, no chip and no
        // PAC.
        Role::UnitModel => matches!(
            to,
            Role::Unit | Role::Portable | Role::HardwareAccess | Role::TestSupport
        ),
        Role::HardwareDriver => below_a_driver,
        Role::ChipAdapter => below_a_driver || to == Role::ChipAdapter,
        Role::CoreSidePolicy => matches!(
            to,
            Role::Protocol(Wire | Port | Cipher | Contract | Core)
                | Role::Facts
                | Role::ObservationContract
                | Role::SharedVocabulary
                | Role::Portable
        ),
        // The platform reaches the chip only through its contracts.
        Role::Platform => {
            family_driver
                || matches!(
                    to,
                    Role::Platform
                        | Role::PlatformContract
                        | Role::Facts
                        | Role::SharedVocabulary
                        | Role::Portable
                        | Role::HardwareAccess
                )
        }
        Role::Composition => assembled,
        // The entry (`oer`) selects a chip's application crate, which builds
        // on the family's.
        Role::Sdk => assembled || matches!(to, Role::Composition | Role::Sdk),
        Role::HilProtocol => to == Role::Portable,
        Role::HilAgent => matches!(to, Role::HilProtocol | Role::Portable),
        // The one agent of probes and images, below the entry: it serves the
        // HIL console over the console and the records its image hands it;
        // the composition writes notes before the console opens and names
        // the records' types, the platform places the console and names the
        // image, and `oer-portable-machine-riscv` raises the fault a test requests.
        // It serves one service, the profile, over the platform's sampler, whose type names
        // the image's entry of the interrupt table.
        Role::HilSdkAgent => {
            matches!(
                to,
                Role::Sdk
                    | Role::PlatformContract
                    | Role::HilAgent
                    | Role::HilProtocol
                    | Role::Platform
                    | Role::Composition
                    | Role::Portable
            ) || (to == Role::HardwareAccess && to_path == "portable/machine/riscv")
                || to_path == "hil/services/profile"
        }
        // A bridge stands only on the codecs it joins.
        Role::Bridge => matches!(
            to,
            Role::Protocol(Wire) | Role::SharedVocabulary | Role::Portable
        ),
        // A binding is a dictionary without a clock: the values of time, not
        // its ports.
        Role::HilBinding => {
            matches!(
                to,
                Role::HilProtocol
                    | Role::HilAgent
                    | Role::ObservationContract
                    | Role::SharedVocabulary
                    | Role::Protocol(Wire | Port | Runtime)
            ) || (to == Role::Portable
                && !waits_by_its_dependencies(&format!("oer-{}", to_path.replace('/', "-"))))
        }
        // A HIL image is an application of the entry: besides it, only the
        // HIL agent on the entry, the HIL protocol and agent and its
        // services' dictionaries.
        Role::HilImage => matches!(
            to,
            Role::Sdk
                | Role::HilSdkAgent
                | Role::HilBinding
                | Role::HilAgent
                | Role::HilProtocol
                | Role::Portable
                | Role::EmbassyAdapter
        ),
        Role::Protocol(_)
        | Role::SharedVocabulary
        | Role::Portable
        | Role::EmbassyAdapter
        | Role::HardwareAccess
        | Role::Image
        | Role::Tool => true,
    }
}

/// Whether a package of `role` keeps the backend rule: no normal path to a
/// protocol core or runtime. Only a composition assembles them.
fn keeps_the_backend_rule(role: Role) -> bool {
    matches!(
        role,
        Role::Facts
            | Role::Pac
            | Role::Hal
            | Role::Ip
            | Role::IpDriver
            | Role::HardwareDriver
            | Role::ChipAdapter
            | Role::PlatformContract
            | Role::Platform
            | Role::ObservationContract
            | Role::Protocol(ProtocolRole::Conformance | ProtocolRole::Model)
    )
}

fn core_or_runtime(role: Role) -> bool {
    matches!(
        role,
        Role::Protocol(ProtocolRole::Core | ProtocolRole::Runtime) | Role::CoreSidePolicy
    )
}

/// Each workspace package's name and role.
fn workspace_roles() -> BTreeMap<String, Role> {
    workspace_package_paths()
        .into_iter()
        .filter_map(|(name, path)| Some((name, role(&path)?)))
        .collect()
}

fn backend_core_paths(
    graph: &BTreeMap<String, BTreeSet<String>>,
    roles: &BTreeMap<String, Role>,
    start: &str,
) -> Vec<String> {
    forbidden_paths(graph, start, |name| {
        roles.get(name).copied().is_some_and(core_or_runtime)
    })
}

#[test]
fn backends_and_models_do_not_reach_protocol_cores_or_runtimes() {
    let graph = workspace_dependency_graph();
    let roles = workspace_roles();
    let violations = roles
        .iter()
        .filter(|(_, role)| keeps_the_backend_rule(**role))
        .flat_map(|(name, _)| backend_core_paths(&graph, &roles, name))
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "backend reaches core/runtime:\n{}",
        violations.join("\n")
    );
}

#[test]
fn every_package_has_the_role_its_path_says() {
    let paths = workspace_package_paths()
        .into_values()
        .collect::<BTreeSet<_>>();
    let without = paths
        .iter()
        .filter(|path| role(path).is_none())
        .collect::<Vec<_>>();
    assert!(without.is_empty(), "paths without a role: {without:?}");
    for (path, role, step) in ROLES_BESIDE_THE_PATH {
        assert!(paths.contains(*path), "a role of no package: {path}");
        assert_ne!(role_of_path(path), Some(*role), "its path says it: {path}");
        assert!(step.starts_with("tasks/"), "no step: {path}");
    }
}

#[test]
fn a_role_follows_from_the_path_alone() {
    for prefix in ["protocols/example"] {
        for (directory, protocol) in [
            ("wire", ProtocolRole::Wire),
            ("cipher", ProtocolRole::Cipher),
            ("model", ProtocolRole::Model),
            ("runtime", ProtocolRole::Runtime),
            ("mac", ProtocolRole::Core),
            ("controller", ProtocolRole::Core),
            ("contracts/security", ProtocolRole::Contract),
            ("contracts/keys", ProtocolRole::Contract),
            ("contracts/lower-mac", ProtocolRole::Port),
            ("testing/conformance", ProtocolRole::Conformance),
            ("testing/model", ProtocolRole::Model),
            ("core/upper-mac", ProtocolRole::Core),
            ("core/security/cipher", ProtocolRole::Cipher),
        ] {
            let path = format!("{prefix}/{directory}");
            assert_eq!(protocol_role(&path), Some(protocol));
            assert_eq!(role(&path), Some(Role::Protocol(protocol)));
        }
        assert_eq!(role(&format!("{prefix}/hil")), None);
    }
    assert_eq!(
        protocol_role("protocols/ieee80211/core/datapath"),
        Some(ProtocolRole::Core)
    );
    for path in [
        "protocols/radio/contracts/installation",
        "protocols/hil/protocol",
        "protocols/network/contracts/ethernet",
        "protocols/network/wire",
        "protocols/bridges/ieee80211-ethernet",
        "portable/values/wire",
        "soc/espressif/esp32s31/hal",
    ] {
        assert_eq!(protocol_role(path), None, "{path}");
    }
    for (path, expected) in [
        (
            "protocols/radio/contracts/installation",
            Some(Role::SharedVocabulary),
        ),
        (
            "protocols/network/contracts/ethernet",
            Some(Role::SharedVocabulary),
        ),
        ("protocols/network/wire", Some(Role::SharedVocabulary)),
        ("protocols/bridges/ieee80211-ethernet", Some(Role::Bridge)),
        ("protocols/hil/protocol", Some(Role::HilProtocol)),
        ("protocols/hil/agent", Some(Role::HilAgent)),
        ("protocols/hil/new", None),
        ("portable/values/wire", Some(Role::Portable)),
        ("portable/memory/dma", Some(Role::Portable)),
        ("portable/memory/placement", Some(Role::Portable)),
        ("portable/machine/mmio", Some(Role::HardwareAccess)),
        ("portable/machine/riscv", Some(Role::HardwareAccess)),
        ("portable/time/embassy", Some(Role::EmbassyAdapter)),
        ("portable/machine/model", Some(Role::TestSupport)),
        ("portable/machine/isa", Some(Role::Portable)),
        (
            "soc/espressif/family/radio/ieee80211/policy",
            Some(Role::CoreSidePolicy),
        ),
        (
            "soc/espressif/esp32s31/composition",
            Some(Role::Composition),
        ),
        ("soc/espressif/esp32s31/bootstrap", Some(Role::Image)),
        (
            "soc/espressif/family/platform/bootstrap",
            Some(Role::Platform),
        ),
        ("portable/time/model", Some(Role::TestSupport)),
        ("os/process", Some(Role::Tool)),
        // A folder no rule knows gives no role, whatever its last word is.
        ("soc/espressif/esp32s31/new/driver", None),
        ("portable/new/wire", None),
        ("new/hal", None),
        ("hil/images/aes", Some(Role::HilImage)),
        ("hil/new", None),
        ("hil/probes/esp32s31-boot-smoke", Some(Role::Image)),
        ("hil/host/cli", Some(Role::Tool)),
    ] {
        assert_eq!(role(path), expected, "{path}");
    }
}

#[test]
fn backend_rule_rejects_transitive_cross_protocol_and_model_paths() {
    let roles = BTreeMap::from([
        ("wire".into(), Role::Protocol(ProtocolRole::Wire)),
        ("port".into(), Role::Protocol(ProtocolRole::Port)),
        ("cipher".into(), Role::Protocol(ProtocolRole::Cipher)),
        ("core".into(), Role::Protocol(ProtocolRole::Core)),
        ("other-core".into(), Role::Protocol(ProtocolRole::Core)),
        ("family-policy".into(), Role::CoreSidePolicy),
        ("runtime".into(), Role::Protocol(ProtocolRole::Runtime)),
    ]);
    let graph = BTreeMap::from([
        ("backend".into(), BTreeSet::from(["hal".into()])),
        ("hal".into(), BTreeSet::from(["coex".into()])),
        (
            "coex".into(),
            BTreeSet::from(["hal".into(), "other-core".into()]),
        ),
        ("model".into(), BTreeSet::from(["helper".into()])),
        ("helper".into(), BTreeSet::from(["runtime".into()])),
        (
            "backend-policy".into(),
            BTreeSet::from(["family-policy".into()]),
        ),
        (
            "allowed".into(),
            BTreeSet::from(["port".into(), "wire".into(), "cipher".into()]),
        ),
    ]);
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend"),
        ["backend -> hal -> coex -> other-core"]
    );
    assert_eq!(
        backend_core_paths(&graph, &roles, "model"),
        ["model -> helper -> runtime"]
    );
    assert!(backend_core_paths(&graph, &roles, "allowed").is_empty());
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend-policy"),
        ["backend-policy -> family-policy"]
    );
}

#[test]
fn backend_rule_checks_optional_target_aliases_and_excludes_dev_and_build_edges() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
optional = { package = "core", version = "1", optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
alias = { workspace = true }
[dev-dependencies]
model = "1"
[build-dependencies]
build-core = "1"
"#,
    )
    .expect("manifest");
    let workspace: toml::Value =
        toml::from_str("[dependencies]\nalias = { package = 'runtime', version = '1' }")
            .expect("workspace");
    let graph = BTreeMap::from([("backend".into(), normal_dependencies(&manifest, &workspace))]);
    let roles = BTreeMap::from([
        ("core".into(), Role::Protocol(ProtocolRole::Core)),
        ("runtime".into(), Role::Protocol(ProtocolRole::Runtime)),
        ("build-core".into(), Role::Protocol(ProtocolRole::Core)),
        ("model".into(), Role::Protocol(ProtocolRole::Model)),
    ]);
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend"),
        ["backend -> core", "backend -> runtime"]
    );
}

/// The IEEE 802.11 cores above the lower-MAC port.
const IEEE80211_CORES: [&str; 6] = [
    "oer-protocols-ieee80211-core-upper-mac",
    "oer-protocols-ieee80211-core-security-rsn",
    "oer-protocols-ieee80211-core-roles-sta",
    "oer-protocols-ieee80211-core-roles-ap",
    "oer-protocols-ieee80211-core-arbiter",
    "oer-protocols-ieee80211-runtime",
];

fn ieee80211_core(name: &str) -> bool {
    IEEE80211_CORES.contains(&name)
}

/// The lower-MAC port holds only the peripheral boundary, so no normal
/// dependency of it, optional, target-specific or transitive, reaches a core.
#[test]
fn the_ieee80211_port_reaches_no_core() {
    let graph = workspace_dependency_graph();
    for name in IEEE80211_CORES
        .iter()
        .chain(&["oer-protocols-ieee80211-contracts-lower-mac"])
    {
        assert!(graph.contains_key(*name), "{name} is a workspace package");
    }
    let violations = forbidden_paths(
        &graph,
        "oer-protocols-ieee80211-contracts-lower-mac",
        ieee80211_core,
    );
    assert!(violations.is_empty(), "port reaches a core: {violations:?}");
}

#[test]
fn the_ieee80211_port_rule_rejects_direct_and_transitive_core_paths() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
wire = { package = "oer-protocols-ieee80211-wire", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
policy = { package = "oer-protocols-ieee80211-core-roles-sta", version = "1", optional = true }
[dev-dependencies]
model = { package = "oer-protocols-ieee80211-core-upper-mac", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let graph = BTreeMap::from([
        (
            "oer-protocols-ieee80211-contracts-lower-mac".into(),
            normal_dependencies(&manifest, &workspace),
        ),
        (
            "oer-protocols-ieee80211-wire".into(),
            BTreeSet::from(["helper".into()]),
        ),
        (
            "helper".into(),
            BTreeSet::from(["oer-protocols-ieee80211-runtime".into()]),
        ),
    ]);
    assert_eq!(
        forbidden_paths(
            &graph,
            "oer-protocols-ieee80211-contracts-lower-mac",
            ieee80211_core
        ),
        [
            "oer-protocols-ieee80211-contracts-lower-mac -> oer-protocols-ieee80211-core-roles-sta",
            "oer-protocols-ieee80211-contracts-lower-mac -> oer-protocols-ieee80211-wire -> helper -> oer-protocols-ieee80211-runtime",
        ]
    );
    let clean = BTreeMap::from([(
        "oer-protocols-ieee80211-contracts-lower-mac".into(),
        BTreeSet::from([
            "oer-protocols-ieee80211-wire".into(),
            "oer-protocols-radio-contracts-installation".into(),
        ]),
    )]);
    assert!(
        forbidden_paths(
            &clean,
            "oer-protocols-ieee80211-contracts-lower-mac",
            ieee80211_core
        )
        .is_empty()
    );
}

/// What the IEEE 802.11 wire formats may not reach: the ports of time, which
/// belong to the runtimes, and every IEEE 802.11 crate above the formats.
/// The values of time are a codec's.
fn above_ieee80211_wire(name: &str) -> bool {
    name == "oer-portable-time-contracts-clock"
        || (name.starts_with("oer-protocols-ieee80211-") && name != "oer-protocols-ieee80211-wire")
}

fn workspace_dependency_graph() -> BTreeMap<String, BTreeSet<String>> {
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

/// Who may make the one busy-wait of a driver: hardware code. The chip's
/// HAL, IP blocks, drivers and radio crates, the family's boot (its bounded
/// wait is a device's wait), drivers and radio crates, the probes, and
/// virtual time for its counter.
fn may_settle(path: &str) -> bool {
    path == "soc/espressif/esp32s31/hal"
        || path == "soc/espressif/family/boot"
        || role(path) == Some(Role::Ip)
        || path.starts_with("soc/espressif/esp32s31/drivers/")
        || path.starts_with("soc/espressif/family/drivers/")
        || path.starts_with("soc/espressif/family/radio/")
        || path.starts_with("hil/probes/")
        || path == "portable/time/model"
        // A host tool lends a settle counter to the hardware code it runs on
        // the host (`tools/vendor/run`), and a chip's models lend one to its
        // tests; neither reaches an image.
        || matches!(role(path), Some(Role::Tool | Role::ChipModels))
}

/// The packages whose normal or build dependencies name the settle and may
/// not.
fn settling(packages: &BTreeMap<String, toml::Value>, workspace: &toml::Value) -> BTreeSet<String> {
    packages
        .iter()
        .filter(|(path, _)| !may_settle(path))
        .filter(|(_, manifest)| {
            ["dependencies", "build-dependencies"].iter().any(|table| {
                scoped_dependencies(manifest, workspace, table)
                    .contains("oer-portable-time-contracts-settle")
            })
        })
        .map(|(path, _)| path.clone())
        .collect()
}

/// No package but hardware code names `portable/time/contracts/settle`, no protocol package
/// among them.
#[test]
fn only_hardware_code_settles() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let packages = packages(&root);
    assert!(packages.contains_key("portable/time/contracts/settle"));
    let violations = settling(&packages, &workspace["workspace"]);
    assert!(violations.is_empty(), "not hardware code: {violations:?}");
}

#[test]
fn the_settle_rule_refuses_a_protocol_and_a_platform_and_takes_a_driver() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
pause = { package = "oer-portable-time-contracts-settle", version = "1", optional = true }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let of = |paths: &[&str]| {
        let packages = paths
            .iter()
            .map(|path| ((*path).to_owned(), manifest.clone()))
            .collect();
        settling(&packages, &workspace)
    };
    for hardware in [
        "soc/espressif/esp32s31/hal",
        "soc/espressif/esp32s31/drivers/aes",
        "soc/espressif/esp32s31/drivers/radio/phy",
        "soc/espressif/esp32s31/drivers/watchdog",
        "soc/espressif/family/radio/power",
        "hil/probes/esp32s31-case-c-sender",
        "portable/time/model",
        "tools/vendor/run",
    ] {
        assert!(of(&[hardware]).is_empty(), "{hardware}");
    }
    for other in [
        "protocols/ieee80211/wire",
        "protocols/network/runtime",
        "protocols/radio/contracts/installation",
        "soc/espressif/family/platform/executor",
        "soc/espressif/esp32s31/entry",
        "soc/espressif/esp32s31/composition",
        "portable/memory/dma",
        "portable/memory/placement",
        "hil/images/aes",
        "oer",
    ] {
        assert_eq!(of(&[other]).len(), 1, "{other}");
    }
}

/// The subjects of `portable/` whose contracts a wait can stand behind: those
/// of time (the clock and its timers, the settle) and of a bus (a command
/// port). The others answer within the call: an event sink nothing, a cipher's
/// engine and the random octets their result.
const WAITING_CONTRACTS: [&str; 2] = [
    "oer-portable-time-contracts-",
    "oer-portable-bus-contracts-",
];

/// What a package that must not wait may not depend on: a core takes time as
/// a value and never reads a clock, waits on a timer or holds the CPU.
fn waits_by_its_dependencies(name: &str) -> bool {
    WAITING_CONTRACTS
        .iter()
        .any(|subject| name.starts_with(subject))
}

/// The packages that must not wait whose normal or build dependencies name
/// the ports of time or the settle, each with what it names.
fn waiting_dependencies(
    packages: &BTreeMap<String, toml::Value>,
    workspace: &toml::Value,
) -> BTreeSet<Edge> {
    packages
        .iter()
        .filter(|(path, _)| must_not_wait(path))
        .flat_map(|(path, manifest)| {
            ["dependencies", "build-dependencies"]
                .iter()
                .flat_map(|table| scoped_dependencies(manifest, workspace, table))
                .filter(|name| waits_by_its_dependencies(name))
                .map(|name| (path.clone(), name))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// No package that must not wait depends on the ports of time or on the
/// settle.
#[test]
fn a_package_that_must_not_wait_takes_neither_the_clock_nor_the_settle() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let packages = packages(&root);
    for path in [
        "portable/time/contracts/clock",
        "portable/time/contracts/settle",
        "portable/bus/contracts/command-port",
    ] {
        assert!(packages.contains_key(path), "{path}");
        assert!(
            waits_by_its_dependencies(&format!("oer-{}", path.replace('/', "-"))),
            "{path}"
        );
    }
    let violations = waiting_dependencies(&packages, &workspace["workspace"]);
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn the_waiting_dependency_rule_refuses_optional_and_build_edges_and_spares_tests_and_runtimes() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
values = { package = "oer-portable-time-values", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
clock = { package = "oer-portable-time-contracts-clock", version = "1", optional = true }
[build-dependencies]
pause = { package = "oer-portable-time-contracts-settle", version = "1" }
[dev-dependencies]
test-clock = { package = "oer-portable-time-contracts-clock", version = "1" }
"#,
    )
    .expect("manifest");
    let tests_only: toml::Value =
        toml::from_str("[dev-dependencies]\noer-portable-time-contracts-clock = '1'")
            .expect("dev manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let packages = BTreeMap::from([
        (
            "protocols/ieee80211/core/upper-mac".to_owned(),
            manifest.clone(),
        ),
        ("protocols/network/core".to_owned(), tests_only),
        ("protocols/network/runtime".to_owned(), manifest.clone()),
        (
            "soc/espressif/esp32s31/drivers/watchdog".to_owned(),
            manifest,
        ),
    ]);
    let core = |name: &str| {
        (
            "protocols/ieee80211/core/upper-mac".to_owned(),
            name.to_owned(),
        )
    };
    assert_eq!(
        waiting_dependencies(&packages, &workspace),
        BTreeSet::from([
            core("oer-portable-time-contracts-clock"),
            core("oer-portable-time-contracts-settle")
        ])
    );
}

/// The wire crate holds only formats, standard constants and the values of
/// time: no normal dependency of it, optional, target-specific or
/// transitive, reaches the ports of time or an IEEE 802.11 crate above it.
#[test]
fn the_ieee80211_wire_reaches_neither_the_clock_nor_a_crate_above_it() {
    let graph = workspace_dependency_graph();
    for name in [
        "oer-protocols-ieee80211-wire",
        "oer-protocols-ieee80211-contracts-lower-mac",
        "oer-portable-time-contracts-clock",
    ] {
        assert!(graph.contains_key(name), "{name} is a workspace package");
    }
    let violations = forbidden_paths(&graph, "oer-protocols-ieee80211-wire", above_ieee80211_wire);
    assert!(
        violations.is_empty(),
        "wire reaches the clock or a crate above it: {violations:?}"
    );
}

#[test]
fn the_ieee80211_wire_rule_rejects_direct_and_transitive_clock_and_upper_paths() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
format = { package = "oer-portable-values-wire", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
clock = { package = "oer-portable-time-contracts-clock", version = "1", optional = true }
[dev-dependencies]
model = { package = "oer-protocols-ieee80211-testing-model", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let graph = BTreeMap::from([
        (
            "oer-protocols-ieee80211-wire".into(),
            normal_dependencies(&manifest, &workspace),
        ),
        (
            "oer-portable-values-wire".into(),
            BTreeSet::from(["helper".into()]),
        ),
        (
            "helper".into(),
            BTreeSet::from(["oer-protocols-ieee80211-contracts-lower-mac".into()]),
        ),
    ]);
    assert_eq!(
        forbidden_paths(&graph, "oer-protocols-ieee80211-wire", above_ieee80211_wire),
        [
            "oer-protocols-ieee80211-wire -> oer-portable-time-contracts-clock",
            "oer-protocols-ieee80211-wire -> oer-portable-values-wire -> helper -> oer-protocols-ieee80211-contracts-lower-mac",
        ]
    );
    let clean = BTreeMap::from([(
        "oer-protocols-ieee80211-wire".into(),
        BTreeSet::from([
            "oer-portable-time-values".into(),
            "oer-portable-values-wire".into(),
            "oer-protocols-radio-regulatory".into(),
        ]),
    )]);
    assert!(
        forbidden_paths(&clean, "oer-protocols-ieee80211-wire", above_ieee80211_wire).is_empty()
    );
}

/// Each workspace package's name and its directory below the root.
fn workspace_package_paths() -> BTreeMap<String, String> {
    packages(&root())
        .into_iter()
        .filter_map(|(path, manifest)| {
            let name = manifest.get("package")?.get("name")?.as_str()?;
            Some((name.to_owned(), path))
        })
        .collect()
}

/// The workspace packages among `dependencies` outside `allowed`, judged by
/// name or by directory.
fn disallowed_workspace_dependencies(
    dependencies: &BTreeSet<String>,
    paths: &BTreeMap<String, String>,
    allowed: impl Fn(&str, &str) -> bool,
) -> Vec<String> {
    dependencies
        .iter()
        .filter_map(|name| {
            let path = paths.get(name)?;
            (!allowed(name, path)).then(|| format!("{name} ({path})"))
        })
        .collect()
}

fn portable_or_radio(path: &str) -> bool {
    path.starts_with("portable/") || path.starts_with("protocols/radio/")
}

/// The layer table of `docs/repository-layout.md`: the frame cipher takes
/// only the wire formats (the IEEE 802 and IEEE 802.11 wires), the security contract and portable support; the
/// port takes the wire formats, the security contract, portable support and
/// the radio vocabulary; the conformance suite takes the port, the formats,
/// the security contract (the key a run installs) and portable support; the reference model takes the port, its
/// conformance suite, the formats, the contract and the cipher beside them.
fn ieee80211_layer_allows(package: &str, name: &str, path: &str) -> bool {
    const CONTRACT: &str = "oer-protocols-ieee80211-contracts-security";
    const ADDRESSES: &str = "oer-protocols-ieee802-wire";
    match package {
        "oer-protocols-ieee80211-core-security-cipher" => {
            ["oer-protocols-ieee80211-wire", ADDRESSES, CONTRACT].contains(&name)
                || path.starts_with("portable/")
        }
        "oer-protocols-ieee80211-contracts-lower-mac" => {
            ["oer-protocols-ieee80211-wire", ADDRESSES, CONTRACT].contains(&name)
                || portable_or_radio(path)
        }
        "oer-protocols-ieee80211-testing-conformance" => {
            [
                "oer-protocols-ieee80211-contracts-lower-mac",
                "oer-protocols-ieee80211-wire",
                ADDRESSES,
                CONTRACT,
            ]
            .contains(&name)
                || path.starts_with("portable/")
        }
        "oer-protocols-ieee80211-testing-model" => {
            [
                "oer-protocols-ieee80211-contracts-lower-mac",
                "oer-protocols-ieee80211-testing-conformance",
                "oer-protocols-ieee80211-wire",
                ADDRESSES,
                "oer-protocols-ieee80211-core-security-cipher",
                CONTRACT,
            ]
            .contains(&name)
                || portable_or_radio(path)
        }
        _ => true,
    }
}

#[test]
fn ieee80211_cipher_port_and_model_take_only_the_layers_below_them() {
    let graph = workspace_dependency_graph();
    let paths = workspace_package_paths();
    for package in [
        "oer-protocols-ieee80211-core-security-cipher",
        "oer-protocols-ieee80211-contracts-lower-mac",
        "oer-protocols-ieee80211-testing-conformance",
        "oer-protocols-ieee80211-testing-model",
    ] {
        let dependencies = graph.get(package).expect("workspace package");
        let violations = disallowed_workspace_dependencies(dependencies, &paths, |name, path| {
            ieee80211_layer_allows(package, name, path)
        });
        assert!(
            violations.is_empty(),
            "{package} depends on a layer above or beside it: {violations:?}"
        );
    }
}

#[test]
fn ieee80211_layer_table_rejects_cores_chips_and_a_cipher_on_the_port() {
    let paths = BTreeMap::from([
        (
            "oer-protocols-ieee80211-wire".into(),
            "protocols/ieee80211/wire".into(),
        ),
        (
            "oer-protocols-ieee802-wire".into(),
            "protocols/ieee802/wire".into(),
        ),
        (
            "oer-protocols-ieee80211-contracts-lower-mac".into(),
            "protocols/ieee80211/contracts/lower-mac".into(),
        ),
        (
            "oer-protocols-ieee80211-core-security-cipher".into(),
            "protocols/ieee80211/core/security/cipher".into(),
        ),
        (
            "oer-protocols-ieee80211-core-roles-sta".into(),
            "protocols/ieee80211/core/roles/sta".into(),
        ),
        (
            "oer-protocols-radio-contracts-installation".into(),
            "protocols/radio/contracts/installation".into(),
        ),
        (
            "oer-portable-values-wire".into(),
            "portable/values/wire".into(),
        ),
        (
            "oer-soc-espressif-esp32s31-hal".into(),
            "soc/espressif/esp32s31/hal".into(),
        ),
    ]);
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
format = { package = "oer-protocols-ieee80211-wire", version = "1" }
addresses = { package = "oer-protocols-ieee802-wire", version = "1" }
port = { package = "oer-protocols-ieee80211-contracts-lower-mac", version = "1" }
support = { package = "oer-portable-values-wire", version = "1" }
aes = "0.8"
[target.'cfg(target_arch = "riscv32")'.dependencies]
hal = { package = "oer-soc-espressif-esp32s31-hal", version = "1", optional = true }
[dev-dependencies]
station = { package = "oer-protocols-ieee80211-core-roles-sta", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let dependencies = normal_dependencies(&manifest, &workspace);
    assert_eq!(
        disallowed_workspace_dependencies(&dependencies, &paths, |name, path| {
            ieee80211_layer_allows("oer-protocols-ieee80211-core-security-cipher", name, path)
        }),
        [
            "oer-protocols-ieee80211-contracts-lower-mac (protocols/ieee80211/contracts/lower-mac)",
            "oer-soc-espressif-esp32s31-hal (soc/espressif/esp32s31/hal)",
        ]
    );
    let model = BTreeSet::from([
        "oer-protocols-ieee80211-contracts-lower-mac".into(),
        "oer-protocols-ieee80211-core-security-cipher".into(),
        "oer-protocols-radio-contracts-installation".into(),
        "oer-protocols-ieee80211-core-roles-sta".into(),
    ]);
    assert_eq!(
        disallowed_workspace_dependencies(&model, &paths, |name, path| {
            ieee80211_layer_allows("oer-protocols-ieee80211-testing-model", name, path)
        }),
        ["oer-protocols-ieee80211-core-roles-sta (protocols/ieee80211/core/roles/sta)"]
    );
}

/// What the Wi-Fi runtime reaches by no normal path: chip crates (their
/// HALs, drivers and executor binding among them), an executor and Embassy
/// time. It binds no executor and takes time from `oer-portable-time-values`.
fn below_the_ieee80211_runtime(paths: &BTreeMap<String, String>, name: &str) -> bool {
    paths.get(name).is_some_and(|path| path.starts_with("soc/"))
        || ["embassy-time", "embassy-executor"].contains(&name)
}

/// The air formats and frame protection the runtime never names: the cores
/// parse, build and protect frames and hand it finished actions.
const BESIDE_THE_IEEE80211_RUNTIME: [&str; 2] = [
    "oer-protocols-ieee80211-wire",
    "oer-protocols-ieee80211-core-security-cipher",
];

fn runtime_direct_violations(dependencies: &BTreeSet<String>) -> Vec<String> {
    dependencies
        .iter()
        .filter(|name| BESIDE_THE_IEEE80211_RUNTIME.contains(&name.as_str()))
        .cloned()
        .collect()
}

#[test]
fn the_ieee80211_runtime_takes_neither_formats_cipher_chips_nor_an_executor() {
    let graph = workspace_dependency_graph();
    let paths = workspace_package_paths();
    let direct = graph
        .get("oer-protocols-ieee80211-runtime")
        .expect("the runtime is a workspace package");
    assert!(
        runtime_direct_violations(direct).is_empty(),
        "the runtime depends on formats or the cipher: {:?}",
        runtime_direct_violations(direct)
    );
    let violations = forbidden_paths(&graph, "oer-protocols-ieee80211-runtime", |name| {
        below_the_ieee80211_runtime(&paths, name)
    });
    assert!(
        violations.is_empty(),
        "the runtime reaches a chip, an executor or Embassy time: {violations:?}"
    );
}

#[test]
fn the_ieee80211_runtime_rule_rejects_formats_and_transitive_chip_and_time_paths() {
    let paths = BTreeMap::from([(
        "oer-soc-espressif-family-platform-executor".into(),
        "soc/espressif/family/platform/executor".into(),
    )]);
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
format = { package = "oer-protocols-ieee80211-wire", version = "1" }
station = { package = "oer-protocols-ieee80211-core-roles-sta", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
clock = { package = "embassy-time", version = "0.5", optional = true }
[dev-dependencies]
protect = { package = "oer-protocols-ieee80211-core-security-cipher", version = "1" }
policy = { package = "oer-soc-espressif-family-radio-ieee80211-policy", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let direct = normal_dependencies(&manifest, &workspace);
    assert_eq!(
        runtime_direct_violations(&direct),
        ["oer-protocols-ieee80211-wire"]
    );
    let graph = BTreeMap::from([
        ("oer-protocols-ieee80211-runtime".into(), direct),
        (
            "oer-protocols-ieee80211-core-roles-sta".into(),
            BTreeSet::from(["helper".into()]),
        ),
        (
            "helper".into(),
            BTreeSet::from(["oer-soc-espressif-family-platform-executor".into()]),
        ),
    ]);
    assert_eq!(
        forbidden_paths(&graph, "oer-protocols-ieee80211-runtime", |name| {
            below_the_ieee80211_runtime(&paths, name)
        }),
        [
            "oer-protocols-ieee80211-runtime -> embassy-time",
            "oer-protocols-ieee80211-runtime -> oer-protocols-ieee80211-core-roles-sta -> helper -> oer-soc-espressif-family-platform-executor",
        ]
    );
}

/// The contracts that name a future or a waker: two whose sides wake one
/// another (a chip's driver tells the installation's task, a device tells the
/// network's), and the one that runs an installation under its brand, whose
/// body is a future.
const CONTRACTS_THAT_WAKE: [&str; 3] = [
    "protocols/ieee80211/contracts/lower-mac",
    "protocols/network/contracts/ethernet",
    "protocols/radio/contracts/installation",
];

/// Whether the protocol package at `path` must never wait: every package
/// under `protocols/` but a runtime, a model, an agent, a package under
/// `testing/` and [`CONTRACTS_THAT_WAKE`]. They take inputs and return
/// actions as values; the set is computed, so a new core is covered the day
/// it appears.
fn must_not_wait(path: &str) -> bool {
    let Some(below) = path.strip_prefix("protocols/") else {
        return false;
    };
    let leaf = below.rsplit('/').next().unwrap_or(below);
    !["runtime", "model", "agent"].contains(&leaf)
        && !below.split('/').any(|part| part == "testing")
        && !CONTRACTS_THAT_WAKE.contains(&path)
}

/// The production files of a package that must not wait which still do,
/// with their exact marker counts and the change that removes each. The
/// list only shrinks: a lower count lowers its entry, and a file without
/// markers leaves it. No new file belongs here.
const WAITING_DEVIATIONS: &[(&str, usize, &str)] = &[];

/// The identifiers of waiting: an `async` item and the task vocabulary.
const WAITING: [&str; 5] = ["async", "Future", "Poll", "Waker", "Context"];

/// Whether an outer attribute's tokens configure its item for tests only:
/// `cfg(test)` or a `cfg(all(test, ...))`.
fn test_only(attribute: &TokenStream) -> bool {
    let mut tokens = attribute.clone().into_iter();
    let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
        (tokens.next(), tokens.next())
    else {
        return false;
    };
    if name != "cfg" {
        return false;
    }
    let mut predicate = arguments.stream().into_iter();
    match (predicate.next(), predicate.next()) {
        (Some(TokenTree::Ident(test)), None) => test == "test",
        (Some(TokenTree::Ident(all)), Some(TokenTree::Group(terms))) if all == "all" => terms
            .stream()
            .into_iter()
            .any(|term| matches!(term, TokenTree::Ident(term) if term == "test")),
        _ => false,
    }
}

/// The `#[path = "..."]` of an outer attribute.
fn path_attribute(attribute: &TokenStream) -> Option<String> {
    let mut tokens = attribute.clone().into_iter();
    match (tokens.next(), tokens.next(), tokens.next()) {
        (
            Some(TokenTree::Ident(name)),
            Some(TokenTree::Punct(equals)),
            Some(TokenTree::Literal(path)),
        ) if name == "path" && equals.as_char() == '=' => {
            Some(path.to_string().trim_matches('"').to_owned())
        }
        _ => None,
    }
}

/// Whether an identifier marks waiting or sequencing for a scan. It is
/// asked of each identifier, and of `Type::name` where the identifier
/// follows a path's `::` after another one.
type Marker = dyn Fn(&str) -> bool;

/// What a walk of production code shows its visitor: a token at its index
/// in its group, the attribute of a production item, or a module file it
/// could not read.
enum Seen<'a> {
    Token(&'a [TokenTree], usize),
    Attribute(&'a TokenStream),
    Unreadable,
}

/// A walk's visitor: what it was shown, with the file it is in.
type Visit<'v> = dyn FnMut(&Path, Seen<'_>) + 'v;

/// Walk the production tokens of one module body: items configured for
/// tests are skipped; out-of-line production modules are followed from
/// `directory`. A `#[path]` at the top of a file is relative to the file's
/// own directory, inside an inline module to that module's directory. Each
/// token is shown to `visit` before its group is walked, and each attribute
/// of a production item before the item.
/// Where a walked module body is: a file's top, whose `#[path]` is relative
/// to the file's own directory, or an inline module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    FileTop,
    Inline,
}

fn walk(
    fs: &dyn FileSystem,
    tokens: TokenStream,
    directory: &Path,
    file: &Path,
    nesting: Nesting,
    visit: &mut Visit,
) {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut index = 0;
    let mut attributes = Vec::new();
    while let Some(token) = tokens.get(index) {
        index += 1;
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => {
                if let Some(TokenTree::Group(attribute)) = tokens.get(index)
                    && attribute.delimiter() == Delimiter::Bracket
                {
                    attributes.push(attribute.stream());
                    index += 1;
                    continue;
                }
            }
            // A visibility keeps the item's attributes: `#[cfg(test)] pub mod`.
            TokenTree::Ident(word) if word == "pub" => {
                if let Some(TokenTree::Group(scope)) = tokens.get(index)
                    && scope.delimiter() == Delimiter::Parenthesis
                {
                    index += 1;
                }
                continue;
            }
            TokenTree::Ident(word) if word == "mod" => {
                let test = attributes.iter().any(test_only);
                let path = attributes.iter().find_map(path_attribute);
                if !test {
                    for attribute in &attributes {
                        visit(file, Seen::Attribute(attribute));
                    }
                }
                attributes.clear();
                let (Some(TokenTree::Ident(name)), Some(body)) =
                    (tokens.get(index), tokens.get(index + 1))
                else {
                    continue;
                };
                index += 2;
                if test {
                    continue;
                }
                match body {
                    TokenTree::Group(inline) if inline.delimiter() == Delimiter::Brace => {
                        walk(
                            fs,
                            inline.stream(),
                            &directory.join(name.to_string()),
                            file,
                            Nesting::Inline,
                            visit,
                        );
                    }
                    _ => {
                        let child = match path {
                            Some(path) if nesting == Nesting::FileTop => {
                                file.parent().unwrap_or(directory).join(path)
                            }
                            Some(path) => directory.join(path),
                            None if kind(fs, &directory.join(format!("{name}.rs")))
                                == Some(Kind::File) =>
                            {
                                directory.join(format!("{name}.rs"))
                            }
                            None => directory.join(name.to_string()).join("mod.rs"),
                        };
                        walk_file(fs, &child, visit);
                    }
                }
                continue;
            }
            _ => {}
        }
        if attributes.iter().any(test_only) {
            // Skip the test-only item: through its first brace body or `;`.
            let mut current = Some(token);
            while let Some(token) = current {
                match token {
                    TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => break,
                    TokenTree::Punct(end) if end.as_char() == ';' => break,
                    _ => {}
                }
                current = tokens.get(index);
                index += 1;
            }
            attributes.clear();
            continue;
        }
        for attribute in &attributes {
            visit(file, Seen::Attribute(attribute));
        }
        attributes.clear();
        visit(file, Seen::Token(&tokens, index - 1));
        // Item bodies (`impl`, `fn`, blocks) skip their test-only items too.
        if let TokenTree::Group(group) = token {
            walk(fs, group.stream(), directory, file, Nesting::Inline, visit);
        }
    }
}

/// Walk a module file: `lib.rs` and `mod.rs` own their directory; another
/// file `name.rs` owns `name/`.
fn walk_file(fs: &dyn FileSystem, file: &Path, visit: &mut Visit) {
    let tokens = read_to_string(fs, file)
        .ok()
        .and_then(|source| source.parse::<TokenStream>().ok());
    let (Some(tokens), Some(stem), Some(parent)) = (tokens, file.file_stem(), file.parent()) else {
        // A module the scan cannot read is reported, never skipped.
        visit(file, Seen::Unreadable);
        return;
    };
    let stem = stem.to_string_lossy();
    let directory = if ["lib", "mod", "main"].contains(&stem.as_ref()) {
        parent.to_path_buf()
    } else {
        parent.join(stem.as_ref())
    };
    walk(fs, tokens, &directory, file, Nesting::FileTop, visit);
}

/// Walk a crate root: it owns its directory, whatever its name (a binary's
/// `src/hardware.rs` declares its modules beside it).
fn walk_crate_root(fs: &dyn FileSystem, file: &Path, visit: &mut Visit) {
    let tokens = read_to_string(fs, file)
        .ok()
        .and_then(|source| source.parse::<TokenStream>().ok());
    let (Some(tokens), Some(parent)) = (tokens, file.parent()) else {
        visit(file, Seen::Unreadable);
        return;
    };
    walk(fs, tokens, parent, file, Nesting::FileTop, visit);
}

/// The identifiers `marker` accepts in a walk, each with its file; a module
/// the walk could not read is reported, never skipped.
fn markers<'m>(marker: &'m Marker, found: &'m mut Vec<String>) -> impl FnMut(&Path, Seen<'_>) + 'm {
    move |file, seen| match seen {
        Seen::Unreadable => found.push(format!("{}: unreadable module", file.display())),
        Seen::Attribute(_) => {}
        Seen::Token(tokens, at) => {
            let Some(token) = tokens.get(at) else {
                return;
            };
            // The path's last two segments, when `word` follows `Type::`.
            let qualified = match (
                at.checked_sub(3).and_then(|at| tokens.get(at)),
                at.checked_sub(2).and_then(|at| tokens.get(at)),
                at.checked_sub(1).and_then(|at| tokens.get(at)),
                token,
            ) {
                (
                    Some(TokenTree::Ident(owner)),
                    Some(TokenTree::Punct(first)),
                    Some(TokenTree::Punct(second)),
                    TokenTree::Ident(word),
                ) if first.as_char() == ':' && second.as_char() == ':' => {
                    Some(format!("{owner}::{word}"))
                }
                _ => None,
            };
            match token {
                TokenTree::Ident(word) if marker(&word.to_string()) => {
                    found.push(format!("{}: {word}", file.display()));
                }
                TokenTree::Ident(_) if qualified.as_deref().is_some_and(marker) => {
                    let qualified = qualified.unwrap_or_default();
                    found.push(format!("{}: {qualified}", file.display()));
                }
                _ => {}
            }
        }
    }
}

/// The identifiers `marker` accepts in the production module `file` and the
/// modules it reaches.
fn production_file_markers(
    fs: &dyn FileSystem,
    file: &Path,
    marker: &Marker,
    found: &mut Vec<String>,
) {
    walk_file(fs, file, &mut markers(marker, found));
}

/// The identifiers `marker` accepts from a crate root.
fn crate_root_markers(fs: &dyn FileSystem, file: &Path, marker: &Marker, found: &mut Vec<String>) {
    walk_crate_root(fs, file, &mut markers(marker, found));
}

fn waiting(word: &str) -> bool {
    WAITING.contains(&word)
}

#[test]
fn protocol_cores_never_wait_outside_their_tests() {
    let root = root();
    let mut found = BTreeMap::new();
    let mut cores = 0;
    for (path, manifest) in packages(&root)
        .into_iter()
        .filter(|(path, _)| must_not_wait(path))
    {
        cores += 1;
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            found.extend(marker_counts(&Host, &root, &crate_root, &waiting));
        }
    }
    // The rule takes the cores the tree has today, and more as they come.
    assert!(cores >= 17, "only {cores} packages must not wait");
    let known = WAITING_DEVIATIONS
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn every_protocol_package_but_runtimes_models_tests_and_three_contracts_must_not_wait() {
    for core in [
        "protocols/ieee80211/core/upper-mac",
        "protocols/ieee80211/wire",
        "protocols/network/core",
        "protocols/bridges/ieee80211-ethernet",
        "protocols/radio/contracts/coex",
        "protocols/hil/protocol",
        "protocols/ieee80211/contracts/security",
        // A core that does not exist yet is taken the day it appears.
        "protocols/zigbee/nwk",
    ] {
        assert!(must_not_wait(core), "{core}");
    }
    for other in [
        "protocols/ieee80211/runtime",
        "protocols/network/contracts/ethernet",
        "protocols/example/model",
        "protocols/hil/agent",
        "protocols/ieee80211/testing/conformance",
        "protocols/network/testing/model",
        "protocols/radio/contracts/installation",
        "portable/time/values",
        "soc/espressif/esp32s31/hal",
    ] {
        assert!(!must_not_wait(other), "{other}");
    }
}

#[test]
fn the_waiting_scan_skips_tests_and_follows_production_modules() {
    let fs = Memory::new();
    let source = Path::new(TREE).join("src");
    fs.create_dir(Path::new(TREE)).expect("tree");
    fs.create_dir(&source).expect("source directory");
    fs.create_dir(&source.join("machine"))
        .expect("module directory");
    fs.put(
        &source.join("lib.rs"),
        br#"
pub mod machine;
#[cfg(test)]
mod tests;
#[cfg(all(test, not(target_arch = "riscv32")))]
fn fixture(cx: &mut core::task::Context<'_>) {}
#[cfg(test)]
use core::task::Waker;
// A Future in a comment, and "async" in a string, are not code.
pub const NAME: &str = "async";
"#,
    )
    .expect("root");
    fs.put(
        &source.join("machine.rs"),
        b"pub struct StaTxContext;\nmod inner { pub async fn wait() {} }\n#[path = \"beside.rs\"]\npub(crate) mod beside;\n#[cfg(test)]\npub mod checks { async fn f() {} }\nimpl StaTxContext {\n    #[cfg(test)]\n    pub(crate) fn fixture() { loop {} }\n    pub fn live(&self) -> Poll { todo!() }\n}\n",
    )
    .expect("module");
    fs.put(
        &source.join("beside.rs"),
        b"pub fn poll_beside() -> Poll {}",
    )
    .expect("module beside its parent");
    fs.put(
        &source.join("tests.rs"),
        b"fn poll() -> core::task::Poll<()> { core::task::Poll::Pending }",
    )
    .expect("tests");
    let mut found = Vec::new();
    production_file_markers(&fs, &source.join("lib.rs"), &waiting, &mut found);
    assert_eq!(
        found,
        [
            format!("{}: async", source.join("machine.rs").display()),
            format!("{}: Poll", source.join("beside.rs").display()),
            format!("{}: Poll", source.join("machine.rs").display()),
        ]
    );
}

/// A workspace package as the structure rules see it: its directory below the
/// root, its name, whether it builds a program, and the packages of its
/// normal dependencies (optional and target-specific ones included).
struct Member {
    path: String,
    name: String,
    executable: bool,
    dependencies: BTreeSet<String>,
    build_dependencies: BTreeSet<String>,
}

/// Whether the package has a binary target: `src/main.rs`, `src/bin/*` or a
/// `[[bin]]` entry.
fn has_binary(fs: &dyn FileSystem, directory: &Path, manifest: &toml::Value) -> bool {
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

fn workspace_members() -> Vec<Member> {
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

/// The members whose package name is not the one their path gives.
fn name_violations(members: &[Member]) -> Vec<String> {
    members
        .iter()
        .filter_map(|member| {
            let expected = expected_name(&member.path);
            (member.name != expected).then(|| {
                format!(
                    "{}: named {}, expected {expected}",
                    member.path, member.name
                )
            })
        })
        .collect()
}

#[test]
fn every_package_is_named_by_its_path() {
    let members = workspace_members();
    assert!(members.len() > 100, "the workspace members are read");
    let violations = name_violations(&members);
    assert!(
        violations.is_empty(),
        "package names off the path rule:\n{}",
        violations.join("\n")
    );
}

/// What a test member builds: an executable or a library.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Built {
    Executable,
    Library,
}

fn member(path: &str, name: &str, built: Built, dependencies: &[&str]) -> Member {
    Member {
        path: path.to_owned(),
        name: name.to_owned(),
        executable: built == Built::Executable,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: BTreeSet::new(),
    }
}

/// Direct normal uses of external async crates and of the RustCrypto AES
/// cipher. Transitive dependencies of the network stack and bt-hci are
/// outside this rule; dev dependencies are outside `Member::dependencies`.
fn external_crate_allowed(path: &str, role: Role, dependency: &str) -> bool {
    match dependency {
        "embassy-futures" => !matches!(
            role,
            Role::Facts
                | Role::Pac
                | Role::Hal
                | Role::CoreSidePolicy
                | Role::Protocol(ProtocolRole::Wire | ProtocolRole::Cipher | ProtocolRole::Core)
        ),
        "embassy-sync" => false,
        "embassy-time" => {
            path == "portable/time/embassy"
                // The application entry re-exports the executors' clock.
                || path == "soc/espressif/esp32s31/entry"
        }
        "embassy-time-driver" => path == "soc/espressif/family/platform/executor",
        "trouble-host" => image_path(path),
        "bt-hci" => false,
        // The RustCrypto cipher is a product dependency of the software AES
        // engine alone; a host tool may take it as its reference.
        "aes" => path.starts_with("portable/crypto/software/") || role == Role::Tool,
        // P-256 is the software curve engine's alone. The security core's
        // tests take it for a second computation, the accelerator's host
        // model computes by it, and the ECC facts probe measures it beside
        // the accelerator.
        "p256" => {
            path.starts_with("portable/crypto/software/")
                || path == "ip/espressif/ecc/model"
                || path == "hil/probes/esp32s31-ecc-facts"
                || role == Role::Tool
        }
        _ => true,
    }
}

fn external_crate_violations(members: &[Member]) -> Result<BTreeSet<Edge>, String> {
    let mut found = BTreeSet::new();
    for member in members {
        let role = role(&member.path).ok_or_else(|| format!("no role: {}", member.path))?;
        found.extend(
            member
                .dependencies
                .iter()
                .filter(|dependency| !external_crate_allowed(&member.path, role, dependency))
                .map(|dependency| (member.path.clone(), dependency.clone())),
        );
    }
    Ok(found)
}

/// Remaining direct embassy-sync edges and the change that removes them.
const EXTERNAL_ASYNC_CRATES: &[Deviation] = &[];

#[test]
fn external_embassy_crates_follow_the_role_table() {
    let differences = deviation_differences(
        &external_crate_violations(&workspace_members()).expect("workspace roles"),
        EXTERNAL_ASYNC_CRATES,
    );
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn external_crates_reject_aliased_optional_target_and_runtime_stack_edges() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
cooperate = { workspace = true, optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
signal = { package = "embassy-sync", version = "1", optional = true }
host = { package = "trouble-host", version = "1", optional = true }
clock = { package = "embassy-time", version = "1" }
abi = { package = "embassy-time-driver", version = "1" }
codec = { package = "bt-hci", version = "1" }
[dev-dependencies]
embassy-sync = "1"
[build-dependencies]
embassy-sync = "1"
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str(
        "[dependencies]\ncooperate = { package = 'embassy-futures', version = '1' }",
    )
    .expect("workspace");
    let dependencies = normal_dependencies(&manifest, &workspace);
    let path = "protocols/ieee80211/runtime";
    let runtime = Member {
        dependencies: dependencies.clone(),
        ..member(path, "oer-protocols-ieee80211-runtime", Built::Library, &[])
    };
    assert_eq!(
        external_crate_violations(&[runtime]).expect("runtime role"),
        [
            "bt-hci",
            "embassy-sync",
            "embassy-time",
            "embassy-time-driver",
            "trouble-host",
        ]
        .map(|dependency| (path.to_owned(), dependency.to_owned()))
        .into()
    );
    let core = Member {
        dependencies,
        ..member(
            "protocols/ieee80211/core/roles/sta",
            "oer-protocols-ieee80211-core-roles-sta",
            Built::Library,
            &[],
        )
    };
    assert!(
        external_crate_violations(&[core])
            .expect("core role")
            .contains(&(
                "protocols/ieee80211/core/roles/sta".into(),
                "embassy-futures".into(),
            ))
    );
    let dev_only: toml::Value =
        toml::from_str("[dev-dependencies]\nembassy-sync = '1'").expect("dev manifest");
    assert!(normal_dependencies(&dev_only, &workspace).is_empty());
    assert!(!external_crate_allowed(
        path,
        role(path).unwrap(),
        "embassy-sync"
    ));
}

/// What an IEEE 802.11 protocol package never takes as a direct normal
/// dependency: trace records, transport serialization, HIL and the network
/// codec. Its owners report to the sink their caller lends a call
/// (`oer-portable-records-contracts-events`); a composition or an image chooses what an event becomes and how
/// it leaves the device. Network fields reach it only through the bridge
/// (`protocols/bridges/ieee80211-ethernet`).
fn ieee80211_foreign_dependency(dependency: &str) -> bool {
    matches!(
        dependency,
        "oer-portable-records-trace"
            | "serde"
            | "postcard"
            | "postcard-schema"
            | "oer-protocols-network-wire"
    ) || dependency.starts_with("oer-protocols-hil-")
}

fn ieee80211_foreign_edges(members: &[Member]) -> BTreeSet<Edge> {
    members
        .iter()
        .filter(|member| member.path.starts_with("protocols/ieee80211/"))
        .flat_map(|member| {
            member
                .dependencies
                .iter()
                .filter(|dependency| ieee80211_foreign_dependency(dependency))
                .map(|dependency| (member.path.clone(), dependency.clone()))
        })
        .collect()
}

/// The strict codecs, each with its every normal and build dependency: the
/// IEEE 802 wire stands on `oer-portable-values-wire`, the two wires that carry its
/// addresses on both; each may take the values of time, never its ports,
/// and the two above it the bounded lengths of their owned prefixes.
const STRICT_CODECS: [(&str, &[&str]); 3] = [
    (
        "protocols/ieee802/wire",
        &["oer-portable-time-values", "oer-portable-values-wire"],
    ),
    (
        "protocols/ieee80211/wire",
        &[
            "oer-portable-values-bounded",
            "oer-portable-time-values",
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
        ],
    ),
    (
        "protocols/network/wire",
        &[
            "oer-portable-values-bounded",
            "oer-portable-time-values",
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
        ],
    ),
];

/// A strict codec's dependencies other than its own list's, normal or build,
/// optional or target-specific.
fn strict_codec_edges(members: &[Member]) -> BTreeSet<Edge> {
    STRICT_CODECS
        .iter()
        .flat_map(|(path, allowed)| {
            members
                .iter()
                .filter(move |member| member.path == *path)
                .flat_map(move |member| {
                    member
                        .dependencies
                        .iter()
                        .chain(&member.build_dependencies)
                        .filter(|dependency| !allowed.contains(&dependency.as_str()))
                        .map(|dependency| (member.path.clone(), dependency.clone()))
                })
        })
        .collect()
}

#[test]
fn the_strict_codecs_depend_on_oer_wire_and_on_the_ieee802_wire_alone() {
    let members = workspace_members();
    for (path, _) in STRICT_CODECS {
        assert!(members.iter().any(|member| member.path == path), "{path}");
    }
    let edges = strict_codec_edges(&members);
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn a_strict_codec_refuses_optional_target_and_build_dependencies() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
oer-portable-values-wire = { path = "../../../portable/values/wire" }
oer-protocols-ieee802-wire = { path = "../../ieee802/wire" }
oer-portable-time-values = { path = "../../../portable/time/values" }
clock = { package = "oer-portable-time-contracts-clock", path = "../../../portable/time/contracts/clock", optional = true }
regulatory = { package = "oer-protocols-radio-regulatory", path = "../../radio/regulatory", optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
zeroize = "1"
[build-dependencies]
cc = "1"
[dev-dependencies]
tempfile = "3"
"#,
    )
    .expect("manifest");
    let workspace = toml::Value::Table(toml::Table::new());
    let codec = Member {
        dependencies: normal_dependencies(&manifest, &workspace),
        build_dependencies: scoped_dependencies(&manifest, &workspace, "build-dependencies"),
        ..member(
            "protocols/ieee80211/wire",
            "oer-protocols-ieee80211-wire",
            Built::Library,
            &[],
        )
    };
    let other = member(
        "protocols/ieee80211/core/roles/sta",
        "oer-protocols-ieee80211-core-roles-sta",
        Built::Library,
        &["zeroize"],
    );
    assert_eq!(
        strict_codec_edges(&[codec, other]),
        [
            "cc",
            "oer-portable-time-contracts-clock",
            "oer-protocols-radio-regulatory",
            "zeroize",
        ]
        .map(|dependency| ("protocols/ieee80211/wire".to_owned(), dependency.to_owned()))
        .into()
    );
    // The addresses' crate stands below both wires and takes neither.
    let addresses = member(
        "protocols/ieee802/wire",
        "oer-protocols-ieee802-wire",
        Built::Library,
        &["oer-portable-values-wire", "oer-protocols-ieee80211-wire"],
    );
    let network = member(
        "protocols/network/wire",
        "oer-protocols-network-wire",
        Built::Library,
        &[
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
            "oer-protocols-ieee80211-wire",
        ],
    );
    assert_eq!(
        strict_codec_edges(&[addresses, network]),
        ["protocols/ieee802/wire", "protocols/network/wire"]
            .map(|path| (path.to_owned(), "oer-protocols-ieee80211-wire".to_owned()))
            .into()
    );
}

/// The workspace edges by which a protocol contract reaches another layer
/// than portable support.
fn contract_edges(members: &[Member], roles: &BTreeMap<String, Role>) -> BTreeSet<Edge> {
    members
        .iter()
        .filter(|member| role(&member.path) == Some(Role::Protocol(ProtocolRole::Contract)))
        .flat_map(|member| {
            member
                .dependencies
                .iter()
                .filter(|dependency| {
                    roles
                        .get(*dependency)
                        .is_some_and(|role| *role != Role::Portable)
                })
                .map(|dependency| (member.path.clone(), dependency.clone()))
        })
        .collect()
}

#[test]
fn a_protocol_contract_depends_on_no_protocol_package() {
    let members = workspace_members();
    assert!(
        members
            .iter()
            .any(|member| member.path == "protocols/ieee80211/contracts/security")
    );
    let edges = contract_edges(&members, &workspace_roles());
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn a_contract_edge_to_a_wire_or_core_is_found_and_portable_support_is_not() {
    let contract = member(
        "protocols/ieee80211/contracts/security",
        "oer-protocols-ieee80211-contracts-security",
        Built::Library,
        &[
            "oer-portable-values-wire",
            "oer-protocols-ieee80211-wire",
            "oer-protocols-ieee80211-core-roles-sta",
            "zeroize",
        ],
    );
    let roles = BTreeMap::from([
        ("oer-portable-values-wire".to_owned(), Role::Portable),
        (
            "oer-protocols-ieee80211-wire".to_owned(),
            Role::Protocol(ProtocolRole::Wire),
        ),
        (
            "oer-protocols-ieee80211-core-roles-sta".to_owned(),
            Role::Protocol(ProtocolRole::Core),
        ),
    ]);
    assert_eq!(
        contract_edges(&[contract], &roles),
        [
            "oer-protocols-ieee80211-core-roles-sta",
            "oer-protocols-ieee80211-wire"
        ]
        .map(|dependency| (
            "protocols/ieee80211/contracts/security".to_owned(),
            dependency.to_owned()
        ))
        .into()
    );
}

#[test]
fn ieee80211_protocol_packages_take_no_trace_serialization_hil_or_network_codec() {
    let edges = ieee80211_foreign_edges(&workspace_members());
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn ieee80211_foreign_dependencies_include_aliases_and_spare_other_families() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
events = { package = "oer-portable-records-contracts-events", path = "../../../portable/records/contracts/events" }
records = { package = "oer-portable-records-trace", path = "../../../portable/records/trace" }
fields = { package = "oer-protocols-network-wire", path = "../../network/wire" }
bridge = { package = "oer-protocols-bridges-ieee80211-ethernet", path = "../../bridges/ieee80211-ethernet" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
schema = { package = "postcard-schema", version = "0.2", optional = true }
agent = { package = "oer-protocols-hil-agent", path = "../../hil/agent" }
[dev-dependencies]
serde = "1"
"#,
    )
    .expect("manifest");
    let workspace = toml::Value::Table(toml::Table::new());
    let dependencies = normal_dependencies(&manifest, &workspace);
    let runtime = Member {
        dependencies: dependencies.clone(),
        ..member(
            "protocols/ieee80211/runtime",
            "oer-protocols-ieee80211-runtime",
            Built::Library,
            &[],
        )
    };
    let port = Member {
        dependencies,
        ..member(
            "soc/espressif/esp32s31/drivers/radio/ieee80211",
            "oer-soc-espressif-esp32s31-drivers-radio-ieee80211",
            Built::Library,
            &[],
        )
    };
    assert_eq!(
        ieee80211_foreign_edges(&[runtime, port]),
        [
            "oer-protocols-hil-agent",
            "oer-protocols-network-wire",
            "oer-portable-records-trace",
            "postcard-schema"
        ]
        .map(|dependency| (
            "protocols/ieee80211/runtime".to_owned(),
            dependency.to_owned()
        ))
        .into()
    );
}

#[test]
fn external_crate_homes_and_futures_exclusions_are_explicit() {
    for (dependency, allowed) in [
        ("embassy-time", vec!["portable/time/embassy"]),
        (
            "embassy-time-driver",
            vec!["soc/espressif/family/platform/executor"],
        ),
        ("trouble-host", vec!["hil/probes/esp32s31-peer-overdue"]),
        ("bt-hci", vec![]),
    ] {
        for path in allowed {
            assert!(
                external_crate_allowed(path, role(path).unwrap(), dependency),
                "{path} -> {dependency}"
            );
        }
        for path in [
            "portable/time/contracts/clock",
            "protocols/ieee80211/runtime",
            "soc/espressif/esp32s31/hal",
            "lab/fixture-helpers",
        ] {
            assert!(
                !external_crate_allowed(path, role(path).unwrap(), dependency),
                "{path} -> {dependency}"
            );
        }
    }
    // The RustCrypto AES cipher: the software engine and host tools take it;
    // the cipher, the cores, the drivers and the HIL services that carried a
    // software block take the engine's crate instead.
    for path in [
        "portable/crypto/software/aes",
        "hil/scenarios/aes",
        "lab/fixture-helpers",
    ] {
        assert!(
            external_crate_allowed(path, role(path).unwrap(), "aes"),
            "{path} -> aes"
        );
    }
    for path in [
        "protocols/ieee80211/core/security/cipher",
        "protocols/ieee80211/core/security/rsn",
        "protocols/ieee80211/core/roles/ap",
        "soc/espressif/esp32s31/drivers/aes",
        "hil/services/aes",
        "hil/probes/esp32s31-case-c-sender",
        "portable/crypto/contracts/engine",
        "portable/crypto/modes",
    ] {
        assert!(
            !external_crate_allowed(path, role(path).unwrap(), "aes"),
            "{path} -> aes"
        );
    }
    // P-256: the software curve engine, the probe that measures it and host
    // tools; the security core, a role, a driver and the operations' contract
    // take none of it.
    for path in [
        "portable/crypto/software/curve",
        "ip/espressif/ecc/model",
        "hil/probes/esp32s31-ecc-facts",
        "lab/fixture-helpers",
    ] {
        assert!(
            external_crate_allowed(path, role(path).unwrap(), "p256"),
            "{path} -> p256"
        );
    }
    for path in [
        "protocols/ieee80211/core/security/rsn",
        "protocols/ieee80211/core/roles/ap",
        "protocols/ieee80211/core/roles/sta",
        "protocols/ieee80211/wire",
        "soc/espressif/esp32s31/drivers/ecc",
        "ip/espressif/ecc/block",
        "hil/probes/esp32s31-timer-facts",
        "portable/crypto/contracts/engine",
        "portable/crypto/modes",
    ] {
        assert!(
            !external_crate_allowed(path, role(path).unwrap(), "p256"),
            "{path} -> p256"
        );
    }
    for (path, allowed) in [
        ("protocols/ieee80211/wire", false),
        ("protocols/ieee80211/core/security/cipher", false),
        ("protocols/ieee80211/core/upper-mac", false),
        ("soc/espressif/family/radio/ieee80211/policy", false),
        ("soc/espressif/family/registers/analog-i2c", false),
        ("soc/espressif/esp32s31/pac", false),
        ("soc/espressif/esp32s31/hal", false),
        ("protocols/ieee80211/runtime", true),
        ("protocols/ieee80211/contracts/lower-mac", true),
        ("protocols/network/testing/model", true),
        ("portable/time/embassy", true),
        ("hil/probes/esp32s31-peer-overdue", true),
        ("lab/fixture-helpers", true),
    ] {
        assert_eq!(
            external_crate_allowed(path, role(path).unwrap(), "embassy-futures"),
            allowed,
            "{path}"
        );
        assert!(
            !external_crate_allowed(path, role(path).unwrap(), "embassy-sync"),
            "{path}"
        );
    }
}

/// Token paths, including a grouped `use bt_hci::{controller::...}`.
/// Comments and strings do not count as uses of the async Controller API.
/// Where a token group stands: inside a `bt_hci::{…}` path, or elsewhere.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BtHci {
    Inside,
    Elsewhere,
}

fn bt_hci_controller(tokens: TokenStream, at: BtHci) -> bool {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    (at == BtHci::Inside
        && tokens.iter().any(|token| matches!(token, TokenTree::Ident(name) if name == "controller")))
        || tokens.iter().any(|token| {
            matches!(token, TokenTree::Group(group) if bt_hci_controller(group.stream(), BtHci::Elsewhere))
        })
        || tokens.windows(4).any(|path| match path {
            [TokenTree::Ident(name), TokenTree::Punct(first), TokenTree::Punct(second), next]
                if name == "bt_hci" && first.as_char() == ':' && second.as_char() == ':' => {
                match next {
                    TokenTree::Ident(name) => name == "controller",
                    TokenTree::Group(group) => bt_hci_controller(group.stream(), BtHci::Inside),
                    _ => false,
                }
            }
            _ => false,
        })
}

fn bt_hci_controller_sources(directory: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{}: {error}", directory.display()))?
            .path();
        if path.is_dir() {
            bt_hci_controller_sources(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let tokens = source
                .parse::<TokenStream>()
                .map_err(|error| format!("{} does not tokenize: {error}", path.display()))?;
            if bt_hci_controller(tokens, BtHci::Elsewhere) {
                found.push(path);
            }
        }
    }
    Ok(())
}

#[test]
fn protocols_never_use_the_bt_hci_async_controller() {
    let mut found = Vec::new();
    bt_hci_controller_sources(&root().join("protocols"), &mut found).expect("protocol sources");
    assert!(found.is_empty(), "async bt-hci Controller uses: {found:?}");
}

#[test]
fn bt_hci_controller_scan_checks_paths_and_grouped_imports_not_comments_or_strings() {
    for source in [
        "type Host = bt_hci::controller::ExternalController;",
        "use ::bt_hci /* comment */ :: controller::{Controller, ExternalController};",
        "use bt_hci::{cmd::Cmd, controller::{Controller as Host}};",
        "mod nested { use bt_hci::controller; }",
    ] {
        assert!(
            bt_hci_controller(source.parse().unwrap(), BtHci::Elsewhere),
            "{source}"
        );
    }
    for source in [
        "// bt_hci::controller::Controller\nuse bt_hci::cmd::Cmd;",
        "const DOC: &str = \"bt_hci::controller::Controller\";",
        "use bt_hci::{cmd::{Cmd, Opcode}, param::Status};",
        "mod controller {} use crate::controller::Command;",
    ] {
        assert!(
            !bt_hci_controller(source.parse().unwrap(), BtHci::Elsewhere),
            "{source}"
        );
    }
}

#[test]
fn the_name_rule_tells_libraries_from_programs_by_their_binary_targets() {
    let members = [
        member(
            "protocols/ieee80211/wire",
            "oer-protocols-ieee80211-wire",
            Built::Library,
            &[],
        ),
        member(
            "protocols/ieee80211/core/roles/sta",
            "oer-sta",
            Built::Library,
            &[],
        ),
        member(
            "hil/probes/esp32s31-boot-smoke",
            "oer-hil-probes-esp32s31-boot-smoke",
            Built::Executable,
            &[],
        ),
        member(
            "examples/example",
            "oer-apps-example",
            Built::Executable,
            &[],
        ),
        member(
            "build/image/build",
            "oer-build-image-build",
            Built::Library,
            &[],
        ),
        member("tools/fw", "oer-tools-fw", Built::Executable, &[]),
        member(
            "build/image/bundle",
            "oer-tool-image-bundle",
            Built::Library,
            &[],
        ),
        member("build/pins", "oer-pins", Built::Executable, &[]),
    ];
    assert_eq!(
        name_violations(&members),
        [
            "protocols/ieee80211/core/roles/sta: named oer-sta, expected oer-protocols-ieee80211-core-roles-sta",
            "examples/example: named oer-apps-example, expected oer-examples-example",
            "build/image/bundle: named oer-tool-image-bundle, expected oer-build-image-bundle",
            "build/pins: named oer-pins, expected oer-build-pins",
        ]
    );
}

#[test]
fn a_binary_target_is_found_by_auto_discovery_and_by_manifest_entries() {
    let fs = Memory::new();
    let package = |name: &str, files: &[&str], extra: &str| {
        let path = Path::new(TREE).join(name);
        for file in files {
            fs.put(&path.join(file), b"").expect("file");
        }
        let manifest: toml::Value =
            toml::from_str(&format!("[package]\nname = \"{name}\"\n{extra}")).expect("manifest");
        has_binary(&fs, &path, &manifest)
    };
    assert!(!package("lib", &["src/lib.rs"], ""));
    assert!(package("main", &["src/lib.rs", "src/main.rs"], ""));
    assert!(package("bin-dir", &["src/lib.rs", "src/bin/tool.rs"], ""));
    assert!(!package(
        "manual",
        &["src/main.rs", "src/bin/tool.rs"],
        "autobins = false"
    ));
    assert!(package(
        "listed",
        &["src/lib.rs"],
        "autobins = false\n[[bin]]\nname = \"x\"\npath = \"src/x.rs\""
    ));
}

/// An edge a structure rule forbids, from the dependent's path to the
/// dependency's path.
type Edge = (String, String);

/// The packages whose normal dependencies include a package that `forbids`
/// them, as path edges.
fn forbidden_edges(
    members: &[Member],
    forbids: impl Fn(&Member, &Member) -> bool,
) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    members
        .iter()
        .flat_map(|from| {
            from.dependencies
                .iter()
                .filter_map(|name| by_name.get(name.as_str()))
                .filter(|to| forbids(from, to))
                .map(|to| (from.path.clone(), to.path.clone()))
        })
        .collect()
}

/// An edge the tree still has against a rule, with what removes it. The
/// list of a rule only shrinks; `docs/repository-layout.md` states each entry.
type Deviation = (&'static str, &'static str, &'static str);

/// Compares the edges a rule finds with its known deviations: a new edge and
/// an entry whose edge is gone both fail.
fn deviation_differences(found: &BTreeSet<Edge>, known: &[Deviation]) -> Vec<String> {
    let known_edges = known
        .iter()
        .map(|(from, to, _)| ((*from).to_owned(), (*to).to_owned()))
        .collect::<BTreeSet<_>>();
    let new = found
        .difference(&known_edges)
        .map(|(from, to)| format!("new: {from} -> {to}"));
    let stale = known_edges
        .difference(found)
        .map(|(from, to)| format!("gone, drop the entry: {from} -> {to}"));
    new.chain(stale).collect()
}

/// The members with their build dependencies counted as edges too: a build
/// script that names a package carries its knowledge as well.
fn with_build_edges(members: Vec<Member>) -> Vec<Member> {
    members
        .into_iter()
        .map(|mut member| {
            let build = std::mem::take(&mut member.build_dependencies);
            member.dependencies.extend(build);
            member
        })
        .collect()
}

fn image_or_program(_: &Member, to: &Member) -> bool {
    image_path(&to.path) || (on_the_developers_machine(&to.path) && to.executable)
}

fn family_reaches_a_chip(from: &Member, to: &Member) -> bool {
    from.path.starts_with("soc/espressif/family/")
        && to.path.starts_with("soc/")
        && !to.path.starts_with("soc/espressif/family/")
}

fn portable_reaches_a_protocol_or_a_chip(from: &Member, to: &Member) -> bool {
    from.path.starts_with("portable/")
        && (to.path.starts_with("protocols/") || to.path.starts_with("soc/"))
}

/// A package that is no host tool depends on no host tool (role `Tool`,
/// `hil/scenarios/*` among them) through a normal dependency: so what a host
/// tool takes, test support and a dependency's `test-support` among it,
/// reaches no image and no library build of a product package.
fn product_reaches_a_tool(from: &Member, to: &Member) -> bool {
    role(&to.path) == Some(Role::Tool) && role(&from.path) != Some(Role::Tool)
}

/// Nothing depends on an image or on a host program (a package of a root of
/// the developer's machine with a binary target) through a normal dependency.
const NO_EDGE_ON_AN_IMAGE_OR_PROGRAM: &[Deviation] = &[];

/// `soc/espressif/family` depends on no chip, through a normal or a build
/// dependency: it is the family below them.
const FAMILY_BELOW_THE_CHIPS: &[Deviation] = &[];

/// `portable` depends on no protocol and no chip.
const PORTABLE_BELOW_THE_PROTOCOLS: &[Deviation] = &[];

#[test]
fn no_product_package_reaches_a_host_tool() {
    let found = forbidden_edges(&workspace_members(), product_reaches_a_tool);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_tool_rule_refuses_an_edge_from_a_product_and_takes_one_between_tools() {
    let member = |path: &str, dependencies: &[&str]| Member {
        path: path.to_owned(),
        name: path.to_owned(),
        executable: false,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: BTreeSet::new(),
    };
    let tool = "tools/vendor/run";
    let members = [
        member(tool, &["portable/machine/model", "analysis/elf"]),
        member("analysis/elf", &[]),
        member("hil/scenarios/aes", &["analysis/elf"]),
        member(
            "soc/espressif/esp32s31/hal",
            &["portable/machine/model", tool],
        ),
        member("portable/time/values", &["analysis/elf"]),
        member("portable/machine/model", &["analysis/elf"]),
        member("examples/example", &["hil/scenarios/aes"]),
    ];
    assert_eq!(
        forbidden_edges(&members, product_reaches_a_tool),
        BTreeSet::from(
            [
                ("soc/espressif/esp32s31/hal", tool),
                ("portable/time/values", "analysis/elf"),
                ("portable/machine/model", "analysis/elf"),
                ("examples/example", "hil/scenarios/aes"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// Whether the code of the package at `path` is a product's: it runs on the
/// chip or is part of an image's sources. `portable/` libraries are outside:
/// a tool may build on them.
fn compiled_for_a_product(path: &str) -> bool {
    (["soc/", "protocols/", "hil/", "examples/"]
        .iter()
        .any(|root| path.starts_with(root))
        && !on_the_developers_machine(path))
        || path == "oer"
        || path.starts_with("oer/")
}

/// The product packages a build recipe compiles for the host: for every
/// package, what its `[build-dependencies]` reach through normal
/// dependencies, as (the recipe's package, the product package reached).
fn recipes_compiling_a_product(members: &[Member]) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    let mut found = BTreeSet::new();
    for recipe in members {
        let mut seen = BTreeSet::new();
        let mut next = recipe
            .build_dependencies
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        while let Some(name) = next.pop() {
            if !seen.insert(name) {
                continue;
            }
            let Some(member) = by_name.get(name) else {
                continue;
            };
            if compiled_for_a_product(&member.path) {
                found.insert((recipe.path.clone(), member.path.clone()));
            }
            next.extend(member.dependencies.iter().map(String::as_str));
        }
    }
    found
}

/// A crate's code and its build recipe are two things: no recipe compiles
/// the code of a crate of `soc/`, `protocols/`, `oer/`, `hil/` or
/// `examples/` for the host (CLAUDE.md, "Where code goes").
#[test]
fn no_build_recipe_compiles_a_product_crate() {
    let found = recipes_compiling_a_product(&workspace_members());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_recipe_rule_follows_a_tool_to_a_product_and_spares_portable() {
    let member = |path: &str, dependencies: &[&str], build: &[&str]| Member {
        path: path.to_owned(),
        name: path.to_owned(),
        executable: false,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: build.iter().map(|name| (*name).to_owned()).collect(),
    };
    let members = [
        // A recipe on a tool alone, whose closure is tools and portable/.
        member(
            "soc/espressif/esp32s31/platform/layout",
            &["soc/espressif/family/contracts/layout"],
            &["build/chip/render"],
        ),
        member("build/chip/render", &["build/chip/facts"], &[]),
        member("build/chip/facts", &["portable/machine/isa"], &[]),
        member("portable/machine/isa", &[], &[]),
        // A tool that reaches a product's code: every recipe on it does.
        member(
            "build/link/script",
            &["soc/espressif/family/contracts/layout"],
            &[],
        ),
        member(
            "soc/espressif/family/contracts/layout",
            &["portable/memory/placement"],
            &[],
        ),
        member("portable/memory/placement", &[], &[]),
        member("hil/probes/rx-ring", &[], &["build/link/script"]),
        // A recipe on a product crate directly, and on the entry.
        member(
            "soc/espressif/esp32s31/hal",
            &[],
            &["soc/espressif/esp32s31/platform/layout"],
        ),
        member("examples/blink", &[], &["oer"]),
        member("oer", &["portable/memory/placement"], &[]),
        // A tool's own recipe is a recipe too.
        member("build/image/build", &[], &["hil/probes/rx-ring"]),
    ];
    assert_eq!(
        recipes_compiling_a_product(&members),
        BTreeSet::from(
            [
                (
                    "hil/probes/rx-ring",
                    "soc/espressif/family/contracts/layout"
                ),
                (
                    "soc/espressif/esp32s31/hal",
                    "soc/espressif/esp32s31/platform/layout"
                ),
                (
                    "soc/espressif/esp32s31/hal",
                    "soc/espressif/family/contracts/layout"
                ),
                ("examples/blink", "oer"),
                ("build/image/build", "hil/probes/rx-ring"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// Whether `path` lies in a root of the developer's machine alone, or in the
/// host's half of the checks on hardware.
fn on_the_developers_machine(path: &str) -> bool {
    [
        "os/",
        "tools/",
        "build/",
        "analysis/",
        "board/",
        "lab/",
        "hil/host/",
    ]
    .iter()
    .any(|root| path.starts_with(root))
}

/// Whether a package under `analysis/` may depend on the workspace package at
/// `path`: the analyzer and `portable/`.
fn analysis_may_take(path: &str) -> bool {
    path.starts_with("analysis/") || path.starts_with("portable/")
}

/// The edges, normal, build and dev, by which a package under `root` takes a
/// workspace package `may_take` refuses it.
fn root_breaches(
    root: &str,
    may_take: fn(&str) -> bool,
    packages: &BTreeMap<String, toml::Value>,
    workspace: &toml::Value,
    paths: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    packages
        .iter()
        .filter(|(path, _)| path.starts_with(root))
        .flat_map(|(from, manifest)| {
            ["dependencies", "build-dependencies", "dev-dependencies"]
                .into_iter()
                .flat_map(move |table| {
                    disallowed_workspace_dependencies(
                        &scoped_dependencies(manifest, workspace, table),
                        paths,
                        |_, path| may_take(path),
                    )
                    .into_iter()
                    .map(move |breach| format!("{from} [{table}]: {breach}"))
                })
        })
        .collect()
}

/// The analyzer names no vendor, no chip and nothing of this repository but
/// `portable/`: a package under `analysis/` depends only on the two, with no
/// exception.
#[test]
fn the_analyzer_takes_only_the_analyzer_and_portable() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let packages = packages(&root);
    let found = root_breaches(
        "analysis/",
        analysis_may_take,
        &packages,
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_analyzer_rule_refuses_every_edge_but_its_own() {
    let paths: BTreeMap<String, String> = [
        ("oer-analysis-elf", "analysis/elf"),
        ("oer-portable-time-values", "portable/time/values"),
        ("oer-os-files", "os/files"),
        ("oer-tools-test-layers", "tools/test/layers"),
        (
            "oer-soc-espressif-esp32s31-hal",
            "soc/espressif/esp32s31/hal",
        ),
        ("oer-build-chip-facts", "build/chip/facts"),
        ("oer-build-pins-artifacts", "build/pins/artifacts"),
        ("oer-tools-vendor-run", "tools/vendor/run"),
        ("oer-build-chip-profile", "build/chip/profile"),
    ]
    .into_iter()
    .map(|(name, path)| (name.to_owned(), path.to_owned()))
    .collect();
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let manifest = |table: &str, names: &[&str]| -> toml::Value {
        let entries: String = names
            .iter()
            .map(|name| format!("{name} = {{ path = \"x\" }}\n"))
            .collect();
        toml::from_str(&format!("[{table}]\n{entries}")).expect("manifest")
    };
    let of = |path: &str, manifest: toml::Value| {
        root_breaches(
            "analysis/",
            analysis_may_take,
            &BTreeMap::from([(path.to_owned(), manifest)]),
            &workspace,
            &paths,
        )
    };
    let own = ["oer-analysis-elf", "oer-portable-time-values", "clap"];
    for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
        assert!(of("analysis/riscv-execute", manifest(table, &own)).is_empty());
        for refused in [
            "oer-soc-espressif-esp32s31-hal",
            "oer-build-chip-facts",
            "oer-build-pins-artifacts",
            "oer-tools-vendor-run",
            "oer-build-chip-profile",
            "oer-tools-test-layers",
            "oer-os-files",
        ] {
            assert_eq!(
                of("analysis/riscv-execute", manifest(table, &[refused])).len(),
                1,
                "{table} {refused}"
            );
        }
        // The command line is judged as every other package.
        assert_eq!(
            of(
                "analysis/cli",
                manifest(table, &["oer-build-pins-artifacts", "oer-build-chip-facts"])
            )
            .len(),
            2,
            "{table}"
        );
    }
    // A package outside `analysis` is not judged.
    assert!(
        of(
            "tools/vendor/run",
            manifest("dependencies", &["oer-soc-espressif-esp32s31-hal"])
        )
        .is_empty()
    );
}

/// The computer's system is under all host code but the analyzer's: a package of `os/` knows
/// nothing of the repository but `portable/` and `os/`, by any edge.
#[test]
fn the_computers_system_takes_portable_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "os/",
        |path| path.starts_with("os/") || path.starts_with("portable/"),
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
}

/// The roots in the order of what their code knows: the chip's, from nothing
/// outside to an application, then the computer's, from its system to
/// several roots at once; `hil/` holds both sides of a check.
const ROOTS: [&str; 13] = [
    "portable",
    "ip",
    "protocols",
    "soc",
    "oer",
    "examples",
    "os",
    "analysis",
    "build",
    "board",
    "lab",
    "hil",
    "tools",
];

/// The place of the root of `path` in [`ROOTS`].
fn root_place(path: &str) -> Option<usize> {
    let root = path.split('/').next()?;
    ROOTS.iter().position(|known| *known == root)
}

/// Whether the code of `from` uses code that knows more than it does: a
/// package of a later root. A recipe is a relation of its own.
fn uses_a_later_root(from: &Member, to: &Member) -> bool {
    root_place(&from.path) < root_place(&to.path)
}

/// What knows less is used by what knows more, never the reverse: a package
/// uses its own root and those before it (CLAUDE.md, "Where code goes").
#[test]
fn a_package_uses_its_own_root_and_those_before_it() {
    let members = workspace_members();
    let unknown = members
        .iter()
        .map(|member| &member.path)
        .filter(|path| root_place(path).is_none())
        .collect::<Vec<_>>();
    assert!(unknown.is_empty(), "packages of no root: {unknown:?}");
    let found = forbidden_edges(&members, uses_a_later_root);
    assert!(found.is_empty(), "{found:?}");
    let edges = [
        member("portable/a", "a", Built::Library, &["b"]),
        member("soc/b", "b", Built::Library, &["a", "c"]),
        member("os/c", "c", Built::Library, &["a"]),
        member("tools/d", "d", Built::Library, &["a", "b", "c", "e"]),
        member("lab/e", "e", Built::Library, &["d"]),
    ];
    assert_eq!(
        forbidden_edges(&edges, uses_a_later_root),
        BTreeSet::from(
            [
                ("portable/a", "soc/b"),
                ("soc/b", "os/c"),
                ("lab/e", "tools/d")
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// What runs a package's compile-fail cases: it knows no package, and its users
/// are tests alone.
const UI_CASES: &str = "tools/test/ui-cases";

/// A test joins what it tests, so it lies with the one that knows more: tests
/// keep the order of the roots too, but for the runner of compile-fail cases.
#[test]
fn a_package_s_tests_keep_the_order_of_the_roots() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let (packages, paths) = (packages(&root), workspace_package_paths());
    let found = packages
        .iter()
        .flat_map(|(from, manifest)| {
            let tests = scoped_dependencies(manifest, &workspace["workspace"], "dev-dependencies");
            disallowed_workspace_dependencies(&tests, &paths, |_, to| {
                to == UI_CASES || root_place(to) <= root_place(from)
            })
            .into_iter()
            .map(move |breach| format!("{from} [dev-dependencies]: {breach}"))
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(found, BTreeSet::new());
}

/// The image's maker names a chip's bootstrap by the chip's id alone, so only
/// the tree says whether there is such a package.
#[test]
fn a_chip_s_bootstrap_is_the_package_the_image_s_maker_names() {
    let paths = workspace_package_paths();
    let staged = oer_build_chip_profile::Profile::all(&Host, &root())
        .expect("the chips' profiles")
        .into_iter()
        .filter(|profile| profile.facts.staged.is_some())
        .map(|profile| (profile.facts.id.clone(), profile.bootstrap_package()))
        .collect::<Vec<_>>();
    assert!(!staged.is_empty());
    for (chip, package) in staged {
        assert_eq!(
            paths.get(&package),
            Some(&format!("soc/espressif/{chip}/bootstrap")),
            "{package}"
        );
    }
}

/// The folders at `depth` that use one another in a circle: each with the
/// others it reaches and is reached from. A package less deep is its own
/// folder.
fn folder_circles(members: &[Member], depth: usize) -> BTreeSet<BTreeSet<String>> {
    let folder = |path: &str| path.split('/').take(depth).collect::<Vec<_>>().join("/");
    let mut uses = BTreeMap::<String, BTreeSet<String>>::new();
    for (from, to) in forbidden_edges(members, |_, _| true) {
        let (from, to) = (folder(&from), folder(&to));
        if from != to {
            uses.entry(from).or_default().insert(to);
        }
    }
    let reached = uses
        .keys()
        .map(|start| {
            let mut seen = BTreeSet::new();
            let mut next = vec![start];
            while let Some(from) = next.pop() {
                for to in uses.get(from).into_iter().flatten() {
                    if seen.insert(to.clone()) {
                        next.push(to);
                    }
                }
            }
            (start.clone(), seen)
        })
        .collect::<BTreeMap<_, _>>();
    reached
        .iter()
        .filter(|(folder, reaches)| reaches.contains(*folder))
        .map(|(folder, reaches)| {
            reaches
                .iter()
                .filter(|to| reached.get(*to).is_some_and(|back| back.contains(folder)))
                .cloned()
                .collect()
        })
        .collect()
}

/// The words for an interface that is no `contracts/`.
const OTHER_WORDS_FOR_A_CONTRACT: [&str; 6] =
    ["port", "ports", "interface", "interfaces", "api", "traits"];

/// An interface that two sides agree on, so that neither knows the other, is
/// a package under `contracts/` and is called by no other word.
#[test]
fn an_interface_is_a_contract_by_name() {
    let other = |path: &str| {
        path.split('/')
            .any(|part| OTHER_WORDS_FOR_A_CONTRACT.contains(&part))
    };
    let found = workspace_package_paths()
        .into_values()
        .filter(|path| other(path))
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{found:?}");
    assert!(other("protocols/example/port") && other("ip/v/interfaces/example"));
    // The hardware's own name is no word for an interface.
    assert!(!other("portable/bus/contracts/command-port"));
}

/// Cargo refuses a circle of packages and sees none of folders: no two
/// folders of one level use each other in a circle, at any level.
#[test]
fn no_folders_of_one_level_use_one_another_in_a_circle() {
    let members = workspace_members();
    let deepest = members
        .iter()
        .map(|member| member.path.split('/').count())
        .max()
        .unwrap_or_default();
    for depth in 1..=deepest {
        let circles = folder_circles(&members, depth);
        assert!(circles.is_empty(), "at level {depth}: {circles:?}");
    }
    // Four packages without a circle, two of whose folders have one.
    let members = [
        member("a/x", "ax", Built::Library, &["by"]),
        member("a/z", "az", Built::Library, &[]),
        member("b/y", "by", Built::Library, &["az"]),
        member("c", "c", Built::Library, &["ax", "by"]),
    ];
    assert_eq!(
        folder_circles(&members, 1),
        BTreeSet::from([BTreeSet::from(["a".to_owned(), "b".to_owned()])])
    );
    assert!(folder_circles(&members, 2).is_empty());
}

/// Whether a package under `board/` may depend on the workspace package at
/// `path`: anything of the host's but the laboratory.
fn board_may_take(path: &str) -> bool {
    path.starts_with("portable/")
        || (on_the_developers_machine(path)
            && !path.starts_with("lab/")
            && !path.starts_with("hil/host/"))
}

/// Who has a board and no laboratory needs nothing of `lab/`: no package
/// of `board/` takes it, by any edge.
#[test]
fn a_board_needs_no_laboratory() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "board/",
        board_may_take,
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
    assert!(board_may_take("build/image/bundle") && board_may_take("board/identity"));
    for refused in [
        "lab/model",
        "hil/host/link",
        "soc/espressif/esp32s31/hal",
        "oer",
    ] {
        assert!(!board_may_take(refused), "{refused}");
    }
}

/// Whether a package under `build/` may depend on the workspace package at
/// `path`: what an image is made with stands on the analyzer, the computer's
/// system and `portable/`; its tests also on the compile-fail cases' runner.
fn build_may_take(path: &str) -> bool {
    ["build/", "analysis/", "portable/", "os/"]
        .iter()
        .any(|root| path.starts_with(root))
        || path == "tools/test/ui-cases"
}

/// The edges from `build/` into a chip's code: a test that holds what the tool
/// renders against what the chip's code has.
const BUILD_ON_A_CHIP: [&str; 2] = [
    "build/chip/profile [dev-dependencies]: oer-soc-espressif-esp32s31-platform-layout (soc/espressif/esp32s31/platform/layout)",
    "build/chip/profile [dev-dependencies]: oer-soc-espressif-family-contracts-layout (soc/espressif/family/contracts/layout)",
];

/// How an image comes of facts and code needs no board, no laboratory and no
/// comparison with a vendor.
#[test]
fn what_an_image_is_made_with_stands_below_every_program() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "build/",
        build_may_take,
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert_eq!(found, BUILD_ON_A_CHIP.map(str::to_owned).into());
    for refused in [
        "board/device",
        "lab/model",
        "hil/host/link",
        "tools/fw",
        "tools/vendor/run",
        "soc/espressif/esp32s31/hal",
    ] {
        assert!(!build_may_take(refused), "{refused}");
    }
}

/// The group of `portable/` that holds the package at `path`.
fn portable_group(path: &str) -> Option<&str> {
    path.strip_prefix("portable/")?.split('/').next()
}

/// Whether a package of `portable/` at `from` may stand on the one at `to`:
/// on what data is said in, and on its own group; the registers' model, whose
/// devices take time, on the time's too.
fn group_may_take(from: &str, to: &str) -> bool {
    let group = portable_group(to);
    group.is_none()
        || group == Some("values")
        || group == portable_group(from)
        || (from == "portable/machine/model" && group == Some("time"))
}

/// Each group of `portable/` stands on `values/` and on itself, but for the
/// registers' model.
#[test]
fn a_group_of_portable_stands_on_values_and_itself() {
    let found = forbidden_edges(&with_build_edges(workspace_members()), |from, to| {
        from.path.starts_with("portable/") && !group_may_take(&from.path, &to.path)
    });
    assert!(found.is_empty(), "{found:?}");
    for (from, to, may) in [
        (
            "portable/bus/byte-registers",
            "portable/values/bounded",
            true,
        ),
        (
            "portable/time/contracts/clock",
            "portable/time/values",
            true,
        ),
        ("portable/memory/hand-over", "portable/memory/waker", true),
        ("portable/machine/model", "portable/time/model", true),
        ("portable/machine/mmio", "portable/time/values", false),
        ("portable/values/bounded", "portable/time/values", false),
        ("portable/records/trace", "portable/machine/mmio", false),
        ("portable/crypto/modes", "portable/memory/hand-over", false),
    ] {
        assert_eq!(group_may_take(from, to), may, "{from} -> {to}");
    }
}

#[test]
fn a_library_of_portable_lies_in_a_group() {
    let outside = packages(&root())
        .into_keys()
        .filter(|path| portable_group(path).is_some_and(|group| !PORTABLE_GROUPS.contains(&group)))
        .collect::<Vec<_>>();
    assert!(outside.is_empty(), "{outside:?}");
}

/// What a recipe may not reach: what fetches from a network, reads a vendor's
/// file or starts a program.
fn no_recipe_reaches(path: &str) -> bool {
    path.starts_with("build/pins/") || path == "build/image/esp-idf" || path == "os/process"
}

/// The recipes of `members` against their rule: a recipe of a package that is
/// no host code names packages of `build/` alone, and none reaches what
/// [`no_recipe_reaches`] names.
fn recipe_breaches(members: &[Member]) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    let mut found = BTreeSet::new();
    for recipe in members
        .iter()
        .filter(|member| !on_the_developers_machine(&member.path))
    {
        let mut next = recipe
            .build_dependencies
            .iter()
            .filter_map(|name| by_name.get(name.as_str()))
            .collect::<Vec<_>>();
        for named in &next {
            if !named.path.starts_with("build/") {
                found.insert((recipe.path.clone(), named.path.clone()));
            }
        }
        let mut seen = BTreeSet::new();
        while let Some(member) = next.pop() {
            if !seen.insert(member.path.as_str()) {
                continue;
            }
            if no_recipe_reaches(&member.path) {
                found.insert((recipe.path.clone(), member.path.clone()));
            }
            next.extend(
                member
                    .dependencies
                    .iter()
                    .filter_map(|name| by_name.get(name.as_str())),
            );
        }
    }
    found
}

#[test]
fn a_recipe_names_what_an_image_is_made_with_and_opens_nothing_outside() {
    let found = recipe_breaches(&workspace_members());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_recipe_rule_refuses_another_root_and_a_pin_behind_a_render() {
    let with = |path: &str, dependencies: &[&str], build: &[&str]| Member {
        build_dependencies: build.iter().map(|name| (*name).to_owned()).collect(),
        ..member(path, path, Built::Library, dependencies)
    };
    let members = [
        with("soc/a", &[], &["build/chip/render"]),
        with("soc/b", &[], &["tools/vendor/run", "cc"]),
        with("ip/c", &[], &["build/registers/shape"]),
        with("tools/fw", &[], &["tools/vendor/run"]),
        with("build/chip/render", &["build/chip/facts"], &[]),
        with("build/chip/facts", &["os/files"], &[]),
        with("build/registers/shape", &["build/registers/model"], &[]),
        with("build/registers/model", &["build/pins/artifacts"], &[]),
        with("build/pins/artifacts", &["os/process"], &[]),
        with("os/process", &[], &[]),
        with("os/files", &[], &[]),
        with("tools/vendor/run", &[], &[]),
    ];
    assert_eq!(
        recipe_breaches(&members),
        BTreeSet::from(
            [
                ("soc/b", "tools/vendor/run"),
                ("ip/c", "build/pins/artifacts"),
                ("ip/c", "os/process"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

#[test]
fn no_normal_edge_reaches_an_image_or_a_program() {
    let found = forbidden_edges(&workspace_members(), image_or_program);
    let differences = deviation_differences(&found, NO_EDGE_ON_AN_IMAGE_OR_PROGRAM);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_espressif_family_depends_on_no_chip() {
    let found = forbidden_edges(
        &with_build_edges(workspace_members()),
        family_reaches_a_chip,
    );
    let differences = deviation_differences(&found, FAMILY_BELOW_THE_CHIPS);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn portable_depends_on_no_protocol_and_no_chip() {
    let found = forbidden_edges(&workspace_members(), portable_reaches_a_protocol_or_a_chip);
    let differences = deviation_differences(&found, PORTABLE_BELOW_THE_PROTOCOLS);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_edge_rules_see_optional_target_and_aliased_dependencies_and_judge_by_path() {
    let manifest = |dependencies: &str| -> BTreeSet<String> {
        let manifest: toml::Value = toml::from_str(dependencies).expect("manifest");
        let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
        normal_dependencies(&manifest, &workspace)
    };
    let members = [
        member(
            "soc/espressif/family/radio/ieee80211/receive-list",
            "oer-soc-espressif-family-radio-ieee80211-receive-list",
            Built::Library,
            &[],
        ),
        Member {
            dependencies: manifest(
                r#"
[dependencies]
hal = { package = "oer-soc-espressif-esp32s31-hal", version = "1", optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
app = { package = "oer-hil-probes-esp32s31-peer-overdue", version = "1" }
[dev-dependencies]
tool = { package = "oer-tool-pins", version = "1" }
"#,
            ),
            ..member(
                "soc/espressif/family/platform/executor",
                "oer-soc-espressif-family-platform-executor",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/esp32s31/hal",
            "oer-soc-espressif-esp32s31-hal",
            Built::Library,
            &[],
        ),
        member(
            "hil/probes/esp32s31-peer-overdue",
            "oer-hil-probes-esp32s31-peer-overdue",
            Built::Executable,
            &[],
        ),
        member("build/pins", "oer-tool-pins", Built::Executable, &[]),
        member(
            "build/image/build",
            "oer-build-image-build",
            Built::Library,
            &[],
        ),
        member(
            "build/image/checks",
            "oer-build-image-checks",
            Built::Library,
            &["oer-tool-pins", "oer-build-image-build"],
        ),
        member(
            "portable/time/values",
            "oer-portable-time-values",
            Built::Library,
            &[
                "oer-protocols-ieee80211-wire",
                "oer-soc-espressif-esp32s31-hal",
            ],
        ),
        member(
            "protocols/ieee80211/wire",
            "oer-protocols-ieee80211-wire",
            Built::Library,
            &[],
        ),
    ];
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(
        forbidden_edges(&members, image_or_program),
        BTreeSet::from([
            edge(
                "soc/espressif/family/platform/executor",
                "hil/probes/esp32s31-peer-overdue"
            ),
            edge("build/image/checks", "build/pins"),
        ])
    );
    assert_eq!(
        forbidden_edges(&members, family_reaches_a_chip),
        BTreeSet::from([edge(
            "soc/espressif/family/platform/executor",
            "soc/espressif/esp32s31/hal"
        )])
    );
    assert_eq!(
        forbidden_edges(&members, portable_reaches_a_protocol_or_a_chip),
        BTreeSet::from([
            edge("portable/time/values", "protocols/ieee80211/wire"),
            edge("portable/time/values", "soc/espressif/esp32s31/hal"),
        ])
    );
}

#[test]
fn the_family_rule_sees_build_dependencies_and_ignores_dev_dependencies() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
port = { package = "oer-soc-espressif-family-contracts-platform", version = "1" }
[build-dependencies]
facts = { package = "oer-build-chip-facts", version = "1" }
[target.'cfg(unix)'.build-dependencies]
layout = { package = "oer-soc-espressif-esp32s31-platform-layout", version = "1", optional = true }
[dev-dependencies]
hal = { package = "oer-soc-espressif-esp32s31-hal", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let members = vec![
        Member {
            dependencies: normal_dependencies(&manifest, &workspace),
            build_dependencies: scoped_dependencies(&manifest, &workspace, "build-dependencies"),
            ..member(
                "soc/espressif/family/platform/runtime",
                "oer-soc-espressif-family-platform-runtime",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/family/contracts/platform",
            "oer-soc-espressif-family-contracts-platform",
            Built::Library,
            &[],
        ),
        member(
            "build/chip/facts",
            "oer-build-chip-facts",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/platform/layout",
            "oer-soc-espressif-esp32s31-platform-layout",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/hal",
            "oer-soc-espressif-esp32s31-hal",
            Built::Library,
            &[],
        ),
    ];
    assert!(forbidden_edges(&members, family_reaches_a_chip).is_empty());
    assert_eq!(
        forbidden_edges(&with_build_edges(members), family_reaches_a_chip),
        BTreeSet::from([(
            "soc/espressif/family/platform/runtime".to_owned(),
            "soc/espressif/esp32s31/platform/layout".to_owned()
        )])
    );
}

#[test]
fn a_deviation_list_fails_on_a_new_edge_and_on_an_edge_that_is_gone() {
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    let known: &[Deviation] = &[("a", "b", "a decision"), ("c", "d", "a decision")];
    assert!(
        deviation_differences(&BTreeSet::from([edge("a", "b"), edge("c", "d")]), known).is_empty()
    );
    assert_eq!(
        deviation_differences(&BTreeSet::from([edge("a", "b"), edge("e", "f")]), known),
        ["new: e -> f", "gone, drop the entry: c -> d"]
    );
}

/// A chip or HIL package's direct normal dependency that its role does not
/// allow ([`role_allows`]). A package without a role fails
/// `every_package_has_the_role_its_path_says` instead.
fn outside_its_role(from: &Member, to: &Member) -> bool {
    match (role(&from.path), role(&to.path)) {
        (Some(from_role), Some(to_role)) => !role_allows(from_role, to_role, &to.path),
        _ => false,
    }
}

/// Direct normal edges against [`role_allows`], with what removes each.
const OUTSIDE_THE_ROLES: &[Deviation] = &[];

#[test]
fn every_chip_and_hil_package_depends_only_on_what_its_role_allows() {
    let found = forbidden_edges(&workspace_members(), outside_its_role);
    let differences = deviation_differences(&found, OUTSIDE_THE_ROLES);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The feature through which a package gives its tests' support to the
/// tests of the packages above it.
const TEST_SUPPORT: &str = "test-support";

/// A manifest's normal and build dependency entries, target-specific ones
/// included: `(alias, package, entry)`, an inherited entry read from the
/// workspace with the member's own keys over it.
fn dependency_entries(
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
fn feature_names_dependency(entry: &str, alias: &str) -> bool {
    entry == alias
        || entry.strip_prefix("dep:") == Some(alias)
        || entry
            .split_once('/')
            .is_some_and(|(name, _)| name.strip_suffix('?').unwrap_or(name) == alias)
}

/// Whether the feature value `entry` enables a dependency's `test-support`.
fn feature_enables_test_support(entry: &str) -> bool {
    entry
        .split_once('/')
        .is_some_and(|(_, feature)| feature == TEST_SUPPORT)
}

/// What the package at `path` breaks of the test-support rules:
/// - only the HAL has a normal edge to a [`Role::TestSupport`] package; the
///   edge is optional, and only the HAL's own `test-support` feature names
///   it, as `dep:`;
/// - outside the host tools and the test-support packages, a dependency's
///   `test-support` is enabled only by a dev-dependency or by the package's
///   own `test-support` feature, and `default` does not contain it, so no
///   image or library build of a product package reaches test support. A
///   host tool (`build/registers/model-rendered`'s build-dependency is the
///   one today) and a test-support package (`portable/machine/model` takes
///   `portable/machine/mmio`'s) are built for the host alone.
fn test_support_breaches(
    path: &str,
    manifest: &toml::Value,
    workspace: &toml::Value,
    role_of_package: impl Fn(&str) -> Option<Role>,
) -> Vec<String> {
    let features = manifest
        .get("features")
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    let feature_entries = |name: &str| -> Vec<String> {
        features
            .get(name)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let mut breaches = Vec::new();
    let entries = dependency_entries(manifest, workspace);
    for (alias, package, entry) in &entries {
        // A host tool reaches no image: it takes test support as a normal
        // dependency (`tools/vendor/run` runs the HAL's models).
        if !matches!(
            role_of_package(package),
            Some(Role::TestSupport | Role::ChipModels | Role::BlockModel | Role::UnitModel)
        ) || matches!(
            role(path),
            Some(
                Role::Tool
                    | Role::TestSupport
                    | Role::ChipModels
                    | Role::BlockModel
                    | Role::UnitModel
            )
        ) {
            continue;
        }
        if role(path) != Some(Role::Hal) {
            breaches.push(format!("{path}: only the HAL takes {alias}"));
        }
        if entry.get("optional").and_then(toml::Value::as_bool) != Some(true) {
            breaches.push(format!("{path}: {alias} is not optional"));
        }
        for (name, _) in &features {
            let names = feature_entries(name)
                .iter()
                .any(|value| feature_names_dependency(value, alias));
            if names && name != TEST_SUPPORT {
                breaches.push(format!("{path}: feature {name} names {alias}"));
            }
        }
        if !feature_entries(TEST_SUPPORT).contains(&format!("dep:{alias}")) {
            breaches.push(format!("{path}: {TEST_SUPPORT} does not name dep:{alias}"));
        }
    }
    if matches!(
        role(path),
        Some(
            Role::Tool | Role::TestSupport | Role::ChipModels | Role::BlockModel | Role::UnitModel
        )
    ) {
        return breaches;
    }
    for (alias, _, entry) in &entries {
        let enables = entry
            .get("features")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .any(|feature| feature.as_str() == Some(TEST_SUPPORT));
        if enables {
            breaches.push(format!("{path}: {alias} is taken with {TEST_SUPPORT}"));
        }
    }
    for (name, _) in &features {
        let values = feature_entries(name);
        if name != TEST_SUPPORT {
            for value in values
                .iter()
                .filter(|value| feature_enables_test_support(value))
            {
                breaches.push(format!("{path}: feature {name} enables {value}"));
            }
        }
        if name == "default" && values.iter().any(|value| value == TEST_SUPPORT) {
            breaches.push(format!("{path}: default contains {TEST_SUPPORT}"));
        }
    }
    breaches
}

/// The packages of the workspace by name, each with its role.
fn role_by_package(root: &Path) -> BTreeMap<String, Role> {
    packages(root)
        .into_iter()
        .filter_map(|(path, manifest)| {
            let name = manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)?
                .to_owned();
            Some((name, role(&path)?))
        })
        .collect()
}

#[test]
fn test_support_is_reached_only_by_tests() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"))
        .get("workspace")
        .cloned()
        .unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
    let roles = role_by_package(&root);
    let breaches: Vec<String> = packages(&root)
        .iter()
        .flat_map(|(path, manifest)| {
            test_support_breaches(path, manifest, &workspace, |name| roles.get(name).copied())
        })
        .collect();
    assert!(breaches.is_empty(), "{}", breaches.join("\n"));
}

#[test]
fn only_the_hal_takes_test_support() {
    let journal = "portable/machine/model";
    assert_eq!(role(journal), Some(Role::TestSupport));
    assert!(role_allows(Role::Hal, Role::TestSupport, journal));
    for from in [
        Role::Facts,
        Role::Pac,
        Role::HardwareDriver,
        Role::ChipAdapter,
        Role::CoreSidePolicy,
        Role::PlatformContract,
        Role::Platform,
        Role::Composition,
        Role::Sdk,
        Role::ObservationContract,
        Role::HilProtocol,
        Role::HilAgent,
        Role::HilBinding,
        Role::HilSdkAgent,
        Role::HilImage,
        Role::Bridge,
        Role::TestSupport,
    ] {
        assert!(!role_allows(from, Role::TestSupport, journal), "{from:?}");
    }
    assert!(role_allows(
        Role::TestSupport,
        Role::HardwareAccess,
        "portable/machine/mmio"
    ));
    assert!(!role_allows(
        Role::TestSupport,
        Role::Hal,
        "soc/espressif/esp32s31/hal"
    ));
}

#[test]
fn a_test_support_edge_or_feature_outside_tests_is_refused() {
    let workspace = toml::Value::Table(toml::Table::new());
    let role_of = |name: &str| (name == "support").then_some(Role::TestSupport);
    let hal = "soc/espressif/esp32s31/hal";
    let breaches = |path: &str, source: &str| {
        let manifest: toml::Value = toml::from_str(source).expect("manifest");
        test_support_breaches(path, &manifest, &workspace, role_of)
    };
    let kept = r#"
[features]
test-support = ["dep:support", "below/test-support"]
[dependencies]
support = { path = "s", optional = true }
below = { path = "b" }
[dev-dependencies]
below = { path = "b", features = ["test-support"] }
"#;
    assert!(breaches(hal, kept).is_empty());
    assert_eq!(
        breaches("soc/espressif/esp32s31/drivers/radio/phy", kept),
        ["soc/espressif/esp32s31/drivers/radio/phy: only the HAL takes support"]
    );
    // A host tool takes test support as a normal dependency, with a
    // dependency's test-support; a package that is not one may not.
    let tool = r#"
[dependencies]
support = { path = "s" }
below = { path = "b", features = ["test-support"] }
"#;
    assert!(breaches("tools/vendor/run", tool).is_empty());
    assert_eq!(
        breaches("soc/espressif/esp32s31/drivers/radio/phy", tool),
        [
            "soc/espressif/esp32s31/drivers/radio/phy: only the HAL takes support",
            "soc/espressif/esp32s31/drivers/radio/phy: support is not optional",
            "soc/espressif/esp32s31/drivers/radio/phy: test-support does not name dep:support",
            "soc/espressif/esp32s31/drivers/radio/phy: below is taken with test-support",
        ]
    );
    assert_eq!(
        breaches(
            hal,
            r#"
[features]
test-support = []
[dependencies]
support = { path = "s" }
"#
        ),
        [
            "soc/espressif/esp32s31/hal: support is not optional",
            "soc/espressif/esp32s31/hal: test-support does not name dep:support"
        ]
    );
    assert_eq!(
        breaches(
            hal,
            r#"
[features]
test-support = ["dep:support"]
journal = ["support?/record"]
[dependencies]
support = { path = "s", optional = true }
"#
        ),
        ["soc/espressif/esp32s31/hal: feature journal names support"]
    );
    assert_eq!(
        breaches(
            hal,
            r#"
[target.'cfg(not(target_os = "none"))'.dependencies]
below = { path = "b", features = ["test-support"] }
"#
        ),
        ["soc/espressif/esp32s31/hal: below is taken with test-support"]
    );
    assert_eq!(
        breaches(
            hal,
            r#"
[features]
default = ["test-support"]
host = ["below/test-support"]
test-support = []
[dependencies]
below = { path = "b" }
"#
        ),
        [
            "soc/espressif/esp32s31/hal: default contains test-support",
            "soc/espressif/esp32s31/hal: feature host enables below/test-support"
        ]
    );
    let inherited = toml::Value::Table(
        toml::from_str(r#"dependencies = { below = { path = "b", features = ["test-support"] } }"#)
            .expect("workspace"),
    );
    let manifest: toml::Value =
        toml::from_str("[build-dependencies]\nbelow = { workspace = true }").expect("manifest");
    assert_eq!(
        test_support_breaches(hal, &manifest, &inherited, role_of),
        ["soc/espressif/esp32s31/hal: below is taken with test-support"]
    );
    // A host tool and a test-support package take a dependency's
    // test-support; a product package with the same entry does not.
    let takes = r#"
[dependencies]
below = { path = "b", features = ["test-support"] }
"#;
    assert!(
        breaches(
            "build/image/x",
            r#"
[build-dependencies]
below = { path = "b", features = ["test-support"] }
"#
        )
        .is_empty()
    );
    assert!(breaches("portable/machine/model", takes).is_empty());
    assert_eq!(
        breaches(hal, takes),
        ["soc/espressif/esp32s31/hal: below is taken with test-support"]
    );
    assert_eq!(
        breaches("portable/machine/mmio", takes),
        ["portable/machine/mmio: below is taken with test-support"]
    );
}

/// A role's allowed and forbidden direct dependencies: `(dependency role,
/// dependency path, allowed)`.
type RoleCases = &'static [(Role, &'static str, bool)];

fn assert_role_cases(from: Role, cases: RoleCases) {
    for (to, path, allowed) in cases {
        assert_eq!(
            role_allows(from, *to, path),
            *allowed,
            "{from:?} -> {to:?} ({path})"
        );
    }
}

const PROTOCOL_CORE: Role = Role::Protocol(ProtocolRole::Core);
const PROTOCOL_RUNTIME: Role = Role::Protocol(ProtocolRole::Runtime);
const PROTOCOL_PORT: Role = Role::Protocol(ProtocolRole::Port);
const PROTOCOL_WIRE: Role = Role::Protocol(ProtocolRole::Wire);

#[test]
fn facts_pac_and_platform_contracts_stand_on_values_alone() {
    assert_role_cases(
        Role::Facts,
        &[
            (Role::Facts, "soc/espressif/family/drivers/efuse", true),
            (Role::SharedVocabulary, "protocols/radio/regulatory", true),
            (Role::Portable, "portable/memory/placement", true),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
            (
                Role::HardwareDriver,
                "soc/espressif/family/radio/ieee80211/receive-list",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
    assert_role_cases(
        Role::Pac,
        &[
            (Role::HardwareAccess, "portable/machine/mmio", true),
            (Role::Facts, "soc/espressif/esp32s31/knowledge", true),
            (
                Role::HardwareDriver,
                "soc/espressif/family/radio/ieee80211/receive-list",
                false,
            ),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
        ],
    );
    assert_role_cases(
        Role::PlatformContract,
        &[
            (Role::HardwareAccess, "portable/machine/riscv", true),
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/layout",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
        ],
    );
}

#[test]
fn the_hal_implements_family_ports_and_runs_no_chip_driver_or_protocol() {
    assert_role_cases(
        Role::Hal,
        &[
            (Role::Pac, "soc/espressif/esp32s31/pac", true),
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/platform",
                true,
            ),
            (Role::HardwareDriver, "soc/espressif/family/boot", true),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
            (
                Role::SharedVocabulary,
                "protocols/radio/contracts/coex",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
}

#[test]
fn drivers_and_adapters_stand_on_the_hal_and_the_port_never_above_it() {
    let below = [
        (Role::Hal, "soc/espressif/esp32s31/hal", true),
        (
            Role::HardwareDriver,
            "soc/espressif/family/radio/ieee80211/receive-list",
            true,
        ),
        (
            Role::PlatformContract,
            "soc/espressif/family/interrupt-table",
            true,
        ),
        (
            Role::ObservationContract,
            "protocols/radio/instrumentation",
            true,
        ),
        (
            PROTOCOL_PORT,
            "protocols/ieee80211/contracts/lower-mac",
            true,
        ),
        (PROTOCOL_WIRE, "protocols/ieee80211/wire", true),
        (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
        (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
        (
            Role::CoreSidePolicy,
            "soc/espressif/family/radio/ieee80211/policy",
            false,
        ),
        (Role::Pac, "soc/espressif/esp32s31/pac", false),
        (Role::HardwareAccess, "portable/machine/mmio", false),
        (
            Role::Platform,
            "soc/espressif/family/platform/runtime",
            false,
        ),
        (
            Role::Composition,
            "soc/espressif/esp32s31/composition",
            false,
        ),
        (Role::HilAgent, "protocols/hil/agent", false),
    ];
    for from in [Role::HardwareDriver, Role::ChipAdapter] {
        for (to, path, allowed) in below {
            assert_eq!(role_allows(from, to, path), allowed, "{from:?} -> {path}");
        }
    }
    assert!(role_allows(
        Role::ChipAdapter,
        Role::ChipAdapter,
        "soc/espressif/esp32s31/drivers/radio/ieee80211"
    ));
}

#[test]
fn core_side_policy_stays_with_the_cores_and_the_platform_reaches_no_chip_hal() {
    assert_role_cases(
        Role::CoreSidePolicy,
        &[
            (PROTOCOL_CORE, "protocols/ieee80211/core/upper-mac", true),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
        ],
    );
    assert_role_cases(
        Role::Platform,
        &[
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/platform",
                true,
            ),
            (Role::HardwareDriver, "soc/espressif/family/boot", true),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
}

#[test]
fn only_a_composition_assembles_runtimes_and_backends() {
    assert_role_cases(
        Role::Composition,
        &[
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", true),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", true),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                true,
            ),
            (Role::Pac, "soc/espressif/esp32s31/pac", false),
            (Role::HilAgent, "protocols/hil/agent", false),
            (Role::HilImage, "hil/images/aes", false),
            (Role::Image, "hil/probes/esp32s31-peer-overdue", false),
        ],
    );
    assert!(!keeps_the_backend_rule(Role::Composition));
    for keeps in [
        Role::Facts,
        Role::Pac,
        Role::Hal,
        Role::HardwareDriver,
        Role::ChipAdapter,
        Role::PlatformContract,
        Role::Platform,
        Role::ObservationContract,
        Role::Protocol(ProtocolRole::Conformance),
        Role::Protocol(ProtocolRole::Model),
    ] {
        assert!(keeps_the_backend_rule(keeps), "{keeps:?}");
    }
    let roles = BTreeMap::from([
        ("adapter".into(), Role::ChipAdapter),
        ("driver".into(), Role::HardwareDriver),
        ("composition".into(), Role::Composition),
        ("runtime".into(), PROTOCOL_RUNTIME),
    ]);
    let graph = BTreeMap::from([
        ("adapter".into(), BTreeSet::from(["driver".into()])),
        ("driver".into(), BTreeSet::from(["runtime".into()])),
        (
            "composition".into(),
            BTreeSet::from(["adapter".into(), "runtime".into()]),
        ),
    ]);
    let violations = roles
        .iter()
        .filter(|(_, role)| keeps_the_backend_rule(**role))
        .flat_map(|(name, _)| backend_core_paths(&graph, &roles, name))
        .collect::<Vec<_>>();
    assert_eq!(
        violations,
        ["adapter -> driver -> runtime", "driver -> runtime"]
    );
}

#[test]
fn an_observation_contract_names_values_and_no_owner() {
    assert_role_cases(
        Role::ObservationContract,
        &[
            (Role::Portable, "portable/records/trace", true),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", true),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
        ],
    );
}

#[test]
fn hil_roles_keep_radio_out_of_the_framework_and_images_behind_the_entry() {
    assert_role_cases(
        Role::HilProtocol,
        &[
            (Role::Portable, "portable/memory/placement", true),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
            (Role::EmbassyAdapter, "portable/time/embassy", false),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
        ],
    );
    assert_role_cases(
        Role::HilAgent,
        &[
            (Role::HilProtocol, "protocols/hil/protocol", true),
            (Role::Portable, "portable/records/diagnostics", true),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (Role::HardwareAccess, "portable/machine/mmio", false),
        ],
    );
    assert_role_cases(
        Role::HilSdkAgent,
        &[
            (Role::Sdk, "oer", true),
            (Role::HilAgent, "protocols/hil/agent", true),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                true,
            ),
            (Role::HardwareAccess, "portable/machine/riscv", true),
            (Role::HardwareAccess, "portable/machine/mmio", false),
            (Role::HilBinding, "hil/services/example", false),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
        ],
    );
    assert_role_cases(
        Role::HilBinding,
        &[
            (Role::HilAgent, "protocols/hil/agent", true),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", true),
            (Role::Portable, "portable/memory/placement", true),
            (Role::Portable, "portable/time/values", true),
            (Role::Portable, "portable/time/contracts/clock", false),
            (Role::EmbassyAdapter, "portable/time/embassy", false),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
        ],
    );
    assert_role_cases(
        Role::HilImage,
        &[
            (Role::Sdk, "oer", true),
            (Role::HilBinding, "protocols/ieee80211/hil", true),
            (Role::HilSdkAgent, "hil/agent", true),
            (Role::EmbassyAdapter, "portable/time/embassy", true),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                false,
            ),
            (
                Role::ObservationContract,
                "protocols/radio/instrumentation",
                false,
            ),
            (Role::Hal, "soc/espressif/esp32s31/hal", false),
            (Role::Pac, "soc/espressif/esp32s31/pac", false),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
            (Role::Image, "hil/probes/esp32s31-peer-overdue", false),
        ],
    );
}

/// What an image built on the application entry may take besides it. The
/// entry places the composition, platform and interrupt table,
/// so an example and a HIL test image of one function build it the same
/// way; a HIL image adds only the HIL agent on the entry, the HIL protocol
/// and agent, and its services' dictionaries.
fn beside_the_entry(from: Role, to: Role) -> bool {
    match to {
        Role::Sdk | Role::Portable | Role::EmbassyAdapter => true,
        Role::HilSdkAgent | Role::HilAgent | Role::HilProtocol | Role::HilBinding => {
            from == Role::HilImage
        }
        _ => false,
    }
}

/// An image's direct normal dependency beside the application entry that
/// [`beside_the_entry`] does not allow.
fn outside_the_entry(members: &[Member]) -> BTreeSet<Edge> {
    let sdk = members
        .iter()
        .filter(|member| role(&member.path) == Some(Role::Sdk))
        .map(|member| member.name.clone())
        .collect::<BTreeSet<_>>();
    let on_the_entry = |member: &Member| {
        matches!(role(&member.path), Some(Role::Image | Role::HilImage))
            && !member.dependencies.is_disjoint(&sdk)
    };
    forbidden_edges(members, |from, to| {
        on_the_entry(from)
            && match (role(&from.path), role(&to.path)) {
                (Some(from_role), Some(to_role)) => !beside_the_entry(from_role, to_role),
                _ => true,
            }
    })
}

#[test]
fn an_image_on_the_application_entry_takes_nothing_the_entry_places() {
    let members = workspace_members();
    assert_eq!(outside_the_entry(&members), BTreeSet::new());
    for (from, to, allowed) in [
        (Role::HilImage, Role::HilSdkAgent, true),
        (Role::HilImage, Role::HilBinding, true),
        (Role::HilImage, Role::EmbassyAdapter, true),
        (Role::Image, Role::Sdk, true),
        (Role::Image, Role::HilSdkAgent, false),
        (Role::HilImage, Role::Composition, false),
        (Role::HilImage, Role::Platform, false),
        (Role::HilImage, Role::PlatformContract, false),
    ] {
        assert_eq!(beside_the_entry(from, to), allowed, "{from:?} -> {to:?}");
    }
}

#[test]
fn an_image_beside_the_application_entry_is_judged_and_one_without_it_is_not() {
    let members = [
        member(
            "hil/images/aes",
            "image",
            Built::Executable,
            &["oer", "oer-soc-espressif-esp32s31-composition"],
        ),
        member(
            "hil/probes/esp32s31-boot-smoke",
            "hand-built",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member("oer", "oer", Built::Library, &[]),
        member(
            "soc/espressif/esp32s31/composition",
            "oer-soc-espressif-esp32s31-composition",
            Built::Library,
            &[],
        ),
    ];
    assert_eq!(
        outside_the_entry(&members),
        BTreeSet::from([(
            "hil/images/aes".to_owned(),
            "soc/espressif/esp32s31/composition".to_owned(),
        )])
    );
}

/// The HIL images that do not depend on the application entry.
fn hil_images_off_the_entry(members: &[Member]) -> BTreeSet<String> {
    let sdk = members
        .iter()
        .filter(|member| role(&member.path) == Some(Role::Sdk))
        .map(|member| member.name.clone())
        .collect::<BTreeSet<_>>();
    members
        .iter()
        .filter(|member| {
            role(&member.path) == Some(Role::HilImage) && member.dependencies.is_disjoint(&sdk)
        })
        .map(|member| member.path.clone())
        .collect()
}

#[test]
fn every_hil_image_is_an_application_of_the_entry() {
    assert_eq!(
        hil_images_off_the_entry(&workspace_members()),
        BTreeSet::new()
    );
}

#[test]
fn a_hil_image_without_the_entry_is_named_and_another_image_is_not() {
    let members = [
        member("hil/images/example", "station", Built::Executable, &["oer"]),
        member(
            "hil/images/aes",
            "hand-built",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member(
            "hil/probes/esp32s31-peer-overdue",
            "radio-root",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member("oer", "oer", Built::Library, &[]),
        member(
            "soc/espressif/esp32s31/composition",
            "oer-soc-espressif-esp32s31-composition",
            Built::Library,
            &[],
        ),
    ];
    assert_eq!(
        hil_images_off_the_entry(&members),
        BTreeSet::from(["hil/images/aes".to_owned()])
    );
}

#[test]
fn the_role_rule_judges_listed_packages_by_their_optional_target_and_aliased_edges() {
    let manifest = |dependencies: &str| -> BTreeSet<String> {
        let manifest: toml::Value = toml::from_str(dependencies).expect("manifest");
        let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
        normal_dependencies(&manifest, &workspace)
    };
    let members = [
        Member {
            dependencies: manifest(
                r#"
[dependencies]
pac = { package = "oer-soc-espressif-esp32s31-pac", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
phy = { package = "oer-soc-espressif-esp32s31-drivers-radio-phy", version = "1", optional = true }
[dev-dependencies]
adapter = { package = "oer-soc-espressif-esp32s31-drivers-radio-ieee80211", version = "1" }
"#,
            ),
            ..member(
                "soc/espressif/esp32s31/hal",
                "oer-soc-espressif-esp32s31-hal",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/esp32s31/pac",
            "oer-soc-espressif-esp32s31-pac",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/drivers/radio/phy",
            "oer-soc-espressif-esp32s31-drivers-radio-phy",
            Built::Library,
            &[],
        ),
        member(
            "protocols/ieee80211/runtime",
            "oer-protocols-ieee80211-runtime",
            Built::Library,
            &[],
        ),
        member(
            "hil/images/aes",
            "oer-firmware-hil-esp32s31",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-hal"],
        ),
        // A package without a listed role is the completeness rule's failure,
        // not an allowed edge.
        member(
            "soc/espressif/esp32s31/unlisted",
            "oer-esp32s31-unlisted",
            Built::Library,
            &["oer-protocols-ieee80211-runtime"],
        ),
    ];
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(
        forbidden_edges(&members, outside_its_role),
        BTreeSet::from([
            edge(
                "soc/espressif/esp32s31/hal",
                "soc/espressif/esp32s31/drivers/radio/phy"
            ),
            edge("hil/images/aes", "soc/espressif/esp32s31/hal"),
        ])
    );
}

/// A source file outside the images that includes an image source through
/// `#[path]`: the including file and the included file, below the root.
type Inclusion = (String, String);

/// Each `#[path = "..."]` in the tokens of `file` that resolves into
/// an image below `root` ([`image_path`]), at any nesting depth.
fn firmware_paths(tokens: TokenStream, root: &Path, file: &Path, found: &mut BTreeSet<Inclusion>) {
    let mut previous_hash = false;
    for token in tokens {
        let hash = matches!(&token, TokenTree::Punct(hash) if hash.as_char() == '#');
        let after_hash = core::mem::replace(&mut previous_hash, hash);
        let TokenTree::Group(group) = token else {
            continue;
        };
        let attribute = after_hash && group.delimiter() == Delimiter::Bracket;
        if let Some(path) = attribute.then(|| path_attribute(&group.stream())).flatten() {
            let mut resolved = PathBuf::new();
            for component in file.parent().unwrap_or(root).join(&path).components() {
                match component {
                    std::path::Component::ParentDir => {
                        resolved.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => resolved.push(other),
                }
            }
            if let (Ok(including), Ok(included)) =
                (file.strip_prefix(root), resolved.strip_prefix(root))
            {
                let (including, included) = (
                    including.display().to_string(),
                    included.display().to_string(),
                );
                if image_path(&included) && !image_path(&including) {
                    found.insert((including, included));
                }
            }
        } else {
            firmware_paths(group.stream(), root, file, found);
        }
    }
}

/// The inclusions of image sources in the Rust files below `directory`; an
/// unreadable entry or a file that does not tokenize is an error.
fn firmware_inclusions(
    fs: &dyn FileSystem,
    root: &Path,
    directory: &Path,
    found: &mut BTreeSet<Inclusion>,
) -> Result<(), String> {
    let entries = fs
        .read_dir(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    for name in entries {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if ![".git", "target"].contains(&name.to_string_lossy().as_ref()) {
                firmware_inclusions(fs, root, &path, found)?;
            }
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source =
            read_to_string(fs, &path).map_err(|error| format!("{}: {error}", path.display()))?;
        if !source.contains("path") {
            continue;
        }
        let tokens = source
            .parse::<TokenStream>()
            .map_err(|error| format!("{} does not tokenize: {error}", path.display()))?;
        firmware_paths(tokens, root, &path, found);
    }
    Ok(())
}

/// Image sources that a package outside the images includes through
/// `#[path]`, with what removes each.
const FIRMWARE_SOURCES_INCLUDED: &[Deviation] = &[];

#[test]
fn no_package_outside_firmware_includes_an_image_source() {
    let root = root();
    let mut found = BTreeSet::new();
    // The images lie in the two roots left out.
    for directory in ROOTS
        .into_iter()
        .filter(|root| !["examples", "hil"].contains(root))
    {
        firmware_inclusions(&Host, &root, &root.join(directory), &mut found)
            .expect("the sources are readable");
    }
    let differences = deviation_differences(&found, FIRMWARE_SOURCES_INCLUDED);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_inclusion_scan_resolves_nested_path_attributes_into_firmware() {
    let fs = Memory::new();
    let root = Path::new(TREE);
    let tests = root.join("tools/example/tests");
    fs.put(
        &tests.join("cases.rs"),
        br##"
#[path = "../../../hil/images/image/src/cache.rs"]
mod cache;
mod nested {
    #[path = "../../../hil/probes/esp32s31-boot-smoke/src/crc.rs"]
    mod crc;
}
#[path = "../src/helper.rs"]
mod helper;
// #[path = "../../../hil/probes/esp32s31-boot-smoke/src/comment.rs"]
const TEXT: &str = "#[path = \"../../../hil/probes/esp32s31-boot-smoke/src/string.rs\"]";
"##,
    )
    .expect("source");
    let mut found = BTreeSet::new();
    firmware_inclusions(&fs, root, &root.join("tools"), &mut found)
        .expect("the sources are readable");
    let inclusion = |included: &str| {
        (
            "tools/example/tests/cases.rs".to_owned(),
            included.to_owned(),
        )
    };
    assert_eq!(
        found,
        BTreeSet::from([
            inclusion("hil/probes/esp32s31-boot-smoke/src/crc.rs"),
            inclusion("hil/images/image/src/cache.rs"),
        ])
    );
}

/// Whether an identifier in HAL production code marks waiting or
/// sequencing: an asynchronous item, task polling, an unconditional `loop`,
/// a spin, a deadline, a boot wait or a time instant. `while` is not a
/// marker: const functions iterate with it.
fn hal_sequence_marker(word: &str) -> bool {
    [
        "async",
        "await",
        "Poll",
        "Waker",
        "poll_fn",
        "loop",
        "spin_loop",
        "Instant",
        "BootWait",
    ]
    .contains(&word)
        || word.to_ascii_lowercase().contains("deadline")
}

/// The HAL production files that still hold driver code, with their exact
/// marker counts. The list only shrinks: a lower count lowers its entry, and
/// a file without markers leaves it. No new file belongs here.
const HAL_SEQUENCES: &[(&str, usize)] = &[
    ("soc/espressif/esp32s31/hal/src/system/boot.rs", 4),
    ("soc/espressif/esp32s31/hal/src/radio/ieee80211/init.rs", 5),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/init/cold/handshake.rs",
        8,
    ),
];

/// The change that moves the driver code out of each HAL module, by path
/// prefix below `soc/espressif/esp32s31/hal/src/`.
const HAL_SEQUENCE_REMOVAL: &[(&str, &str)] = &[
    (
        "system/boot",
        "the rows no step rewrites: the boot block drivers and the cold-start sequence",
    ),
    (
        "radio/ieee80211",
        "the radio's life: the Wi-Fi hardware engine's life out of the HAL",
    ),
    (
        "phy",
        "the PHY under one owner: the PHY analog bus and delays in the PHY driver",
    ),
];

/// HAL files whose markers a review found to be atoms, not waits or
/// sequences, with the exact count and what each marker is. A changed count
/// fails like a sequence; a new file never joins without that review.
const HAL_MARKERS_IN_ATOMS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs",
        4,
        "a terminal halt after the fatal path requested reset",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/phy/registers.rs",
        1,
        "the SDM deadline counter register, sampled",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/phy/sequence.rs",
        1,
        "the SDM deadline counter register, sampled",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/client.rs",
        2,
        "the scope of Wi-Fi's level: it awaits its caller's body and waits for nothing itself",
    ),
];

/// The packages of a manifest's `table` whose entry turns on `feature` of
/// `package`, by the manifest's own features or the workspace entry it
/// inherits; target-specific entries included.
fn enables_feature(
    manifest: &toml::Value,
    workspace: &toml::Value,
    table: &str,
    package: &str,
    feature: &str,
) -> bool {
    enables_feature_where(manifest, workspace, table, package, feature, |_| true)
}

/// [`enables_feature`] over the manifest's own table and those of its
/// `[target.'…']` tables whose key `admits` takes.
fn enables_feature_where(
    manifest: &toml::Value,
    workspace: &toml::Value,
    table: &str,
    package: &str,
    feature: &str,
    admits: impl Fn(&str) -> bool,
) -> bool {
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.iter())
        .filter(|(key, _)| admits(key))
        .map(|(_, scope)| scope);
    let names = |spec: &toml::Value| {
        spec.get("features")
            .and_then(toml::Value::as_array)
            .is_some_and(|features| features.iter().any(|f| f.as_str() == Some(feature)))
    };
    core::iter::once(manifest)
        .chain(targets)
        .filter_map(|scope| scope.get(table).and_then(toml::Value::as_table))
        .flat_map(|dependencies| dependencies.iter())
        .any(|(alias, spec)| {
            let inherited = (spec.get("workspace").and_then(toml::Value::as_bool) == Some(true))
                .then(|| {
                    workspace
                        .get("dependencies")
                        .and_then(|dependencies| dependencies.get(alias))
                })
                .flatten();
            let name = inherited
                .unwrap_or(spec)
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(alias);
            name == package && (names(spec) || inherited.is_some_and(names))
        })
}

/// A right is made only by its owner; each door around it exists only with
/// its package's `test-support` feature:
///
/// - a right of the radio's life is made only by the port contract's key,
///   which only an installation's mint hands out; the door is `forge`;
/// - a parent of a child process is only what `oer-os-process`'s
///   `route` hands a tool's `main`; the door is `Parent::test_owner`, and
///   `declared_dependencies.rs` finds no name of it outside test code.
///
/// No normal or build dependency of any package turns a door's feature on,
/// directly or through a feature of its own that forwards to it, and no
/// package turns such a feature on by default; a dev-dependency does (the
/// tests), so the scan reads the manifests it names.
#[test]
fn a_right_is_forged_only_by_tests() {
    const DOORS: [(&str, &str); 2] = [
        (
            "oer-protocols-ieee80211-contracts-lower-mac",
            "test-support",
        ),
        ("oer-os-process", "test-support"),
    ];
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let workspace = &workspace["workspace"];
    let packages = packages(&root);
    for door in DOORS {
        let reaching = features_reaching(&packages, door);
        let mut found = Vec::new();
        let mut tests = 0;
        for (path, manifest) in &packages {
            for (package, feature) in &reaching {
                for table in ["dependencies", "build-dependencies"] {
                    if enables_feature(manifest, workspace, table, package, feature) {
                        found.push(format!("{path} [{table}] {package}/{feature}"));
                    }
                }
                if enables_feature(manifest, workspace, "dev-dependencies", package, feature) {
                    tests += 1;
                }
                if manifest["package"]["name"].as_str() == Some(package.as_str()) {
                    let defaults = manifest
                        .get("features")
                        .and_then(|features| features.get("default"))
                        .and_then(toml::Value::as_array);
                    assert!(
                        !defaults.is_some_and(|defaults| defaults
                            .iter()
                            .any(|f| f.as_str() == Some(feature.as_str()))),
                        "{package} turns {feature}, which reaches {}/{}, on by default",
                        door.0,
                        door.1
                    );
                }
            }
        }
        found.sort();
        found.dedup();
        assert!(tests > 0, "no test turns {}/{} on", door.0, door.1);
        assert!(
            found.is_empty(),
            "a product reaches {}/{}: {found:?}",
            door.0,
            door.1
        );
    }
}

/// The package a manifest's dependency `alias` names, in any of its tables.
fn dependency_package(manifest: &toml::Value, alias: &str) -> Option<String> {
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values());
    core::iter::once(manifest)
        .chain(targets)
        .flat_map(|scope| {
            ["dependencies", "build-dependencies", "dev-dependencies"]
                .into_iter()
                .filter_map(move |table| scope.get(table).and_then(toml::Value::as_table))
        })
        .find_map(|dependencies| dependencies.get(alias))
        .map(|spec| {
            spec.get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(alias)
                .to_owned()
        })
}

/// The features that turn `door` on: `door` itself and every package
/// feature that forwards to one of them, to a fixed point.
fn features_reaching(
    packages: &BTreeMap<String, toml::Value>,
    door: (&str, &str),
) -> BTreeSet<(String, String)> {
    let mut reaching = BTreeSet::from([(door.0.to_owned(), door.1.to_owned())]);
    loop {
        let mut added = false;
        for manifest in packages.values() {
            let Some(name) = manifest["package"]["name"].as_str() else {
                continue;
            };
            let Some(features) = manifest.get("features").and_then(toml::Value::as_table) else {
                continue;
            };
            for (feature, items) in features {
                let forwards = items.as_array().into_iter().flatten().any(|item| {
                    item.as_str()
                        .and_then(|item| item.split_once('/'))
                        .and_then(|(alias, target)| {
                            dependency_package(manifest, alias.trim_end_matches('?'))
                                .map(|package| (package, target.to_owned()))
                        })
                        .is_some_and(|forwarded| reaching.contains(&forwarded))
                });
                if forwards && reaching.insert((name.to_owned(), feature.clone())) {
                    added = true;
                }
            }
        }
        if !added {
            return reaching;
        }
    }
}

/// The HAL's `test-support` feature is the door of its host constructors,
/// `MacBlockReset::for_host_model` among them, which make what only an
/// operation on the hardware may make. No normal or build dependency of
/// any package turns it on, directly or through a feature of its own that
/// forwards to it, and no package turns such a feature on by default; a
/// dev-dependency does (the tests).
///
/// A table under `[target.'…']` whose platform is false for the image's
/// target cannot enter an image and is a host table: it does not count
/// ([`reaches_the_image`]).
#[test]
fn the_hals_host_constructors_are_reached_only_by_tests() {
    const HAL: &str = "oer-soc-espressif-esp32s31-hal";
    const FEATURE: &str = "test-support";
    let root = root();
    let image = ImageTarget::of(&root);
    let workspace = read_toml(&root.join("Cargo.toml"));
    let workspace = &workspace["workspace"];
    let packages = packages(&root);
    let reaching = features_reaching(&packages, (HAL, FEATURE));
    let mut found = Vec::new();
    let mut tests = 0;
    for (path, manifest) in &packages {
        // A host tool runs the HAL's models on the host and reaches no
        // image (`tools/vendor/run`).
        let tool = role(path) == Some(Role::Tool);
        for (package, feature) in &reaching {
            for table in ["dependencies", "build-dependencies"] {
                if tool {
                    continue;
                }
                if enables_feature_where(manifest, workspace, table, package, feature, |key| {
                    image.reaches(key)
                }) {
                    found.push(format!("{path} [{table}]"));
                }
            }
            if enables_feature(manifest, workspace, "dev-dependencies", package, feature) {
                tests += 1;
            }
            if manifest["package"]["name"].as_str() == Some(package.as_str()) {
                let defaults = manifest
                    .get("features")
                    .and_then(|features| features.get("default"))
                    .and_then(toml::Value::as_array);
                assert!(
                    !defaults.is_some_and(|defaults| defaults
                        .iter()
                        .any(|f| f.as_str() == Some(feature.as_str()))),
                    "{package} turns {feature}, which reaches the HAL's {FEATURE}, on by default"
                );
            }
        }
    }
    found.sort();
    found.dedup();
    assert!(tests > 0, "no test turns the HAL's host constructors on");
    assert!(
        found.is_empty(),
        "a product reaches the HAL's host constructors: {found:?}"
    );
}

/// The image's target's `cfg` set, as `rustc --print cfg --target
/// riscv32imafc-unknown-none-elf` of the pinned toolchain prints it,
/// `debug_assertions` left out (a release image has none);
/// [`the_image_cfg_set_is_the_pinned_compilers`] compares the two.
const IMAGE_CFG: &[&str] = &[
    r#"panic="abort""#,
    r#"target_abi="""#,
    r#"target_arch="riscv32""#,
    r#"target_endian="little""#,
    r#"target_env="""#,
    r#"target_feature="a""#,
    r#"target_feature="c""#,
    r#"target_feature="m""#,
    r#"target_feature="zaamo""#,
    r#"target_feature="zalrsc""#,
    r#"target_feature="zca""#,
    r#"target_feature="zicsr""#,
    r#"target_has_atomic="16""#,
    r#"target_has_atomic="32""#,
    r#"target_has_atomic="8""#,
    r#"target_has_atomic="ptr""#,
    r#"target_has_atomic_primitive_alignment="16""#,
    r#"target_has_atomic_primitive_alignment="32""#,
    r#"target_has_atomic_primitive_alignment="8""#,
    r#"target_has_atomic_primitive_alignment="ptr""#,
    r#"target_os="none""#,
    r#"target_pointer_width="32""#,
    r#"target_vendor="unknown""#,
];

/// The guard's `cfg` set is the pinned compiler's for the image's target:
/// a copy that went stale at a toolchain change would let the guard pass a
/// table it should count.
#[test]
fn the_image_cfg_set_is_the_pinned_compilers() {
    let root = root();
    let target = ImageTarget::of(&root);
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = std::process::Command::new(rustc)
        .current_dir(&root)
        .args(["--print", "cfg", "--target", &target.name])
        .output()
        .expect("the pinned rustc runs");
    assert!(output.status.success(), "rustc --print cfg failed");
    let printed: BTreeSet<String> = String::from_utf8(output.stdout)
        .expect("UTF-8 cfg lines")
        .lines()
        .filter(|line| *line != "debug_assertions")
        .map(str::to_owned)
        .collect();
    let listed: BTreeSet<String> = IMAGE_CFG.iter().map(|cfg| (*cfg).to_owned()).collect();
    assert_eq!(listed, printed, "the image's cfg set differs from rustc's");
}

/// The image's target: its triple from the chip's facts and its `cfg` set.
struct ImageTarget {
    name: String,
    cfg: Vec<cargo_platform::Cfg>,
}

impl ImageTarget {
    /// SOURCE: `soc/espressif/esp32s31/facts/chip.toml` (`rust-target`)
    /// and `rustc --print cfg --target riscv32imafc-unknown-none-elf` of the
    /// pinned toolchain (the image's `cfg`, `debug_assertions` left out: a
    /// release image has none).
    fn of(root: &Path) -> Self {
        let chip = read_toml(&root.join("soc/espressif/esp32s31/facts/chip.toml"));
        let name = chip["rust-target"]
            .as_str()
            .expect("the chip names its Rust target")
            .to_owned();
        Self::named(name)
    }

    fn named(name: String) -> Self {
        let cfg = IMAGE_CFG
            .iter()
            .map(|cfg| cfg.parse().expect("a cfg of the image's target"))
            .collect();
        Self { name, cfg }
    }

    /// Whether a `[target.'key']` table can enter an image: its platform
    /// holds for the image's target, or cannot be decided.
    fn reaches(&self, key: &str) -> bool {
        key.parse::<cargo_platform::Platform>()
            .map_or(true, |platform| platform.matches(&self.name, &self.cfg))
    }
}

#[test]
fn a_target_table_counts_only_where_it_can_enter_the_image() {
    let image = ImageTarget::named("riscv32imafc-unknown-none-elf".to_owned());
    let workspace: toml::Value = toml::from_str("").expect("workspace");
    let manifest: toml::Value = toml::from_str(
        r#"[target.'cfg(not(target_arch = "riscv32"))'.dependencies]
        hal = { path = "x", features = ["test-support"] }"#,
    )
    .expect("manifest");
    let reaches = |manifest: &toml::Value| {
        enables_feature_where(
            manifest,
            &workspace,
            "dependencies",
            "hal",
            "test-support",
            |key| image.reaches(key),
        )
    };
    assert!(!reaches(&manifest), "a host table");
    let held: toml::Value = toml::from_str(
        r#"[target.'cfg(all(target_arch = "riscv32", target_os = "none"))'.dependencies]
        hal = { path = "x", features = ["test-support"] }"#,
    )
    .expect("manifest");
    assert!(reaches(&held), "a table for the image's target");
    let named: toml::Value = toml::from_str(
        r#"[target.riscv32imafc-unknown-none-elf.dependencies]
        hal = { path = "x", features = ["test-support"] }"#,
    )
    .expect("manifest");
    assert!(reaches(&named), "a table named by the image's triple");
    assert!(image.reaches("cfg(not"), "an undecidable key counts");
}

#[test]
fn a_feature_forwarding_to_a_door_reaches_it() {
    let manifest = |text: &str| toml::from_str::<toml::Value>(text).expect("manifest");
    let packages = BTreeMap::from([
        (
            "hal".to_owned(),
            manifest("[package]\nname = \"hal\"\n[features]\ntest-support = []"),
        ),
        (
            "backend".to_owned(),
            manifest(
                "[package]\nname = \"backend\"\n[dependencies]\nh = { package = \"hal\", path = \"x\" }\n[features]\ntest-support = [\"h?/test-support\"]\nother = []",
            ),
        ),
        (
            "station".to_owned(),
            manifest(
                "[package]\nname = \"station\"\n[dependencies]\nbackend = { path = \"y\" }\n[features]\nhost = [\"backend/test-support\"]",
            ),
        ),
    ]);
    let reaching = features_reaching(&packages, ("hal", "test-support"));
    let pairs = |names: &[(&str, &str)]| {
        names
            .iter()
            .map(|(p, f)| ((*p).to_owned(), (*f).to_owned()))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        reaching,
        pairs(&[
            ("hal", "test-support"),
            ("backend", "test-support"),
            ("station", "host"),
        ])
    );
}

#[test]
fn a_feature_turned_on_by_an_inherited_or_a_target_entry_is_found() {
    let workspace: toml::Value = toml::from_str(
        r#"[dependencies]
        port = { package = "contract", path = "x", features = ["test-support"] }"#,
    )
    .expect("workspace");
    let inherited: toml::Value = toml::from_str(
        r#"[dependencies]
        port = { workspace = true }"#,
    )
    .expect("manifest");
    assert!(enables_feature(
        &inherited,
        &workspace,
        "dependencies",
        "contract",
        "test-support"
    ));
    let target: toml::Value = toml::from_str(
        r#"[target.'cfg(test)'.dependencies]
        contract = { path = "x", features = ["test-support"] }"#,
    )
    .expect("manifest");
    assert!(enables_feature(
        &target,
        &workspace,
        "dependencies",
        "contract",
        "test-support"
    ));
    let plain: toml::Value = toml::from_str(
        r#"[dependencies]
        contract = { path = "x" }"#,
    )
    .expect("manifest");
    assert!(!enables_feature(
        &plain,
        &workspace,
        "dependencies",
        "contract",
        "test-support"
    ));
}

/// Marker counts of the production files reachable from `crate_root`, by
/// path below `root`.
fn marker_counts(
    fs: &dyn FileSystem,
    root: &Path,
    crate_root: &Path,
    marker: &Marker,
) -> BTreeMap<String, usize> {
    let mut found = Vec::new();
    crate_root_markers(fs, crate_root, marker, &mut found);
    let unreadable = found
        .iter()
        .filter(|entry| entry.ends_with(": unreadable module"))
        .collect::<Vec<_>>();
    assert!(unreadable.is_empty(), "{unreadable:?}");
    let mut counts = BTreeMap::new();
    for entry in found {
        let file = entry
            .rsplit_once(": ")
            .map_or(entry.as_str(), |(file, _)| file);
        let file = Path::new(file)
            .strip_prefix(root)
            .map_or_else(|_| file.to_owned(), |file| file.display().to_string());
        *counts.entry(file).or_insert(0) += 1;
    }
    counts
}

/// Compares marker counts with a known list: a new file, a changed count and
/// an entry whose file has no markers all fail.
fn count_differences(found: &BTreeMap<String, usize>, known: &[(&str, usize)]) -> Vec<String> {
    let known = known
        .iter()
        .map(|(file, count)| ((*file).to_owned(), *count))
        .collect::<BTreeMap<_, _>>();
    let mut differences = Vec::new();
    for (file, count) in found {
        match known.get(file) {
            None => differences.push(format!("new: {file} ({count})")),
            Some(known) if known < count => {
                differences.push(format!("grew: {file} ({known} -> {count})"));
            }
            Some(known) if known > count => {
                differences.push(format!("lower the entry: {file} ({known} -> {count})"));
            }
            Some(_) => {}
        }
    }
    for file in known.keys().filter(|file| !found.contains_key(*file)) {
        differences.push(format!("gone, drop the entry: {file}"));
    }
    differences
}

#[test]
fn hal_production_code_gains_no_waits_or_sequences() {
    let root = root();
    let package = "soc/espressif/esp32s31/hal";
    let manifest = packages(&root)
        .remove(package)
        .expect("the HAL is a workspace member");
    let mut found = BTreeMap::new();
    for crate_root in crate_roots(&root.join(package), &manifest) {
        found.extend(marker_counts(
            &Host,
            &root,
            &crate_root,
            &hal_sequence_marker,
        ));
    }
    let known = HAL_SEQUENCES
        .iter()
        .copied()
        .chain(
            HAL_MARKERS_IN_ATOMS
                .iter()
                .map(|(file, count, _)| (*file, *count)),
        )
        .collect::<Vec<_>>();
    let files = known.iter().map(|(file, _)| *file).collect::<BTreeSet<_>>();
    assert_eq!(files.len(), known.len(), "a HAL file is listed twice");
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    let unassigned = HAL_SEQUENCES
        .iter()
        .map(|(file, _)| *file)
        .filter(|file| {
            !HAL_SEQUENCE_REMOVAL.iter().any(|(prefix, _)| {
                file.strip_prefix("soc/espressif/esp32s31/hal/src/")
                    .is_some_and(|below| below.starts_with(prefix))
            })
        })
        .collect::<Vec<_>>();
    assert!(unassigned.is_empty(), "no removing series: {unassigned:?}");
}

/// The removal of the Wi-Fi DMA's machines from the HAL.
const WIFI_DMA: &str = "transmit: the Wi-Fi DMA ownership out of the HAL, with its quarantines";
/// The receive ring's atoms over the arena: the HAL's custody
/// of the walker's buffers, which the old receive machines give way to.
const RX_RING_ATOMS: &str = "the port in the radio's task; receive: the receive ring's atoms over the arena; the old receive machines leave with the walker's registers";
/// The transmit installation's atoms over its placed buffers: they stay the
/// HAL's, and their order is the S31 port's transmit device's.
const TX_INSTALLATION_ATOMS: &str =
    "the transmit installation's atoms, which stay; the S31 port's transmit device has their order";
/// The removal of the PHY's calibration machines and temperature resource.
const PHY_DRIVER: &str = "the PHY under one owner: to the PHY driver, with the PHY's poison";

/// HAL production code that decides (state machines, error policy,
/// quarantine) beside its owners and atoms, by path below
/// `soc/espressif/esp32s31/hal/src/`: a file, or a directory (`…/`) whose production
/// files count together, each with its lines and the change that removes
/// it. The list only shrinks; under [`HAL_DECISION_FILE_ROOTS`] every
/// production file has an entry of its own, so no new file joins there.
const HAL_DECISIONS: &[(&str, usize, &str)] = &[
    ("radio/ieee80211/dma/descriptor.rs", 320, WIFI_DMA),
    ("radio/ieee80211/dma/receive.rs", 831, RX_RING_ATOMS),
    (
        "radio/ieee80211/dma/transmit.rs",
        369,
        TX_INSTALLATION_ATOMS,
    ),
    ("radio/ieee80211/dma/space.rs", 69, WIFI_DMA),
    ("radio/phy/i2c.rs", 206, PHY_DRIVER),
    ("radio/phy/i2c/commands.rs", 522, PHY_DRIVER),
];

/// Directories below the HAL's sources whose every production file is an
/// entry of [`HAL_DECISIONS`] by itself.
const HAL_DECISION_FILE_ROOTS: &[&str] = &["radio/ieee80211/dma/"];

/// The production files reachable from `crate_root`, by path below `root`:
/// every module the production tree follows, its test modules skipped.
fn production_files(root: &Path, crate_root: &Path) -> BTreeSet<String> {
    marker_counts(&Host, root, crate_root, &|_: &str| true)
        .into_keys()
        .collect()
}

/// Lines of each entry of `known`, from the production `files` (paths below
/// `prefix`) and the file system below `root`: a file's own lines, a
/// directory's production files summed; and each production file below a
/// file root that has no entry of its own, by itself.
fn decision_lines(
    fs: &dyn FileSystem,
    root: &Path,
    prefix: &str,
    files: &BTreeSet<String>,
    known: &[(&str, usize, &str)],
    file_roots: &[&str],
) -> BTreeMap<String, usize> {
    let lines = |file: &str| {
        read_to_string(fs, &root.join(file)).map_or(0, |source| source.lines().count())
    };
    let mut found = BTreeMap::new();
    for (entry, _, _) in known {
        let total = if entry.ends_with('/') {
            files
                .iter()
                .filter(|file| {
                    file.strip_prefix(prefix)
                        .is_some_and(|below| below.starts_with(entry))
                })
                .map(|file| lines(file))
                .sum()
        } else if files.contains(&format!("{prefix}{entry}")) {
            lines(&format!("{prefix}{entry}"))
        } else {
            0
        };
        if total != 0 {
            found.insert((*entry).to_owned(), total);
        }
    }
    for file in files {
        let Some(below) = file.strip_prefix(prefix) else {
            continue;
        };
        if file_roots.iter().any(|root| below.starts_with(root)) && !found.contains_key(below) {
            found.insert(below.to_owned(), lines(file));
        }
    }
    found
}

#[test]
fn hal_code_that_decides_is_listed_and_only_shrinks() {
    let root = root();
    let package = "soc/espressif/esp32s31/hal";
    let manifest = packages(&root)
        .remove(package)
        .expect("the HAL is a workspace member");
    let mut files = BTreeSet::new();
    for crate_root in crate_roots(&root.join(package), &manifest) {
        files.extend(production_files(&root, &crate_root));
    }
    let found = decision_lines(
        &Host,
        &root,
        "soc/espressif/esp32s31/hal/src/",
        &files,
        HAL_DECISIONS,
        HAL_DECISION_FILE_ROOTS,
    );
    let known = HAL_DECISIONS
        .iter()
        .map(|(entry, lines, _)| (*entry, *lines))
        .collect::<Vec<_>>();
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_decision_list_takes_directories_whole_and_refuses_a_new_file_under_a_file_root() {
    let fs = Memory::new();
    let root = Path::new(TREE);
    for (file, lines) in [
        ("src/dma/ring.rs", 3),
        ("src/dma/new.rs", 2),
        ("src/engine/a.rs", 4),
        ("src/engine/b/c.rs", 5),
        ("src/other.rs", 7),
    ] {
        fs.put(&root.join(file), "x\n".repeat(lines).as_bytes())
            .expect("file");
    }
    let files = [
        "src/dma/ring.rs",
        "src/dma/new.rs",
        "src/engine/a.rs",
        "src/engine/b/c.rs",
        "src/other.rs",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    let known: &[(&str, usize, &str)] = &[("dma/ring.rs", 3, "x"), ("engine/", 9, "y")];
    let found = decision_lines(&fs, root, "src/", &files, known, &["dma/"]);
    let known = known
        .iter()
        .map(|(entry, lines, _)| (*entry, *lines))
        .collect::<Vec<_>>();
    // A directory counts its files together; a new file under a file root
    // is its own new entry; a file outside both is not taken.
    assert_eq!(count_differences(&found, &known), ["new: dma/new.rs (2)"]);
}

/// Whether a package's production sources are library code an image may
/// reach, for the `dyn` scan: every package under `portable/`, `ip/`,
/// `protocols/`, `soc/`, `hil/images`, `hil/services` and `hil/agent`, and
/// the entry `oer`.
fn reaches_images(path: &str) -> bool {
    [
        "portable/",
        "ip/",
        "protocols/",
        "soc/",
        "hil/images/",
        "hil/services/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || ["oer", "hil/agent"].contains(&path)
}

fn trait_object(word: &str) -> bool {
    word == "dyn"
}

/// The production files of those packages that still hold a trait object,
/// with their exact `dyn` counts and why each stays or what removes it. The
/// list only shrinks.
const TRAIT_OBJECTS: &[(&str, usize, &str)] = &[];

#[test]
fn the_trait_object_scan_takes_library_packages_and_skips_tests_and_tools() {
    for library in [
        "portable/time/values",
        "ip/espressif/aes/block",
        "protocols/network/core",
        "soc/espressif/esp32s31/hal",
        "oer",
        "hil/agent",
        "hil/images/example",
        "hil/services/example",
    ] {
        assert!(reaches_images(library), "{library}");
    }
    for other in [
        "build/image/build",
        "hil/scenarios/example",
        "hil/probes/esp32s31-rx-ring",
        "examples/example",
    ] {
        assert!(!reaches_images(other), "{other}");
    }
    let fs = tree(&[(
        "lib.rs",
        "pub fn run(f: &mut dyn FnMut()) {}\n#[cfg(test)]\nmod tests { fn t(_: &dyn Fn()) {} }\n// a dyn in a comment\n",
    )]);
    let source = Path::new(TREE).join("lib.rs");
    let mut found = Vec::new();
    production_file_markers(&fs, &source, &trait_object, &mut found);
    assert_eq!(found, [format!("{}: dyn", source.display())]);
}

#[test]
fn library_code_holds_no_trait_object() {
    let root = root();
    let mut found = BTreeMap::new();
    for (path, manifest) in packages(&root)
        .into_iter()
        .filter(|(path, _)| reaches_images(path))
    {
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            found.extend(marker_counts(&Host, &root, &crate_root, &trait_object));
        }
    }
    let known = TRAIT_OBJECTS
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// `Trait::method` of each method of a trait in `tokens` whose return type
/// is `bool`; items configured for tests are skipped.
fn bool_trait_methods(tokens: TokenStream, found: &mut BTreeSet<String>) {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut index = 0;
    let mut test = false;
    while let Some(token) = tokens.get(index) {
        index += 1;
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => {
                if let Some(TokenTree::Group(attribute)) = tokens.get(index)
                    && attribute.delimiter() == Delimiter::Bracket
                {
                    test |= test_only(&attribute.stream());
                    index += 1;
                }
                continue;
            }
            TokenTree::Ident(word) if word == "trait" && !test => {
                let Some(TokenTree::Ident(name)) = tokens.get(index) else {
                    continue;
                };
                // The trait's body: its first brace group.
                let body = tokens.iter().skip(index).find_map(|token| match token {
                    TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => Some(body),
                    _ => None,
                });
                if let Some(body) = body {
                    bool_methods(&name.to_string(), body.stream(), found);
                }
            }
            TokenTree::Group(group) if !test => bool_trait_methods(group.stream(), found),
            _ => {}
        }
        if !matches!(token, TokenTree::Ident(word) if word == "pub") {
            test = false;
        }
    }
}

/// The methods of trait `name`'s `body` that return `bool`.
fn bool_methods(name: &str, body: TokenStream, found: &mut BTreeSet<String>) {
    let tokens = body.into_iter().collect::<Vec<_>>();
    let mut test = false;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(attribute)
                if attribute.delimiter() == Delimiter::Bracket
                    && matches!(index.checked_sub(1).and_then(|at| tokens.get(at)), Some(TokenTree::Punct(hash)) if hash.as_char() == '#') =>
            {
                test |= test_only(&attribute.stream());
            }
            TokenTree::Ident(word) if word == "fn" => {
                let method = tokens.get(index + 1);
                // `-> bool` ends the signature: before `;`, `{` or `where`.
                let mut at = index + 2;
                let mut returns_bool = false;
                while let Some(token) = tokens.get(at) {
                    match token {
                        TokenTree::Punct(end) if end.as_char() == ';' => break,
                        TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => break,
                        TokenTree::Punct(dash)
                            if dash.as_char() == '-'
                                && matches!(tokens.get(at + 1), Some(TokenTree::Punct(arrow)) if arrow.as_char() == '>') =>
                        {
                            returns_bool = matches!(tokens.get(at + 2), Some(TokenTree::Ident(ty)) if ty == "bool")
                                && !matches!(tokens.get(at + 3), Some(TokenTree::Punct(more)) if more.as_char() == ':' || more.as_char() == '<');
                            break;
                        }
                        _ => {}
                    }
                    at += 1;
                }
                if let (Some(TokenTree::Ident(method)), true, false) = (method, returns_bool, test)
                {
                    found.insert(format!("{name}::{method}"));
                }
                test = false;
            }
            TokenTree::Punct(end) if end.as_char() == ';' => test = false,
            _ => {}
        }
    }
}

/// The methods of a trait in production code of `protocols/` and `soc/`
/// that answer a bare `bool`, each a predicate of one fact (which stays) or
/// a decision with the package that removes it. The list only shrinks.
/// A register or hardware port's sampled bit: a predicate of one fact.
const SAMPLED_BIT: &str = "predicate: a sampled bit of the hardware";

const BOOL_TRAIT_METHODS: &[(&str, &str)] = &[
    ("Count::on", "predicate: the switchable diagnostics are on"),
    ("CounterLatch::valid", SAMPLED_BIT),
    (
        "Diagnostics::on",
        "predicate: the switchable diagnostics are on",
    ),
    ("EarlyText::text", "predicate: the bytes are whole text"),
    ("EndpointRegisters::has_data", SAMPLED_BIT),
    ("EndpointRegisters::has_room", SAMPLED_BIT),
    ("ExecutorPlatform::debugger_connected", SAMPLED_BIT),
    (
        "MacColdHandshakeHardware::sample_cold_handshake_ready",
        SAMPLED_BIT,
    ),
    (
        "Mask::take_interrupts",
        "predicate: interrupts were enabled before the mask",
    ),
    ("PbusContext::wifi_baseband_enabled", SAMPLED_BIT),
    ("Registers::rtc_wake_pending", SAMPLED_BIT),
    ("RuntimeRegisters::held", SAMPLED_BIT),
    ("RuntimeRegisters::is_stalled", SAMPLED_BIT),
    ("SamplerTimer::acknowledge", SAMPLED_BIT),
    (
        "SequenceSpace::precedes",
        "predicate: sequence-number order (IEEE 802.11 modulo arithmetic)",
    ),
    ("SharedPhyAccess::tx_dc_measurement_is_ready", SAMPLED_BIT),
];

#[test]
fn the_bool_scan_takes_trait_methods_and_leaves_tests_free_functions_and_other_types() {
    let source = r#"
pub trait Port {
    fn ready(&self) -> bool;
    fn taken(&mut self) -> Result<bool, ()>;
    fn proof(&self) -> Option<Proof>;
    #[cfg(test)]
    fn fixture(&self) -> bool;
    fn with_default(&self) -> bool { true }
    fn generic<T>(&self, value: T) -> bool where T: Copy;
}
pub fn free() -> bool { false }
impl Port for Thing { fn ready(&self) -> bool { true } }
#[cfg(test)]
trait Fake { fn fake(&self) -> bool; }
mod inner { pub(crate) trait Nested { fn nested(&self) -> bool; } }
"#;
    let mut found = BTreeSet::new();
    bool_trait_methods(source.parse().expect("tokens"), &mut found);
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [
            "Nested::nested",
            "Port::generic",
            "Port::ready",
            "Port::with_default"
        ]
    );
}

#[test]
fn contracts_answer_no_bare_yes_or_no() {
    let root = root();
    let mut found = BTreeSet::new();
    for (path, manifest) in packages(&root)
        .into_iter()
        .filter(|(path, _)| path.starts_with("protocols/") || path.starts_with("soc/"))
    {
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            for file in production_files(&root, &crate_root) {
                let tokens = std::fs::read_to_string(root.join(&file))
                    .ok()
                    .and_then(|source| source.parse::<TokenStream>().ok());
                match tokens {
                    Some(tokens) => bool_trait_methods(tokens, &mut found),
                    None => panic!("unreadable production file {file}"),
                }
            }
        }
    }
    let known = BOOL_TRAIT_METHODS
        .iter()
        .map(|(method, _)| (*method).to_owned())
        .collect::<BTreeSet<_>>();
    let new = found.difference(&known).collect::<Vec<_>>();
    let gone = known.difference(&found).collect::<Vec<_>>();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new: {new:?}\ngone, drop the entry: {gone:?}"
    );
}

#[test]
fn hal_markers_name_waits_and_leave_settles_and_const_iteration() {
    for word in [
        "async",
        "await",
        "Poll",
        "poll_fn",
        "loop",
        "spin_loop",
        "Instant",
        "BootWait",
        "BootDeadline",
        "deadline",
        "DeadlineLease",
    ] {
        assert!(hal_sequence_marker(word), "{word}");
    }
    for word in [
        "while", "for", "settle", "Settle", "write", "modify", "Timer",
    ] {
        assert!(!hal_sequence_marker(word), "{word}");
    }
    let fs = tree(&[
        (
            "src/lib.rs",
            "pub mod boot;\npub mod atoms;\n#[cfg(test)]\nmod tests;\n",
        ),
        (
            "src/boot.rs",
            "pub mod wait;\npub fn select(deadline: &BootDeadline) { loop {} }\n",
        ),
        (
            "src/boot/wait.rs",
            "pub async fn ready() { poll().await }\n",
        ),
        (
            "src/atoms.rs",
            "pub const fn mask(v: &[u8]) { let mut i = 0; while i < v.len() { i += 1; } }\n",
        ),
        ("src/tests.rs", "async fn fixture() {}"),
    ]);
    let root = Path::new(TREE);
    assert_eq!(
        marker_counts(&fs, root, &root.join("src/lib.rs"), &hal_sequence_marker),
        BTreeMap::from([("src/boot.rs".into(), 3), ("src/boot/wait.rs".into(), 2)])
    );
}

#[test]
fn the_hal_ratchet_fails_on_a_new_file_a_changed_count_and_a_gone_entry() {
    let found = BTreeMap::from([
        ("same.rs".to_owned(), 2),
        ("grown.rs".to_owned(), 3),
        ("lowered.rs".to_owned(), 1),
        ("new.rs".to_owned(), 1),
    ]);
    let known = [
        ("same.rs", 2),
        ("grown.rs", 2),
        ("lowered.rs", 4),
        ("gone.rs", 1),
    ];
    assert_eq!(
        count_differences(&found, &known),
        [
            "grew: grown.rs (2 -> 3)",
            "lower the entry: lowered.rs (4 -> 1)",
            "new: new.rs (1)",
            "gone, drop the entry: gone.rs",
        ]
    );
    assert!(
        count_differences(
            &found,
            &[
                ("same.rs", 2),
                ("grown.rs", 3),
                ("lowered.rs", 1),
                ("new.rs", 1)
            ]
        )
        .is_empty()
    );
}

/// Whether `role` is a testing package: a backend conformance suite or a
/// reference model.
fn testing_role(role: Role) -> bool {
    matches!(
        role,
        Role::Protocol(ProtocolRole::Conformance | ProtocolRole::Model)
    )
}

/// The normal or build edges by which a package other than a testing
/// package reaches one; dev dependencies are outside `Member`.
fn testing_edges(members: &[Member], roles: &BTreeMap<String, Role>) -> BTreeSet<Edge> {
    members
        .iter()
        .filter(|member| !role(&member.path).is_some_and(testing_role))
        .flat_map(|member| {
            member
                .dependencies
                .iter()
                .chain(&member.build_dependencies)
                .filter(|dependency| roles.get(*dependency).copied().is_some_and(testing_role))
                .map(|dependency| (member.path.clone(), dependency.clone()))
        })
        .collect()
}

#[test]
fn no_product_package_depends_on_a_conformance_suite_or_a_model() {
    let members = workspace_members();
    assert!(
        members
            .iter()
            .any(|member| member.path == "protocols/ieee80211/testing/conformance")
    );
    let edges = testing_edges(&members, &workspace_roles());
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn a_product_edge_to_a_testing_package_is_found_and_one_between_them_is_not() {
    let model = member(
        "protocols/ieee80211/testing/model",
        "oer-protocols-ieee80211-testing-model",
        Built::Library,
        &["oer-protocols-ieee80211-testing-conformance"],
    );
    let mut runtime = member(
        "protocols/ieee80211/runtime",
        "oer-protocols-ieee80211-runtime",
        Built::Library,
        &["oer-protocols-ieee80211-contracts-lower-mac"],
    );
    runtime
        .build_dependencies
        .insert("oer-protocols-ieee80211-testing-model".to_owned());
    let core = member(
        "protocols/ieee80211/core/upper-mac",
        "oer-protocols-ieee80211-core-upper-mac",
        Built::Library,
        &["oer-protocols-ieee80211-testing-conformance"],
    );
    let roles = BTreeMap::from([
        (
            "oer-protocols-ieee80211-testing-conformance".to_owned(),
            Role::Protocol(ProtocolRole::Conformance),
        ),
        (
            "oer-protocols-ieee80211-testing-model".to_owned(),
            Role::Protocol(ProtocolRole::Model),
        ),
        (
            "oer-protocols-ieee80211-contracts-lower-mac".to_owned(),
            Role::Protocol(ProtocolRole::Port),
        ),
    ]);
    assert_eq!(
        testing_edges(&[model, runtime, core], &roles),
        [
            (
                "protocols/ieee80211/core/upper-mac",
                "oer-protocols-ieee80211-testing-conformance"
            ),
            (
                "protocols/ieee80211/runtime",
                "oer-protocols-ieee80211-testing-model"
            ),
        ]
        .map(|(path, dependency)| (path.to_owned(), dependency.to_owned()))
        .into()
    );
}

/// Every network package and the workspace packages it may take, normal or
/// build: the codec stands on `oer-portable-values-wire` and the IEEE 802 wire alone
/// and the contract on the two.
const NETWORK_LAYERS: [(&str, &[&str]); 5] = [
    (
        "protocols/network/wire",
        &[
            "oer-portable-values-bounded",
            "oer-portable-time-values",
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
        ],
    ),
    (
        "protocols/network/contracts/ethernet",
        &["oer-protocols-ieee802-wire", "oer-protocols-network-wire"],
    ),
    (
        "protocols/network/core",
        &[
            "oer-portable-values-bounded",
            "oer-portable-records-contracts-events",
            "oer-portable-time-values",
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
            "oer-protocols-network-contracts-ethernet",
            "oer-protocols-network-wire",
        ],
    ),
    (
        "protocols/network/runtime",
        &[
            "oer-portable-values-bounded",
            "oer-portable-time-contracts-clock",
            "oer-portable-records-contracts-events",
            "oer-portable-memory-hand-over",
            "oer-portable-time-values",
            "oer-protocols-network-core",
            "oer-protocols-network-contracts-ethernet",
            "oer-protocols-network-wire",
        ],
    ),
    (
        "protocols/network/testing/model",
        &[
            "oer-portable-time-contracts-clock",
            "oer-portable-time-values",
            "oer-protocols-ieee802-wire",
            "oer-protocols-network-contracts-ethernet",
            "oer-protocols-network-wire",
        ],
    ),
];

/// The network packages missing from [`NETWORK_LAYERS`], and the workspace
/// edges a listed one takes beyond its entry.
fn network_layer_violations(
    members: &[Member],
    workspace: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<Edge>) {
    let network = members
        .iter()
        .filter(|member| member.path.starts_with("protocols/network/"));
    let unlisted = network
        .clone()
        .filter(|member| !NETWORK_LAYERS.iter().any(|(path, _)| *path == member.path))
        .map(|member| member.path.clone())
        .collect();
    let edges = network
        .filter_map(|member| {
            let (_, allowed) = NETWORK_LAYERS
                .iter()
                .find(|(path, _)| *path == member.path)?;
            Some((member, *allowed))
        })
        .flat_map(|(member, allowed)| {
            member
                .dependencies
                .iter()
                .chain(&member.build_dependencies)
                .filter(|dependency| {
                    workspace.contains(*dependency) && !allowed.contains(&dependency.as_str())
                })
                .map(|dependency| (member.path.clone(), dependency.clone()))
        })
        .collect();
    (unlisted, edges)
}

#[test]
fn every_network_package_has_an_explicit_layer() {
    let members = workspace_members();
    let workspace = members.iter().map(|member| member.name.clone()).collect();
    let (unlisted, edges) = network_layer_violations(&members, &workspace);
    assert!(
        unlisted.is_empty(),
        "unlisted network packages: {unlisted:?}"
    );
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn an_unlisted_network_package_and_a_contract_on_another_protocol_are_found() {
    let port = member(
        "protocols/network/contracts/ethernet",
        "oer-protocols-network-contracts-ethernet",
        Built::Library,
        &[
            "oer-protocols-network-wire",
            "oer-protocols-ieee80211-wire",
            "heapless",
        ],
    );
    let codec = member(
        "protocols/network/wire",
        "oer-protocols-network-wire",
        Built::Library,
        &["oer-portable-values-wire"],
    );
    let stack = member(
        "protocols/network/stack",
        "oer-network-stack",
        Built::Library,
        &[],
    );
    let workspace = [
        "oer-protocols-network-wire",
        "oer-protocols-network-contracts-ethernet",
        "oer-protocols-ieee80211-wire",
        "oer-portable-values-wire",
    ]
    .map(str::to_owned)
    .into();
    let (unlisted, edges) = network_layer_violations(&[port, codec, stack], &workspace);
    assert_eq!(unlisted, ["protocols/network/stack".to_owned()].into());
    assert_eq!(
        edges,
        [(
            "protocols/network/contracts/ethernet".to_owned(),
            "oer-protocols-ieee80211-wire".to_owned()
        )]
        .into()
    );
}

// ---- T8c: the rules without a check get a list that only shrinks ----------

/// A finder of one scan: what the token at `at` of `tokens` is, when the
/// scan takes it.
type Finder = dyn Fn(&[TokenTree], usize) -> Option<String>;
/// A finder of attributes.
type AttributeFinder = dyn Fn(&TokenStream) -> Option<String>;
/// A package selector.
type Select = dyn Fn(&str) -> bool;
/// One scan: its list's name, its packages, its finders.
type Scan<'s> = (&'s str, &'s Select, &'s Finder, &'s AttributeFinder);

/// Every hit of `find` and `attribute` in the production code of the
/// packages `select` takes, each with its file below the root.
fn scan_hits(
    select: &dyn Fn(&str) -> bool,
    find: &Finder,
    attribute: &AttributeFinder,
) -> Vec<(String, String)> {
    let root = root();
    let mut hits = Vec::new();
    let mut unreadable = Vec::new();
    for (path, manifest) in packages(&root) {
        if !select(&path) {
            continue;
        }
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            walk_crate_root(&Host, &crate_root, &mut |file: &Path, seen: Seen<'_>| {
                let file = file.strip_prefix(&root).map_or_else(
                    |_| file.display().to_string(),
                    |file| file.display().to_string(),
                );
                match seen {
                    Seen::Unreadable => unreadable.push(file),
                    Seen::Attribute(tokens) => {
                        if let Some(what) = attribute(tokens) {
                            hits.push((file, what));
                        }
                    }
                    Seen::Token(tokens, at) => {
                        if let Some(what) = find(tokens, at) {
                            hits.push((file, what));
                        }
                    }
                }
            });
        }
    }
    assert!(unreadable.is_empty(), "{unreadable:?}");
    hits
}

fn ident_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    match tokens.get(at) {
        Some(TokenTree::Ident(word)) => Some(word.to_string()),
        _ => None,
    }
}

fn punct_at(tokens: &[TokenTree], at: usize, character: char) -> bool {
    matches!(tokens.get(at), Some(TokenTree::Punct(punct)) if punct.as_char() == character)
}

fn group_at(tokens: &[TokenTree], at: usize, delimiter: Delimiter) -> Option<&proc_macro2::Group> {
    match tokens.get(at) {
        Some(TokenTree::Group(group)) if group.delimiter() == delimiter => Some(group),
        _ => None,
    }
}

/// `Owner::word` ending at `at`.
fn path_owner(tokens: &[TokenTree], at: usize) -> Option<String> {
    let owner = ident_at(tokens, at.checked_sub(3)?)?;
    (punct_at(tokens, at - 2, ':') && punct_at(tokens, at - 1, ':')).then_some(owner)
}

/// The packages of the scans of production code: `portable/`, `ip/`,
/// `protocols/`, `soc/` and the entry, but testing packages and models.
fn product_code(path: &str) -> bool {
    (["portable/", "ip/", "protocols/", "soc/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || path == "oer")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// An enum at `at` (`enum Name … { … }`): its name and its variants' names.
fn enum_at(tokens: &[TokenTree], at: usize) -> Option<(String, Vec<String>)> {
    if ident_at(tokens, at)? != "enum" {
        return None;
    }
    let name = ident_at(tokens, at + 1)?;
    let body = tokens
        .iter()
        .skip(at + 2)
        .take_while(|token| !matches!(token, TokenTree::Punct(end) if end.as_char() == ';'))
        .find_map(|token| match token {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => Some(group),
            _ => None,
        })?;
    let body = body.stream().into_iter().collect::<Vec<_>>();
    let mut variants = Vec::new();
    let mut start = true;
    let mut index = 0;
    while let Some(token) = body.get(index) {
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => index += 1,
            TokenTree::Punct(comma) if comma.as_char() == ',' => start = true,
            TokenTree::Ident(word) if start => {
                variants.push(word.to_string());
                start = false;
            }
            _ => start = false,
        }
        index += 1;
    }
    Some((name, variants))
}

/// S1: the packages of the claims: the entry.
fn claims_scope(path: &str) -> bool {
    ["soc/espressif/esp32s31/entry"].contains(&path)
}

/// S1: a place claimed at run time: `try_take`, `try_init`, `try_uninit`
/// called, or an option's `take()` answered by a refusal (`ok_or`,
/// `ok_or_else`, or a `let … else`).
fn claim_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    let called = group_at(tokens, at + 1, Delimiter::Parenthesis).is_some();
    if ["try_take", "try_init", "try_uninit"].contains(&word.as_str()) && called {
        return Some(word);
    }
    if word == "take"
        && punct_at(tokens, at.checked_sub(1)?, '.')
        && group_at(tokens, at + 1, Delimiter::Parenthesis)
            .is_some_and(|args| args.stream().is_empty())
    {
        let refused = (punct_at(tokens, at + 2, '.')
            && ident_at(tokens, at + 3)
                .is_some_and(|next| next == "ok_or" || next == "ok_or_else"))
            || ident_at(tokens, at + 2).is_some_and(|next| next == "else");
        return refused.then(|| "take refused".to_owned());
    }
    None
}

/// S3: a name of an error type.
fn error_name(name: &str) -> bool {
    [
        "Error",
        "Refused",
        "Refusal",
        "Failure",
        "Fault",
        "Unavailable",
    ]
    .iter()
    .any(|end| name.ends_with(end))
}

/// S3: a variant that names the caller's state.
fn caller_state(variant: &str) -> bool {
    variant.starts_with("Already")
        || [
            "Stopped",
            "Started",
            "Running",
            "Connected",
            "Installed",
            "Registered",
        ]
        .iter()
        .any(|state| variant.strip_prefix("Not") == Some(state))
        || ["Running", "Stopped", "Closed", "Open", "Active"].contains(&variant)
}

/// S3: an error enum with variants that name the caller's state.
fn error_state_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, variants) = enum_at(tokens, at)?;
    let states = variants
        .iter()
        .filter(|variant| caller_state(variant))
        .cloned()
        .collect::<Vec<_>>();
    (error_name(&name) && !states.is_empty()).then(|| format!("{name}: {}", states.join(" ")))
}

/// S4: a name of a status.
fn status_name(name: &str) -> bool {
    [
        "Step",
        "Phase",
        "State",
        "Progress",
        "Poll",
        "Collected",
        "Selection",
    ]
    .iter()
    .any(|end| name.ends_with(end))
}

/// S4: a variant that is a failure.
fn failure_variant(variant: &str) -> bool {
    [
        "Error",
        "Failed",
        "Failure",
        "Fault",
        "Refused",
        "Invalid",
        "Timeout",
        "TimedOut",
        "Rejected",
        "Violation",
        "Lost",
        "Corrupt",
        "Unsupported",
        "Denied",
        "Aborted",
        "Overflow",
        "Unconfirmed",
        "Mismatch",
        "Broken",
        "Missing",
        "Unavailable",
    ]
    .iter()
    .any(|word| variant.contains(word))
}

/// S4: a status enum with a failure among its variants.
fn status_failure_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, variants) = enum_at(tokens, at)?;
    let failures = variants
        .iter()
        .filter(|variant| failure_variant(variant))
        .cloned()
        .collect::<Vec<_>>();
    (status_name(&name) && !error_name(&name) && !failures.is_empty())
        .then(|| format!("{name}: {}", failures.join(" ")))
}

/// S5: a result dropped or replaced: a statement `.ok();`, an
/// `unwrap_or_default()`, an `unwrap_or_else(|_| …)`.
fn dropped_result_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    let args = group_at(tokens, at + 1, Delimiter::Parenthesis)?;
    let empty = args.stream().is_empty();
    match word.as_str() {
        "ok" if empty
            && punct_at(tokens, at.checked_sub(1)?, '.')
            && punct_at(tokens, at + 2, ';') =>
        {
            Some(".ok();".to_owned())
        }
        "unwrap_or_default" if empty => Some(word),
        "unwrap_or_else" => {
            let mut inner = args.stream().into_iter();
            let closure = matches!(
                (inner.next(), inner.next(), inner.next()),
                (Some(TokenTree::Punct(a)), Some(TokenTree::Ident(underscore)), Some(TokenTree::Punct(b)))
                    if a.as_char() == '|' && underscore == "_" && b.as_char() == '|'
            );
            closure.then(|| "unwrap_or_else(|_|".to_owned())
        }
        _ => None,
    }
}

/// S5: a value bound to a name that says it is unused, `let _name = …;`: the
/// binding's name. An initializer that ends in `?` passes its error up, and
/// is not one; nor is a scope's `let _ = …;`, which a lint holds.
fn named_discard_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if ident_at(tokens, at)? != "let" {
        return None;
    }
    let mutable = usize::from(ident_at(tokens, at + 1).is_some_and(|word| word == "mut"));
    let pattern = at + 1 + mutable;
    let name = ident_at(tokens, pattern).filter(|name| name.len() > 1 && name.starts_with('_'))?;
    if !punct_at(tokens, pattern + 1, '=') && !punct_at(tokens, pattern + 1, ':') {
        return None;
    }
    let end = (pattern + 1..tokens.len()).find(|&end| punct_at(tokens, end, ';'))?;
    let given = (pattern + 1..end).any(|equals| punct_at(tokens, equals, '='));
    (given && !punct_at(tokens, end - 1, '?')).then_some(name)
}

/// S5: the named discards of product code, keyed by the file and the name.
fn named_discards() -> Vec<(String, String)> {
    scan_hits(&product_code, &named_discard_at, NO_ATTRIBUTE)
        .into_iter()
        .map(|(file, name)| (format!("{file}::{name}"), name))
        .collect()
}

/// S6: memory kept out of its owner, and a quarantine by name.
fn kept_out_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    let owner = path_owner(tokens, at);
    let found = word == "ManuallyDrop"
        || (word == "forget" && owner.as_deref() == Some("mem"))
        || (word == "leak" && owner.as_deref() == Some("Box"))
        || ["Poison", "Quarantin", "ResetRequired", "Unfinished"]
            .iter()
            .any(|prefix| word.starts_with(prefix));
    found.then_some(word)
}

/// S7: a compatibility layer: a renamed re-export, `pub use … as …`. A
/// publication of a generated name (a path from a PAC crate, `…_pac::`) is
/// the HAL's API taking that name, not a layer kept for old callers.
fn compatibility_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if ident_at(tokens, at)? != "use" {
        return None;
    }
    if ident_at(tokens, at + 1).is_some_and(|root| root.ends_with("_pac")) {
        return None;
    }
    let public = ident_at(tokens, at.checked_sub(1)?).is_some_and(|word| word == "pub")
        || (group_at(tokens, at - 1, Delimiter::Parenthesis).is_some()
            && at >= 2
            && ident_at(tokens, at - 2).is_some_and(|word| word == "pub"));
    if !public {
        return None;
    }
    let renamed = tokens
        .iter()
        .skip(at + 1)
        .take_while(|token| !matches!(token, TokenTree::Punct(end) if end.as_char() == ';'))
        .any(|token| {
            fn has_as(token: &TokenTree) -> bool {
                match token {
                    TokenTree::Ident(word) => word == "as",
                    TokenTree::Group(group) => group.stream().into_iter().any(|t| has_as(&t)),
                    _ => false,
                }
            }
            has_as(token)
        });
    renamed.then(|| "pub use … as".to_owned())
}

/// S7: a compatibility attribute: `serde(default)`, `serde(alias)`,
/// `deprecated`.
fn compatibility_attribute(attribute: &TokenStream) -> Option<String> {
    let mut tokens = attribute.clone().into_iter();
    match (tokens.next(), tokens.next()) {
        (Some(TokenTree::Ident(word)), _) if word == "deprecated" => Some("deprecated".to_owned()),
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(args))) if word == "serde" => {
            args.stream().into_iter().find_map(|token| match token {
                TokenTree::Ident(word) if word == "default" || word == "alias" => {
                    Some(format!("serde({word})"))
                }
                _ => None,
            })
        }
        _ => None,
    }
}

/// S8b: the protocol packages, the wire crates among them: the one place a
/// frame's bytes are reached by hand is `oer-portable-values-wire`, outside them.
fn protocol_code(path: &str) -> bool {
    path.starts_with("protocols/")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// S8b: a byte conversion (`from_le_bytes`, `from_be_bytes`, `to_le_bytes`,
/// `to_be_bytes`), or an index or a range of a slice of bytes by name (a
/// name ending in `bytes`, or `frame`, `body`, `payload`, `buffer`, `buf`,
/// `data`, `memory`).
fn raw_bytes_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    // A lifetime (`&'frame [u8]`) names no value: the slice after it is a
    // type, not an index.
    if at
        .checked_sub(1)
        .is_some_and(|before| punct_at(tokens, before, '\''))
    {
        return None;
    }
    if [
        "from_le_bytes",
        "from_be_bytes",
        "to_le_bytes",
        "to_be_bytes",
    ]
    .contains(&word.as_str())
        && group_at(tokens, at + 1, Delimiter::Parenthesis).is_some()
    {
        return Some(word);
    }
    let bytes = word.ends_with("bytes")
        || [
            "frame", "body", "payload", "buffer", "buf", "data", "memory",
        ]
        .contains(&word.as_str());
    (bytes && group_at(tokens, at + 1, Delimiter::Bracket).is_some()).then(|| "index".to_owned())
}

/// Hits by file.
fn by_file(hits: &[(String, String)]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for (file, _) in hits {
        *counts.entry(file.clone()).or_insert(0) += 1;
    }
    counts
}

/// What removes a list's entry: the step of the plan that writes its code
/// last (`design/plan-2026-11-24.md`, section 4), or why it stays.
const BY_FINAL_CRATES: &str = "the final crates cleaned";
const BY_TYPES: &str = "addresses, time and the Wi-Fi dictionaries as types";
const BY_PHY_OWNER: &str = "the PHY under one owner: its state, its operations, clocks and power";
const BY_RECEIVE: &str = "the port in the radio's task; receive";
const BY_TRANSMIT: &str = "transmit";
const BY_RADIO_LIFE: &str = "the radio's life";
const BY_CONFORMANCE: &str = "the port type and the conformance suite";
const BY_CONTROLLER: &str = "the radio's controller and the roles";
const BY_PUMP: &str = "the pump, the entry and the images";
const BY_EXCEPTION_PATH: &str = "the CPU exception path as one module";
const BY_PHY_PROGRAMS: &str = "the PHY's procedures as programs";
const BY_FIELD_KINDS: &str =
    "the fields' kinds from their sources (tasks/640); a site no kind reaches has no step";
const BY_UNOWNED_ROWS: &str = "the rows no step rewrites";
const BY_PROBE: &str = "the probe's first change: deleted, or moved onto HIL";
const CORRECT: &str = "correct code: named in the pull request that deletes the scan (`design/name-keyed-lists-2026-11-23.md`)";

/// The step that writes a file's code last, by its place: the first
/// match is the printed lists' first assignment, which a pull request
/// that removes an entry corrects.
const STEP_BY_PLACE: &[(&str, &str)] = &[
    (
        "protocols/ieee80211/core/upper-mac/src/block_ack/banks.rs",
        BY_CONTROLLER,
    ),
    ("protocols/network/core/src/owner.rs", BY_PUMP),
    ("portable/memory/hand-over/src/waking", CORRECT),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/dma/receive",
        BY_RECEIVE,
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers/coex",
        BY_RECEIVE,
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers/interrupt",
        BY_RECEIVE,
    ),
    ("soc/espressif/esp32s31/hal/src/radio/coex", BY_RECEIVE),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/dma/",
        BY_TRANSMIT,
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers/",
        BY_TRANSMIT,
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/init",
        BY_RADIO_LIFE,
    ),
    ("soc/espressif/esp32s31/hal/src/radio/domain", BY_PHY_OWNER),
    ("soc/espressif/esp32s31/hal/src/radio/phy/", BY_PHY_OWNER),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller",
        BY_PUMP,
    ),
    ("soc/espressif/esp32s31/hal/src/system/cores", BY_PUMP),
    (
        "soc/espressif/esp32s31/hal/src/system/boot",
        BY_UNOWNED_ROWS,
    ),
    ("soc/espressif/esp32s31/hal", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/radio/phy", BY_PHY_PROGRAMS),
    ("soc/espressif/family/radio/phy", BY_PHY_PROGRAMS),
    ("protocols/radio/contracts/installation", BY_PHY_OWNER),
    ("soc/espressif/family/radio/coex", BY_RECEIVE),
    ("protocols/radio/contracts/coex", BY_RECEIVE),
    ("soc/espressif/family/interrupt-table", BY_PUMP),
    ("soc/espressif/family/platform/executor", BY_PUMP),
    ("soc/espressif/family/platform/runtime", BY_EXCEPTION_PATH),
    ("soc/espressif/esp32s31/composition/src/sampler", BY_PUMP),
    ("soc/espressif/esp32s31/composition", BY_EXCEPTION_PATH),
    ("soc/espressif/family/platform/bootstrap", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/bootstrap", BY_UNOWNED_ROWS),
    ("soc/espressif/family/contracts/layout", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/platform/layout", BY_UNOWNED_ROWS),
    ("soc/espressif/family/boot", BY_UNOWNED_ROWS),
    ("soc/espressif/family/drivers/", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/aes", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/ecc", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/cpu-clock", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/psram", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/brownout", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/cache", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/drivers/lp-clocks", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/ip/", BY_UNOWNED_ROWS),
    ("hil/scenarios/aes", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/knowledge", BY_UNOWNED_ROWS),
    ("soc/espressif/esp32s31/entry", BY_PUMP),
    ("soc/espressif/family/entry", BY_PUMP),
    ("oer/", BY_PUMP),
    ("protocols/network/runtime", BY_PUMP),
    ("protocols/network/testing", BY_PUMP),
    ("protocols/ieee80211/core/arbiter", BY_CONTROLLER),
    ("protocols/ieee80211/core/roles", BY_CONTROLLER),
    ("protocols/ieee80211/core/datapath", BY_CONTROLLER),
    ("protocols/ieee80211/testing", BY_CONFORMANCE),
    ("hil/probes/", BY_PROBE),
    ("portable/memory", BY_TRANSMIT),
    ("portable/time/values", BY_PUMP),
    ("portable/machine/riscv", BY_UNOWNED_ROWS),
    ("portable/records/diagnostics", BY_UNOWNED_ROWS),
    ("portable/records/trace", BY_UNOWNED_ROWS),
    ("portable/values/wire", BY_UNOWNED_ROWS),
    ("portable/memory/waker", BY_UNOWNED_ROWS),
    ("protocols/radio/regulatory", BY_UNOWNED_ROWS),
    ("protocols/ieee80211/wire/", BY_FINAL_CRATES),
    ("protocols/ieee80211/core/upper-mac/", BY_FINAL_CRATES),
    ("protocols/ieee80211/core/security/rsn/", BY_FINAL_CRATES),
    ("protocols/ieee80211/contracts/lower-mac/", BY_FINAL_CRATES),
    ("protocols/network/wire/", BY_FINAL_CRATES),
    ("protocols/network/core/", BY_FINAL_CRATES),
    ("protocols/network/contracts/ethernet/", BY_FINAL_CRATES),
    ("protocols/hil/", BY_FINAL_CRATES),
    (
        "soc/espressif/family/radio/ieee80211/policy/",
        BY_FINAL_CRATES,
    ),
    ("build/chip/facts/", BY_FINAL_CRATES),
];

/// The step that removes a list's entry in `file`.
fn remover(file: &str) -> &'static str {
    STEP_BY_PLACE
        .iter()
        .find(|(place, _)| file.starts_with(place))
        .map_or(NO_STEP, |(_, step)| step)
}

/// What the printed lists write for `file`'s remover.
fn remover_name(file: &str) -> &'static str {
    [
        ("BY_FINAL_CRATES", BY_FINAL_CRATES),
        ("BY_TYPES", BY_TYPES),
        ("BY_PHY_OWNER", BY_PHY_OWNER),
        ("BY_RECEIVE", BY_RECEIVE),
        ("BY_TRANSMIT", BY_TRANSMIT),
        ("BY_RADIO_LIFE", BY_RADIO_LIFE),
        ("BY_CONFORMANCE", BY_CONFORMANCE),
        ("BY_CONTROLLER", BY_CONTROLLER),
        ("BY_PUMP", BY_PUMP),
        ("BY_EXCEPTION_PATH", BY_EXCEPTION_PATH),
        ("BY_PHY_PROGRAMS", BY_PHY_PROGRAMS),
        ("BY_FIELD_KINDS", BY_FIELD_KINDS),
        ("BY_UNOWNED_ROWS", BY_UNOWNED_ROWS),
        ("BY_PROBE", BY_PROBE),
        ("CORRECT", CORRECT),
    ]
    .iter()
    .find(|(_, text)| *text == remover(file))
    .map_or("NO_STEP", |(name, _)| name)
}

/// A place no step of the plan names: the plan is changed first.
const NO_STEP: &str = "no step: name it in the plan";

/// S1: places claimed at run time in the entry (`try_take`,
/// `try_init`, `try_uninit`, an option's `take()` answered by a refusal), by
/// file with their count. The list only shrinks.
const CLAIMS: &[(&str, usize, &str)] = &[("soc/espressif/esp32s31/entry/src/lib.rs", 1, BY_PUMP)];
/// S3: error types that name the caller's state (an enum named `…Error`,
/// `…Refused`, `…Refusal`, `…Failure`, `…Fault` or `…Unavailable` with a
/// variant `Already…`, `Not…` of a state, `Running`, `Stopped`, `Closed`,
/// `Open` or `Active`), by file with their count of such variants. The list
/// only shrinks.
const ERROR_STATES: &[(&str, usize, &str)] = &[
    ("soc/espressif/esp32s31/entry/src/lib.rs", 1, BY_PUMP),
    ("soc/espressif/esp32s31/hal/src/system/cores.rs", 2, BY_PUMP),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs",
        1,
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/commands.rs",
        1,
        BY_CONTROLLER,
    ),
    ("protocols/network/runtime/src/local.rs", 1, BY_PUMP),
    ("protocols/network/runtime/src/socket.rs", 1, BY_PUMP),
];
/// S4: statuses that hold a failure and are no outcome (an enum named
/// `…Step`, `…Phase`, `…State`, `…Progress`, `…Poll`, `…Collected` or
/// `…Selection` with a failure among its variants), by file with their
/// count of failure variants. The list only shrinks.
const STATUS_FAILURES: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/family/platform/executor/src/observation/timer.rs",
        1,
        BY_PUMP,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/ftm.rs",
        1,
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/join/association.rs",
        1,
        BY_CONTROLLER,
    ),
];
/// S5: results dropped or replaced (a statement `.ok();`, an
/// `unwrap_or_default()`, an `unwrap_or_else(|_| …)`), by file with their
/// count. The list only shrinks; each site is read by the inventory.
const DROPPED_RESULTS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/composition/src/exception.rs",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/startup.rs",
        3,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/runtime/src/panic.rs",
        2,
        BY_EXCEPTION_PATH,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs",
        2,
        BY_CONTROLLER,
    ),
    ("protocols/network/runtime/src/service.rs", 1, BY_PUMP),
];
/// S5: values bound to a name that says they are unused (`let _name = …;`),
/// by file and name with their count, so a rename is a new entry. A dropped
/// result names the step that writes its code last; a correct binding says
/// what it holds. The list only shrinks.
const NAMED_DISCARDS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/entry/src/lib.rs::_hart1",
        1,
        BY_PUMP,
    ),
    ("soc/espressif/esp32s31/entry/src/lib.rs::_note", 1, BY_PUMP),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers/he/ofdma.rs::_initial",
        1,
        "correct: the vendor's separate first read of the word, kept for its effect (the method's SOURCE)",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs::_clock",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs::_held_or_written",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs::_index",
        1,
        "correct: evaluates the const proof that the line's byte lies in the CLIC",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs::_installed",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/executor/src/level/place.rs::_installed",
        1,
        "correct: the bind is the place's one by its contract, so the end's sender finds its cell empty",
    ),
    (
        "soc/espressif/family/platform/executor/src/level/place.rs::_sent",
        1,
        "correct: the entry alone borrows the end's sender, one entry at a time",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs::_published",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/port.rs::_unmade",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs::_committed",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs::_observed",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs::_reported",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs::_written",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/composition/src/reset_causes.rs::_reported",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/composition/src/sampler.rs::_stale",
        1,
        "correct: the observation of an interrupt from before the timer's program: acknowledging it is the effect",
    ),
    (
        "soc/espressif/family/drivers/usb-serial-jtag/src/ownership.rs::_dropped",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/executor/src/peer.rs::_pended",
        2,
        "correct: whether this raise pended: a fact raised already is pended already, so the wake holds either way",
    ),
    (
        "soc/espressif/family/platform/executor/src/peer/liveness.rs::_changed",
        1,
        "correct: the mark is cleared before the scan, which reads every seat whether it was set or not",
    ),
    (
        "soc/espressif/family/platform/executor/src/peer/obligation.rs::_held",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/router.rs::_consumed",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/signal.rs::_pended",
        1,
        "correct: whether this raise pended: a fact raised already is pended already, so the wake holds either way",
    ),
    (
        "soc/espressif/family/interrupt-table/src/signal.rs::_registered",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/runtime/src/fatal.rs::_committed",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/panic.rs::_committed",
        3,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/panic.rs::_reported",
        2,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs::_never",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/trap.rs::_committed",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/radio/ieee80211/policy/src/rate_selection.rs::_unavailable",
        1,
        BY_CONTROLLER,
    ),
    (
        "portable/memory/placement/src/context_cell.rs::_borrow",
        1,
        "correct: a guard held to the end of its scope: it clears the borrow flag",
    ),
    (
        "portable/machine/riscv/src/instructions.rs::_restore",
        1,
        "correct: a guard held to the end of its scope: it restores the interrupt enable",
    ),
    (
        "protocols/ieee80211/runtime/src/installation.rs::_released",
        1,
        BY_RADIO_LIFE,
    ),
    ("protocols/network/runtime/src/device.rs::_room", 1, BY_PUMP),
    (
        "protocols/network/runtime/src/service.rs::_first",
        1,
        "correct: which of the two waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/service.rs::_ready",
        1,
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::_room_is_proven",
        2,
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::_settled",
        1,
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::_socket_closed",
        1,
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/socket.rs::_any",
        2,
        "correct: which of the waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/socket.rs::_either",
        1,
        "correct: which of the waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/socket.rs::_first_use",
        1,
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/socket/lent.rs::_any",
        1,
        "correct: which of the waits ended first: what waits is read after it",
    ),
];
/// S6: memory kept out of its owner and quarantines by name
/// (`ManuallyDrop`, `mem::forget`, `Box::leak`, a name `Poison…`,
/// `Quarantin…`, `ResetRequired…`, `Unfinished…`), mentions by file. The
/// list only shrinks.
const KEPT_OUT: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/family/platform/executor/src/executor.rs",
        2,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/fault.rs",
        4,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/given.rs",
        1,
        "correct: the handle's one word, spent by the take that gives its start to the caller; nothing is kept",
    ),
    (
        "soc/espressif/family/platform/executor/src/time_driver.rs",
        4,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/binding.rs",
        9,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/router.rs",
        4,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/signal.rs",
        7,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/runtime/src/interrupts.rs",
        2,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/retained_fault.rs",
        1,
        BY_EXCEPTION_PATH,
    ),
];
/// S7: compatibility layers (`#[serde(default)]`, `#[serde(alias)]`,
/// `#[deprecated]`, a renamed re-export `pub use … as …`), by file with
/// their count. The list only shrinks.
const COMPATIBILITY: &[(&str, usize, &str)] = &[
    ("soc/espressif/esp32s31/entry/src/console.rs", 1, BY_PUMP),
    ("soc/espressif/esp32s31/entry/src/cpu.rs", 1, BY_PUMP),
    ("soc/espressif/esp32s31/entry/src/lib.rs", 2, BY_PUMP),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/lib.rs",
        1,
        BY_PHY_PROGRAMS,
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/tracking.rs",
        1,
        BY_PHY_PROGRAMS,
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        3,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/contracts/layout/src/statics.rs",
        1,
        "correct: what the statics' macros name in their caller",
    ),
    ("oer/src/print.rs", 1, BY_PUMP),
];
/// S8b: byte conversions and indexing of bytes by name in the protocol
/// packages, the `wire` crates among them, by file with their count: an
/// air format reaches its bytes by hand only through these, and only
/// `oer-portable-values-wire` may. It misses an index
/// of a slice of bytes named otherwise. The list only shrinks.
const RAW_BYTES: &[(&str, usize, &str)] = &[
    (
        "protocols/ieee80211/core/security/rsn/src/sa_query.rs",
        1,
        "correct: four random octets are one number, reduced to an identifier; no format",
    ),
    (
        "protocols/network/wire/src/checksum.rs",
        2,
        "correct: the sum's words are numbers made of two octets, not a format (RFC 1071, 1)",
    ),
];

/// The hits of a scan against its list: a new file, a grown count and an
/// entry whose file has no hits all fail.
fn scan_differences(hits: &[(String, String)], list: &[(&str, usize, &str)]) -> Vec<String> {
    let known = list
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    count_differences(&by_file(hits), &known)
}

fn assert_scan(hits: &[(String, String)], list: &[(&str, usize, &str)]) {
    let differences = scan_differences(hits, list);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

const NO_ATTRIBUTE: &AttributeFinder = &|_| None;

#[test]
fn places_claimed_at_run_time_are_listed_and_only_shrink() {
    assert_scan(&scan_hits(&claims_scope, &claim_at, NO_ATTRIBUTE), CLAIMS);
}

#[test]
fn error_types_that_name_the_callers_state_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &error_state_at, NO_ATTRIBUTE),
        ERROR_STATES,
    );
}

#[test]
fn statuses_that_hold_a_failure_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &status_failure_at, NO_ATTRIBUTE),
        STATUS_FAILURES,
    );
}

#[test]
fn results_dropped_or_replaced_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &dropped_result_at, NO_ATTRIBUTE),
        DROPPED_RESULTS,
    );
}

#[test]
fn named_discards_are_listed_and_only_shrink() {
    assert_scan(&named_discards(), NAMED_DISCARDS);
}

#[test]
fn memory_kept_out_and_quarantines_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &kept_out_at, NO_ATTRIBUTE),
        KEPT_OUT,
    );
}

#[test]
fn raw_byte_access_in_protocols_is_listed_and_only_shrinks() {
    assert_scan(
        &scan_hits(&protocol_code, &raw_bytes_at, NO_ATTRIBUTE),
        RAW_BYTES,
    );
}

#[test]
fn compatibility_layers_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &compatibility_at, &compatibility_attribute),
        COMPATIBILITY,
    );
}

/// Every entry of the lists names what removes it, and the scan's
/// differences name each kind.
#[test]
fn the_rule_lists_name_their_removers() {
    for list in [
        CLAIMS,
        ERROR_STATES,
        STATUS_FAILURES,
        DROPPED_RESULTS,
        NAMED_DISCARDS,
        KEPT_OUT,
        COMPATIBILITY,
        RAW_BYTES,
        HIDDEN_FLAGS,
        HIDDEN_BOOL_PARAMETERS,
    ] {
        for (entry, _, remover) in list {
            assert!(!remover.is_empty(), "{entry}");
        }
    }
    for (entry, remover) in OPTION_SLOTS {
        assert!(!remover.is_empty(), "{entry}");
    }
    let hits = [
        ("a.rs".to_owned(), "x".to_owned()),
        ("b.rs".to_owned(), "y".to_owned()),
    ];
    assert_eq!(
        scan_differences(&hits, &[("a.rs", 2, NO_STEP), ("c.rs", 1, NO_STEP)]),
        [
            "lower the entry: a.rs (2 -> 1)",
            "new: b.rs (1)",
            "gone, drop the entry: c.rs"
        ]
    );
}

/// A named discard is found by its form, and a renamed one is not the entry
/// it was.
#[test]
fn a_named_discard_is_found_and_a_rename_is_a_new_one() {
    let found = |source: &str| {
        let fs = tree(&[("lib.rs", source)]);
        let mut hits = Vec::new();
        walk_file(&fs, &Path::new(TREE).join("lib.rs"), &mut |_: &Path,
                                                              seen: Seen<
            '_,
        >| {
            if let Seen::Token(tokens, at) = seen
                && let Some(name) = named_discard_at(tokens, at)
            {
                hits.push((format!("lib.rs::{name}"), name));
            }
        });
        hits
    };
    let names = |source: &str| {
        found(source)
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(
            "fn f() -> R {
                let _fits = list.push(1);
                let mut _guard = lock();
                let _typed: Result<u8, E> = made();
                let _asked = made()?.then();
                let _block = { made()? };
                if ready { let _inner = made(); }
                let _up = made()?;
                let _ = made();
                let _late;
                let kept = made();
                let (_one, two) = made();
            }
            #[cfg(test)]
            mod tests { fn t() { let _fits = made(); } }"
        ),
        ["_fits", "_guard", "_typed", "_asked", "_block", "_inner"]
    );
    let list = [("lib.rs::_fits", 1, NO_STEP)];
    let before = found("fn f() { let _fits = list.push(1); }");
    assert!(scan_differences(&before, &list).is_empty());
    let renamed = found("fn f() { let _room = list.push(1); }");
    assert_eq!(
        scan_differences(&renamed, &list),
        [
            "new: lib.rs::_room (1)",
            "gone, drop the entry: lib.rs::_fits"
        ]
    );
}

/// The finders take their shapes in production code and skip what tests
/// hold.
#[test]
fn the_rule_scans_find_their_shapes_and_skip_tests() {
    let fs = Memory::new();
    let source = Path::new(TREE).join("lib.rs");
    fs.put(
        &source,
        br#"
pub enum StartError { AlreadyRunning, NotStarted, Device }
pub enum PollStep { Done, Failed }
pub enum Quiet { Running }
pub use inner::Thing as Other;
pub use oer_soc_espressif_esp32s31_pac::wifi_mac::dictionaries::Interface as MacInterface;
#[serde(default)]
pub struct Config { #[deprecated] old: u8 }
fn f(cell: &mut Option<u8>, r: Result<u8, ()>) -> Result<u8, ()> {
    let _claimed = place.try_take();
    let value = cell.take().ok_or(())?;
    r.ok();
    let _ = r.unwrap_or_default();
    let _ = r.unwrap_or_else(|_| 0);
    let _kept = core::mem::ManuallyDrop::new(value);
    let _gone = Box::leak(Box::new(1));
    let _word = Field::from_bits(value).bits();
    let _wide = u16::from_le_bytes([payload[0], value]);
    Ok(value)
}
fn g<'frame>(frame: &'frame [u8]) -> u8 { frame[1] }
#[cfg(test)]
mod tests {
    pub enum TestError { AlreadyRunning }
    fn t(r: Result<u8, ()>) { r.ok(); }
}
"#,
    )
    .expect("source");
    let mut found = BTreeMap::<&str, Vec<String>>::new();
    let finders: [(&str, &Finder); 7] = [
        ("claims", &claim_at),
        ("errors", &error_state_at),
        ("statuses", &status_failure_at),
        ("dropped", &dropped_result_at),
        ("kept", &kept_out_at),
        ("compatibility", &compatibility_at),
        ("bytes", &raw_bytes_at),
    ];
    walk_file(&fs, &source, &mut |_: &Path, seen: Seen<'_>| match seen {
        Seen::Token(tokens, at) => {
            for (name, find) in &finders {
                if let Some(hit) = find(tokens, at) {
                    found.entry(name).or_default().push(hit);
                }
            }
        }
        Seen::Attribute(attribute) => {
            if let Some(hit) = compatibility_attribute(attribute) {
                found.entry("compatibility").or_default().push(hit);
            }
        }
        Seen::Unreadable => panic!("readable"),
    });
    assert_eq!(found["claims"], ["try_take", "take refused"]);
    assert_eq!(found["errors"], ["StartError: AlreadyRunning NotStarted"]);
    assert_eq!(found["statuses"], ["PollStep: Failed"]);
    assert_eq!(
        found["dropped"],
        [".ok();", "unwrap_or_default", "unwrap_or_else(|_|"]
    );
    assert_eq!(found["kept"], ["ManuallyDrop", "leak"]);
    assert_eq!(
        found["compatibility"],
        ["pub use … as", "serde(default)", "deprecated"]
    );
    assert_eq!(found["bytes"], ["from_le_bytes", "index", "index"]);
}

#[test]
#[ignore = "prints the T8c lists from the scans' hits"]
fn t8c_print() {
    let none: &AttributeFinder = &|_| None;
    let scans: [Scan<'_>; 7] = [
        ("CLAIMS", &claims_scope, &claim_at, none),
        ("ERROR_STATES", &product_code, &error_state_at, none),
        ("STATUS_FAILURES", &product_code, &status_failure_at, none),
        ("DROPPED_RESULTS", &product_code, &dropped_result_at, none),
        ("KEPT_OUT", &product_code, &kept_out_at, none),
        (
            "COMPATIBILITY",
            &product_code,
            &compatibility_at,
            &compatibility_attribute,
        ),
        ("RAW_BYTES", &protocol_code, &raw_bytes_at, none),
    ];
    for (name, select, find, attribute) in scans {
        let hits = scan_hits(select, find, attribute);
        std::println!("const {name}: &[(&str, usize, &str)] = &[");
        for (file, count) in by_file(&hits) {
            std::println!("    (\"{file}\", {count}, {}),", remover_name(&file));
        }
        std::println!("];");
    }
    std::println!("const NAMED_DISCARDS: &[(&str, usize, &str)] = &[");
    for (entry, count) in by_file(&named_discards()) {
        std::println!("    (\"{entry}\", {count}, {}),", remover_name(&entry));
    }
    std::println!("];");
}

// ---- K0: a state is a sum, and one function calls a port's transition -----

/// K0's packages: the protocols, the Wi-Fi radio crates, the applications'
/// entries and `oer`, but testing packages and models.
fn state_code(path: &str) -> bool {
    let wifi = path.starts_with("soc/") && path.contains("/radio/ieee80211");
    let entry = path.starts_with("soc/") && path.ends_with("/entry");
    (path.starts_with("protocols/") || wifi || entry || path == "oer")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// The parts of `tokens` between top-level commas, the angle brackets of a
/// type counted (an arrow's `>` is not one).
fn comma_parts(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    let mut parts = Vec::new();
    let mut depth = 0_i32;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        if let TokenTree::Punct(punct) = token {
            let arrow = index
                .checked_sub(1)
                .is_some_and(|before| punct_at(tokens, before, '-'));
            match punct.as_char() {
                '<' => depth += 1,
                '>' if !arrow => depth -= 1,
                ',' if depth == 0 => {
                    parts.extend(tokens.get(start..index));
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    if start < tokens.len() {
        parts.extend(tokens.get(start..));
    }
    parts
}

/// The attributes and the visibility at the start of a field, a variant or
/// a parameter, passed over: the index after them.
fn past_attributes(part: &[TokenTree]) -> usize {
    let mut at = 0;
    loop {
        match part.get(at) {
            Some(TokenTree::Punct(hash)) if hash.as_char() == '#' => at += 2,
            Some(TokenTree::Ident(word)) if word == "pub" || word == "mut" => {
                at += 1;
                if group_at(part, at, Delimiter::Parenthesis).is_some() {
                    at += 1;
                }
            }
            _ => return at,
        }
    }
}

/// A named field or a parameter: its name and its type's tokens.
fn named_part(part: &[TokenTree]) -> Option<(String, &[TokenTree])> {
    let at = past_attributes(part);
    let name = ident_at(part, at)?;
    (punct_at(part, at + 1, ':') && !punct_at(part, at + 2, ':'))
        .then(|| (name, part.get(at + 2..).unwrap_or(&[])))
}

/// Whether a type's tokens are `bool`, the one spelling the lints count.
fn is_bool(ty: &[TokenTree]) -> bool {
    matches!(ty, [TokenTree::Ident(word)] if word == "bool")
}

/// Whether a type's tokens mention `bool` anywhere but as a function's
/// result (after `->`): `bool`, `Option<bool>`, `Cell<bool>`, `[bool; N]`,
/// a tuple with one. Groups are searched.
fn mentions_bool(ty: &[TokenTree]) -> bool {
    let mut depth = 0_i32;
    let mut skip_from: Option<i32> = None;
    for (index, token) in ty.iter().enumerate() {
        match token {
            TokenTree::Punct(punct) => {
                let arrow = index
                    .checked_sub(1)
                    .is_some_and(|before| punct_at(ty, before, '-'));
                match punct.as_char() {
                    '>' if arrow => {
                        skip_from.get_or_insert(depth);
                    }
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if skip_from.is_some_and(|from| depth < from) {
                            skip_from = None;
                        }
                    }
                    ',' if skip_from == Some(depth) => skip_from = None,
                    _ => {}
                }
            }
            _ if skip_from.is_some() => {}
            TokenTree::Ident(word) if word == "bool" => return true,
            TokenTree::Group(group)
                if mentions_bool(&group.stream().into_iter().collect::<Vec<_>>()) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether a type's tokens are an `Option<…>`.
fn is_option(ty: &[TokenTree]) -> bool {
    let words = ty
        .iter()
        .take_while(|token| !matches!(token, TokenTree::Punct(punct) if punct.as_char() == '<'))
        .filter_map(|token| match token {
            TokenTree::Ident(word) => Some(word.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    words.last().is_some_and(|word| word == "Option")
        && ty
            .iter()
            .any(|token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == '<'))
}

/// The item named after the keyword `keyword` at `at`, and its first group
/// after its name and generics, before a `;` or a body of another kind.
fn item_group<'t>(
    tokens: &'t [TokenTree],
    at: usize,
    keyword: &str,
) -> Option<(String, &'t proc_macro2::Group)> {
    if ident_at(tokens, at)? != keyword {
        return None;
    }
    let name = ident_at(tokens, at + 1)?;
    let mut index = at + 2;
    while let Some(token) = tokens.get(index) {
        match token {
            TokenTree::Group(group)
                if matches!(group.delimiter(), Delimiter::Brace | Delimiter::Parenthesis) =>
            {
                return Some((name, group));
            }
            TokenTree::Punct(punct) if punct.as_char() == ';' => return None,
            _ => index += 1,
        }
    }
    None
}

/// The fields of a body (a struct's or a variant's), named or not: each
/// with its name (`0`, `1`, … for a tuple's) and its type.
fn body_fields(body: &proc_macro2::Group) -> Vec<(String, Vec<TokenTree>)> {
    let tokens = body.stream().into_iter().collect::<Vec<_>>();
    comma_parts(&tokens)
        .into_iter()
        .enumerate()
        .filter_map(|(index, part)| match body.delimiter() {
            Delimiter::Brace => named_part(part).map(|(name, ty)| (name, ty.to_vec())),
            _ => Some((
                index.to_string(),
                part.get(past_attributes(part)..)?.to_vec(),
            )),
        })
        .collect()
}

/// A struct's name and its fields.
type Fields = (String, Vec<(String, Vec<TokenTree>)>);

/// The fields of the struct at `at`, named or a tuple's.
fn struct_fields(tokens: &[TokenTree], at: usize) -> Option<Fields> {
    let (name, body) = item_group(tokens, at, "struct")?;
    Some((name, body_fields(body)))
}

/// The number of a body's flags (fields whose type mentions `bool`), when
/// no lint sees them: two or more, and at most one a plain `bool`
/// (`struct_excessive_bools` counts plain `bool` fields of a struct, and
/// sees no enum's variant).
/// The body whose flags are counted: a struct's, whose plain `bool` fields
/// the lint counts, or an enum variant's, which it does not see.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    Struct,
    Variant,
}

fn unseen_flags(fields: &[(String, Vec<TokenTree>)], body: Body) -> Option<usize> {
    let flags = fields.iter().filter(|(_, ty)| mentions_bool(ty)).count();
    let plain = fields.iter().filter(|(_, ty)| is_bool(ty)).count();
    (flags >= 2 && !(body == Body::Struct && plain >= 2)).then_some(flags)
}

/// `STATE_FLAGS`: what `struct_excessive_bools` does not see of a state kept
/// as flags: a struct's or an enum variant's fields that mention `bool`,
/// two or more, as `Name N` or `Enum::Variant N`.
fn state_flags_at(tokens: &[TokenTree], at: usize) -> Vec<String> {
    if let Some((name, fields)) = struct_fields(tokens, at) {
        return unseen_flags(&fields, Body::Struct)
            .map(|flags| std::format!("{name} {flags}"))
            .into_iter()
            .collect();
    }
    let Some((name, body)) = item_group(tokens, at, "enum") else {
        return Vec::new();
    };
    let variants = body.stream().into_iter().collect::<Vec<_>>();
    comma_parts(&variants)
        .into_iter()
        .filter_map(|variant| {
            let at = past_attributes(variant);
            let variant_name = ident_at(variant, at)?;
            let fields = match variant.get(at + 1) {
                Some(TokenTree::Group(group)) => body_fields(group),
                _ => return None,
            };
            unseen_flags(&fields, Body::Variant)
                .map(|flags| std::format!("{name}::{variant_name} {flags}"))
        })
        .collect()
}

/// `BOOL_PARAMETERS`: what `fn_params_excessive_bools` does not see of a
/// parameter that selects behaviour: one whose type mentions `bool` but is
/// not a plain `bool`, as `name N`.
fn bool_parameter_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, parameters) = item_group(tokens, at, "fn")?;
    if parameters.delimiter() != Delimiter::Parenthesis {
        return None;
    }
    let parameters = parameters.stream().into_iter().collect::<Vec<_>>();
    let unseen = comma_parts(&parameters)
        .into_iter()
        .filter_map(named_part)
        .filter(|(_, ty)| mentions_bool(ty) && !is_bool(ty))
        .count();
    (unseen > 0).then(|| std::format!("{name} {unseen}"))
}

/// `bool_parameter_at`, as the counted scans read it.
fn bool_parameters_at(tokens: &[TokenTree], at: usize) -> Vec<String> {
    bool_parameter_at(tokens, at).into_iter().collect()
}

/// What a slot's use at `at` does to the field it names: `.field.take()`,
/// `.replace(…)`, `.insert(…)`, `.get_or_insert…`; any assignment
/// `.field = …`; and `&mut ….field`, what `mem::take`, `mem::replace` and an
/// alias go through.
fn slot_use_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if punct_at(tokens, at, '&') && ident_at(tokens, at + 1).is_some_and(|word| word == "mut") {
        // The place borrowed: its last field.
        let mut index = at + 2;
        let mut field = None;
        while ident_at(tokens, index).is_some() {
            if punct_at(tokens, index + 1, '.') {
                index += 2;
                field = ident_at(tokens, index).or(field);
            } else {
                break;
            }
        }
        return field;
    }
    if !punct_at(tokens, at, '.') {
        return None;
    }
    let field = ident_at(tokens, at + 1)?;
    if punct_at(tokens, at + 2, '.') {
        let method = ident_at(tokens, at + 3)?;
        let fills = ["take", "replace", "insert"].contains(&method.as_str())
            || method.starts_with("get_or_insert");
        return (fills && group_at(tokens, at + 4, Delimiter::Parenthesis).is_some())
            .then_some(field);
    }
    let assigns = matches!(
        tokens.get(at + 2),
        Some(TokenTree::Punct(equals)) if equals.as_char() == '='
            && equals.spacing() == proc_macro2::Spacing::Alone
    );
    assigns.then_some(field)
}

/// The production code of the packages `select` takes, by crate: what
/// `find` reports of each token, with its file below the root.
fn crate_hits(select: &Select, find: &Finder) -> Vec<Vec<(String, String)>> {
    let root = root();
    let mut crates = Vec::new();
    for (path, manifest) in packages(&root) {
        if !select(&path) {
            continue;
        }
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            let mut hits = Vec::new();
            walk_crate_root(&Host, &crate_root, &mut |file: &Path, seen: Seen<'_>| {
                let file = file.strip_prefix(&root).map_or_else(
                    |_| file.display().to_string(),
                    |file| file.display().to_string(),
                );
                if let Seen::Token(tokens, at) = seen
                    && let Some(what) = find(tokens, at)
                {
                    hits.push((file, what));
                }
            });
            crates.push(hits);
        }
    }
    crates
}

/// `OPTION_SLOTS`: an `Option` field its own crate fills, takes, assigns or
/// borrows `&mut`, as `file::Struct.field`.
fn option_slots(select: &Select) -> BTreeSet<String> {
    let fields: &Finder = &|tokens, at| {
        let (name, fields) = struct_fields(tokens, at)?;
        let options = fields
            .iter()
            .filter(|(_, ty)| is_option(ty))
            .map(|(field, _)| field.as_str())
            .collect::<Vec<_>>();
        (!options.is_empty()).then(|| std::format!("{name} {}", options.join(" ")))
    };
    let uses: &Finder = &|tokens, at| slot_use_at(tokens, at).map(|field| std::format!(".{field}"));
    let both: &Finder = &|tokens, at| fields(tokens, at).or_else(|| uses(tokens, at));
    let mut slots = BTreeSet::new();
    for hits in crate_hits(select, both) {
        let used = hits
            .iter()
            .filter_map(|(_, what)| what.strip_prefix('.'))
            .collect::<BTreeSet<_>>();
        for (file, what) in &hits {
            let mut words = what.split(' ');
            let Some(name) = words.next().filter(|name| !name.starts_with('.')) else {
                continue;
            };
            for field in words.filter(|field| used.contains(field)) {
                slots.insert(std::format!("{file}::{name}.{field}"));
            }
        }
    }
    slots
}

/// The hits of a finder that reports `name N`, as `file::name` repeated `N`
/// times: a list of paths with their counts, where a path gaining one
/// fails as a file gaining a hit does.
fn counted_paths(
    select: &Select,
    find: fn(&[TokenTree], usize) -> Vec<String>,
) -> Vec<(String, String)> {
    let finder: &Finder = &move |tokens, at| {
        let found = find(tokens, at);
        (!found.is_empty()).then(|| found.join("\n"))
    };
    let mut hits = Vec::new();
    for (file, found) in scan_hits(select, finder, NO_ATTRIBUTE) {
        for entry in found.lines() {
            let Some((name, count)) = entry.rsplit_once(' ') else {
                continue;
            };
            for _ in 0..count.parse::<usize>().unwrap_or(1) {
                hits.push((std::format!("{file}::{name}"), String::new()));
            }
        }
    }
    hits
}

/// The paths of a scan against its list: a new one and an entry with no
/// hit both fail.
fn assert_paths(found: &BTreeSet<String>, list: &[(&str, &str)]) {
    let listed = list.iter().map(|(path, _)| *path).collect::<BTreeSet<_>>();
    let new = found
        .iter()
        .filter(|path| !listed.contains(path.as_str()))
        .map(|path| std::format!("new: {path}"));
    let gone = listed
        .iter()
        .filter(|path| !found.contains(**path))
        .map(|path| std::format!("gone, remove its entry: {path}"));
    let differences = new.chain(gone).collect::<Vec<_>>();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The two lints of the rule, spelled so that this file names neither.
fn bool_lints() -> [String; 2] {
    [
        ["struct", "_excessive_bools"].concat(),
        ["fn_params", "_excessive_bools"].concat(),
    ]
}

/// The lints an attribute must not name: the two, and the one group of
/// Clippy that holds them (`clippy-driver rustc -W help`, its lint groups:
/// `clippy::pedantic` alone).
fn bool_lint_names() -> [String; 3] {
    let [structs, parameters] = bool_lints();
    [
        std::format!("clippy::{structs}"),
        std::format!("clippy::{parameters}"),
        ["clippy::", "pedantic"].concat(),
    ]
}

/// Whether `source` holds an `allow`, `expect` or `warn` of one of the two
/// lints or of their group, an attribute's or a `cfg_attr`'s, of an item or
/// of a crate: each switches the denied lint off or lowers it.
fn silences_a_bool_lint(source: &str) -> bool {
    let names = bool_lint_names();
    ["allow(", "expect(", "warn("].iter().any(|attribute| {
        source.match_indices(attribute).any(|(at, _)| {
            let inside = source
                .get(at..)
                .and_then(|rest| rest.split(')').next())
                .unwrap_or("");
            names.iter().any(|name| inside.contains(name.as_str()))
        })
    })
}

/// The files that build a diagnostic record from a register's whole word:
/// the one door of `record_word`, the method a `record-words` entry of the
/// register model gives a read value. A word decides nothing, so a new
/// caller fails here; the developer's tools are aside.
const RECORD_WORD_CALLERS: &[&str] = &[
    // The active state's clock power word, for the PHY's power records.
    "soc/espressif/esp32s31/ip/pmu/block/src/active.rs",
    "soc/espressif/esp32s31/hal/src/power/platform.rs",
    "soc/espressif/esp32s31/hal/src/radio/phy/power_words.rs",
    // The sensor's SAR power word for the pair's snapshots.
    "soc/espressif/esp32s31/hal/src/peripherals/temperature_sensor.rs",
    "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs",
    // The radio pair's cold snapshot keeps the console's words as received
    // (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`).
    "hil/probes/esp32s31-case-c-sender/src/pair.rs",
    "hil/probes/esp32s31-rx-ring/src/../../esp32s31-case-c-sender/src/pair.rs",
    // The transmit queues' probe keeps each queue's words as they lie
    // (tasks/714).
    "hil/probes/esp32s31-case-c-sender/src/image/queues.rs",
    // The flash reset probe keeps the flash controllers' words before and
    // after the reset (tasks/711, Q-C3).
    "hil/probes/esp32s31-flash-reset/src/words.rs",
];

/// A call of `.record_word()`.
fn record_word_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let called = ident_at(tokens, at)? == "record_word"
        && group_at(tokens, at + 1, Delimiter::Parenthesis).is_some()
        && at
            .checked_sub(1)
            .is_some_and(|before| punct_at(tokens, before, '.'));
    called.then(|| "record_word".to_owned())
}

#[test]
fn a_registers_record_word_is_taken_only_where_a_record_is_built() {
    // Every package's code, tests among it; the developer's tools aside.
    let callers = scan_hits(
        &|path: &str| !on_the_developers_machine(path),
        &record_word_at,
        NO_ATTRIBUTE,
    )
    .into_iter()
    .map(|(file, _)| file)
    .collect::<BTreeSet<_>>();
    let listed = RECORD_WORD_CALLERS
        .iter()
        .map(|file| (*file).to_owned())
        .collect::<BTreeSet<_>>();
    let new = callers.difference(&listed).collect::<Vec<_>>();
    let gone = listed.difference(&callers).collect::<Vec<_>>();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new callers {new:?}; listed without a call {gone:?}"
    );
}

/// Every Rust file under `directory`, `target` and `.git` aside.
fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) {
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
        }
    }
}

/// The packages outside the two lints: the developer's machine, which reads
/// `tools/clippy.toml`.
fn outside_the_bool_lints(path: &str) -> bool {
    on_the_developers_machine(path)
}

/// The Wi-Fi path, never deferred: every package under
/// `protocols/ieee80211`, every one whose path holds `radio/ieee80211`,
/// `oer` and the entries.
fn wifi_path(path: &str) -> bool {
    path.starts_with("protocols/ieee80211/")
        || path.contains("radio/ieee80211")
        || path == "oer"
        || (path.starts_with("soc/") && path.ends_with("/entry"))
}

/// The two rules that know the applications' entries by the end of their path
/// find them, the chip's and the family's: a rename of the folder that the
/// rules did not follow would end them silently.
#[test]
fn the_rules_of_the_entries_find_them() {
    let entries = ["soc/espressif/esp32s31/entry", "soc/espressif/family/entry"];
    let packages = packages(&root());
    for rule in [state_code as fn(&str) -> bool, wifi_path] {
        let found: Vec<_> = packages
            .keys()
            .map(String::as_str)
            .filter(|path| path.starts_with("soc/") && !path.contains("/radio/") && rule(path))
            .collect();
        assert_eq!(found, entries);
    }
}

/// The packages outside the Wi-Fi path and the tools not yet clean of the
/// two lints, which expect them at their crate root with the step that
/// cleans them as the reason: each with its sites of
/// `struct_excessive_bools` and of `fn_params_excessive_bools` (one Clippy
/// run on the host, the crate root's expectation of the two lints removed,
/// the lints as warnings; code built only for the chip is not counted; a
/// record, not checked) and what cleans it. An entry leaves in the change that cleans
/// its package; none is added. The list is emptied after the stand
/// campaign.
const DEFERRED_BOOL_LINTS: &[(&str, usize, usize, &str)] = &[
    ("soc/espressif/esp32s31/hal", 14, 6, BY_FIELD_KINDS),
    (
        "soc/espressif/esp32s31/composition",
        0,
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy",
        6,
        28,
        BY_PHY_PROGRAMS,
    ),
    ("soc/espressif/family/boot", 0, 12, BY_UNOWNED_ROWS),
    ("soc/espressif/family/drivers/pmu", 1, 1, BY_UNOWNED_ROWS),
    (
        "soc/espressif/family/drivers/usb-serial-jtag",
        1,
        0,
        BY_UNOWNED_ROWS,
    ),
    ("soc/espressif/family/platform/executor", 0, 0, BY_PUMP),
    ("soc/espressif/family/interrupt-table", 0, 1, BY_PUMP),
    (
        "soc/espressif/family/platform/runtime",
        0,
        1,
        BY_EXCEPTION_PATH,
    ),
    ("soc/espressif/family/radio/phy", 0, 7, BY_PHY_PROGRAMS),
];

/// The packages whose one `bool` parameter is a bit's value: the PAC and the
/// units (the layer tests' roles `Pac` and `Unit`), whose generated value
/// forms of a one-bit field take it. Each expects `fn_params_excessive_bools`
/// in its crate root for good.
fn bit_parameters(path: &str) -> bool {
    matches!(role(path), Some(Role::Pac | Role::Unit))
}

/// Whether `file` may expect the bool lints: the crate root of a deferred
/// package, or of a package whose `bool` parameters are bits (that lint
/// alone), by `expect` and never `allow`.
fn may_expect_a_bool_lint(file: &str, source: &str) -> bool {
    let Some(package) = file
        .strip_suffix("/src/lib.rs")
        .or_else(|| file.strip_suffix("/src/main.rs"))
    else {
        return false;
    };
    let [structs, _] = bool_lints();
    let deferred = DEFERRED_BOOL_LINTS
        .iter()
        .any(|(entry, ..)| *entry == package);
    let only_parameters = bit_parameters(package) && !source.contains(structs.as_str());
    let expected_only = !["allow(", "warn("].iter().any(|attribute| {
        source.match_indices(attribute).any(|(at, _)| {
            let inside = source
                .get(at..)
                .and_then(|rest| rest.split(')').next())
                .unwrap_or("");
            bool_lint_names()
                .iter()
                .any(|name| inside.contains(name.as_str()))
        })
    });
    (deferred || only_parameters) && expected_only
}

/// The Clippy configuration a package reads, as Clippy finds it: the
/// nearest `clippy.toml` from the package's directory up to the root.
fn clippy_config_of(path: &str) -> (PathBuf, toml::Value) {
    let root = root();
    let mut directory = root.join(path);
    let file = loop {
        let candidate = directory.join("clippy.toml");
        if candidate.is_file() || directory == root {
            break candidate;
        }
        match directory.parent() {
            Some(parent) => directory = parent.to_path_buf(),
            None => break root.join("clippy.toml"),
        }
    };
    let config = read_toml(&file);
    (file, config)
}

#[test]
fn no_source_allows_or_expects_a_bool_lint() {
    let root = root();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    let silenced = files
        .into_iter()
        .filter_map(|file| {
            let source = std::fs::read_to_string(&file).ok()?;
            let relative = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .display()
                .to_string();
            (silences_a_bool_lint(&source) && !may_expect_a_bool_lint(&relative, &source))
                .then_some(relative)
        })
        .collect::<Vec<_>>();
    assert!(
        silenced.is_empty(),
        "the bool lints are silenced in:\n{}",
        silenced.join("\n")
    );
}

#[test]
fn only_a_crate_root_may_expect_a_bool_lint_and_only_for_its_reason() {
    let [structs, parameters] = bool_lints();
    let expect = |lint: &str| std::format!("#![expect(clippy::{lint}, reason = \"x\")]");
    let allow = |lint: &str| std::format!("#![allow(clippy::{lint})]");
    // A deferred package's root expects either lint.
    assert!(may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &expect(&structs)
    ));
    assert!(may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &expect(&parameters)
    ));
    // Never by `allow`, and never below the root.
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &allow(&structs)
    ));
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/model.rs",
        &expect(&structs)
    ));
    // A package whose parameters are bits expects that lint alone.
    assert!(may_expect_a_bool_lint(
        "soc/espressif/esp32s31/pac/src/lib.rs",
        &expect(&parameters)
    ));
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/esp32s31/pac/src/lib.rs",
        &expect(&structs)
    ));
    // A HAL or a driver is no exception: its parameters are not bits.
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/radio/ieee80211/receive-list/src/lib.rs",
        &expect(&parameters)
    ));
    // A package neither deferred nor of bits expects neither.
    assert!(!may_expect_a_bool_lint(
        "protocols/network/core/src/lib.rs",
        &expect(&parameters)
    ));
}

#[test]
fn a_bool_lint_silenced_by_any_spelling_is_found() {
    let [structs, parameters] = bool_lints();
    for source in [
        std::format!("#[allow(clippy::{structs})]"),
        std::format!("#[expect(clippy::{parameters}, reason = \"x\")]"),
        std::format!("#![allow(clippy::{structs})]"),
        std::format!("#[cfg_attr(test, allow(clippy::{parameters}))]"),
        std::format!("#[expect(\n    clippy::{structs},\n    reason = \"x\"\n)]"),
        std::format!("#[warn(clippy::{structs})]"),
        ["#[allow(clippy::", "pedantic)]"].concat(),
        ["#![warn(clippy::", "pedantic)]"].concat(),
    ] {
        assert!(silences_a_bool_lint(&source), "{source}");
    }
    assert!(!silences_a_bool_lint(
        "#[allow(clippy::large_enum_variant)]"
    ));
}

#[test]
fn every_clippy_config_holds_the_rules_thresholds() {
    let root = root();
    let common = read_toml(&root.join("clippy.toml"));
    let mut problems = Vec::new();
    for (path, _) in packages(&root) {
        let (file, config) = clippy_config_of(&path);
        // One threshold for every package: the tools' file never fires;
        // a package with sites left expects the lints at its root.
        let (struct_bools, fn_bools) = if outside_the_bool_lints(&path) {
            (255, 255)
        } else {
            (1, 0)
        };
        // The file the package reads keeps every common ban, wherever it
        // stands: one between the root and the package checks for each
        // package below it.
        let missing = lost_method_bans(&config, &common);
        if !missing.is_empty() {
            problems.push(std::format!(
                "{path}: {} lost common bans: {missing:?}",
                file.display()
            ));
        }
        if config
            .get("max-struct-bools")
            .and_then(toml::Value::as_integer)
            != Some(struct_bools)
        {
            problems.push(std::format!(
                "{path}: max-struct-bools is not {struct_bools} in {}",
                file.display()
            ));
        }
        if config
            .get("max-fn-params-bools")
            .and_then(toml::Value::as_integer)
            != Some(fn_bools)
        {
            problems.push(std::format!(
                "{path}: max-fn-params-bools is not {fn_bools} in {}",
                file.display()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_deferred_package_is_a_package_outside_the_wifi_path_and_the_tools() {
    let packages = packages(&root());
    let wrong = DEFERRED_BOOL_LINTS
        .iter()
        .map(|(path, ..)| *path)
        .filter(|path| {
            !packages.contains_key(*path) || wifi_path(path) || outside_the_bool_lints(path)
        })
        .collect::<Vec<_>>();
    assert!(
        wrong.is_empty(),
        "deferred, but no package, on the Wi-Fi path or a tool: {wrong:?}"
    );
}

#[test]
fn every_package_inherits_the_workspace_lints_and_no_more() {
    let wrong = packages(&root())
        .into_iter()
        .filter(|(_, manifest)| {
            let lints = manifest.get("lints").and_then(toml::Value::as_table);
            lints.is_none_or(|lints| {
                lints.len() != 1
                    || lints.get("workspace").and_then(toml::Value::as_bool) != Some(true)
            })
        })
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    assert!(
        wrong.is_empty(),
        "not `[lints] workspace = true` alone:\n{}",
        wrong.join("\n")
    );
}

/// Whether `file` is a Clippy configuration the checks would not read: a
/// `.clippy.toml`, which Clippy reads before a `clippy.toml` beside it.
fn clippy_config_hidden(file: &Path) -> bool {
    file.file_name().and_then(std::ffi::OsStr::to_str) == Some(".clippy.toml")
}

/// Whether a Cargo configuration names one of the two lints, a Clippy lint
/// or group after `-A` or `-W`, or `cap-lints`.
fn cargo_config_lowers_a_lint(source: &str) -> bool {
    let [structs, parameters] = bool_lints();
    source.contains(&structs)
        || source.contains(&parameters)
        || source.contains("cap-lints")
        || ["-A", "-W"].iter().any(|flag| {
            source.match_indices(flag).any(|(at, _)| {
                source.get(at + flag.len()..).is_some_and(|rest| {
                    rest.trim_start_matches([' ', '"', '\'', ','])
                        .starts_with("clippy::")
                })
            })
        })
}

/// Every file under `directory`, `target` and `.git` aside.
fn every_file(directory: &Path, found: &mut Vec<PathBuf>) {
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

#[test]
fn no_clippy_configuration_hides_and_no_cargo_configuration_lowers_a_lint() {
    let root = root();
    let mut files = Vec::new();
    every_file(&root, &mut files);
    let relative = |file: &PathBuf| {
        file.strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string()
    };
    let hidden = files
        .iter()
        .filter(|file| clippy_config_hidden(file))
        .map(relative)
        .collect::<Vec<_>>();
    assert!(
        hidden.is_empty(),
        "a `.clippy.toml`:\n{}",
        hidden.join("\n")
    );
    let lowering = files
        .iter()
        .filter(|file| {
            file.strip_prefix(&root)
                .is_ok_and(|file| file.starts_with(".cargo"))
        })
        .filter(|file| {
            std::fs::read_to_string(file).is_ok_and(|source| cargo_config_lowers_a_lint(&source))
        })
        .map(relative)
        .collect::<Vec<_>>();
    assert!(
        lowering.is_empty(),
        "a Cargo configuration lowers a lint:\n{}",
        lowering.join("\n")
    );
}

#[test]
fn the_workspace_denies_both_bool_lints() {
    let manifest = read_toml(&root().join("Cargo.toml"));
    let table = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("lints"))
        .and_then(|lints| lints.get("clippy"));
    for lint in bool_lints() {
        let level = table
            .and_then(|table| table.get(lint.as_str()))
            .and_then(|level| {
                level
                    .as_str()
                    .or_else(|| level.get("level").and_then(toml::Value::as_str))
            });
        assert!(
            matches!(level, Some("deny" | "forbid")),
            "clippy::{lint} is {level:?} in the workspace's table"
        );
    }
}

#[test]
fn a_hidden_or_lowering_configuration_is_found() {
    assert!(clippy_config_hidden(Path::new("/r/a/b/.clippy.toml")));
    assert!(clippy_config_hidden(Path::new("/r/.clippy.toml")));
    assert!(!clippy_config_hidden(Path::new("/r/a/clippy.toml")));
    let [structs, _] = bool_lints();
    for source in [
        std::format!("rustflags = [\"-A\", \"clippy::{structs}\"]"),
        "rustflags = [\"-W\", \"clippy::pedantic\"]".to_owned(),
        "rustflags = [\"-Wclippy::all\"]".to_owned(),
        "rustflags = [\"--cap-lints\", \"warn\"]".to_owned(),
    ] {
        assert!(cargo_config_lowers_a_lint(&source), "{source}");
    }
    assert!(!cargo_config_lowers_a_lint(
        "rustflags = [\"-C\", \"force-frame-pointers=yes\"]"
    ));
}

#[test]
fn hidden_flags_are_listed_and_only_shrink() {
    assert_scan(&counted_paths(&state_code, state_flags_at), HIDDEN_FLAGS);
}

#[test]
fn hidden_bool_parameters_are_listed_and_only_shrink() {
    assert_scan(
        &counted_paths(&state_code, bool_parameters_at),
        HIDDEN_BOOL_PARAMETERS,
    );
}

#[test]
fn option_slots_are_listed_and_only_shrink() {
    assert_paths(&option_slots(&state_code), OPTION_SLOTS);
}

/// The K0 finders on a source of each shape, its tests skipped.
#[test]
fn the_state_scans_find_their_shapes_and_skip_tests() {
    let fs = Memory::new();
    let source = Path::new(TREE).join("lib.rs");
    fs.put(
        &source,
        br#"
pub struct Plain { a: bool, b: bool }
pub struct Hidden { running: Option<bool>, stopping: core::cell::Cell<bool>, one: bool }
pub struct Tuple(bool, [bool; 2]);
pub enum Phase { Idle, Busy { started: bool, stopped: Option<bool> }, Done(bool, (u8, bool)) }
pub struct Calls { f: fn(u8) -> bool, g: Option<fn() -> bool> }
pub struct Slots { taken: Option<u8>, set: Option<u8>, borrowed: Option<u8>, read: Option<u8> }
fn f(this: &mut Slots, on: Option<bool>, plain: bool, cb: fn(u8) -> bool, v: Option<u8>) {
    let _ = this.taken.take();
    this.set = v;
    let _ = core::mem::take(&mut this.borrowed);
    let _ = this.read.as_ref();
}
#[cfg(test)]
mod tests {
    struct T { a: Option<bool>, b: Option<bool> }
    fn t(x: Option<bool>) {}
}
"#,
    )
    .expect("source");
    let mut flags = Vec::new();
    let mut parameters = Vec::new();
    let mut uses = Vec::new();
    walk_file(&fs, &source, &mut |_: &Path, seen: Seen<'_>| {
        if let Seen::Token(tokens, at) = seen {
            flags.extend(state_flags_at(tokens, at));
            parameters.extend(bool_parameter_at(tokens, at));
            uses.extend(slot_use_at(tokens, at));
        }
    });
    // `Plain` is the lint's; a function's result is no flag.
    assert_eq!(
        flags,
        ["Hidden 3", "Tuple 2", "Phase::Busy 2", "Phase::Done 2"]
    );
    assert_eq!(parameters, ["f 1"]);
    assert_eq!(uses, ["taken", "set", "borrowed"]);
}

#[test]
#[ignore = "prints the K0 lists from the scans' hits"]
fn k0_print() {
    let counted = |name: &str, hits: Vec<(String, String)>| {
        std::println!("const {name}: &[(&str, usize, &str)] = &[");
        for (path, count) in by_file(&hits) {
            std::println!("    ({path:?}, {count}, {}),", remover_name(&path));
        }
        std::println!("];");
    };
    counted("HIDDEN_FLAGS", counted_paths(&state_code, state_flags_at));
    counted(
        "HIDDEN_BOOL_PARAMETERS",
        counted_paths(&state_code, bool_parameters_at),
    );
    std::println!("const OPTION_SLOTS: &[(&str, &str)] = &[");
    for path in option_slots(&state_code) {
        std::println!("    ({path:?}, {}),", remover_name(&path));
    }
    std::println!("];");
}

/// K0, `HIDDEN_FLAGS`: what `struct_excessive_bools` does not see of a state
/// kept as flags (an enum variant's fields; a struct's fields whose type
/// mentions `bool` without being it), by `file::Struct` or
/// `file::Enum::Variant` with the number of flags. It misses a flag behind
/// a type alias (`type Flag = bool`). The list only shrinks.
const HIDDEN_FLAGS: &[(&str, usize, &str)] = &[];

/// K0, `HIDDEN_BOOL_PARAMETERS`: what `fn_params_excessive_bools` does not
/// see of a parameter that selects behaviour (a type that mentions `bool`
/// without being it), by `file::function` with their number. It misses a
/// `bool` behind a type alias, and a closure's parameter. The list only
/// shrinks.
const HIDDEN_BOOL_PARAMETERS: &[(&str, usize, &str)] = &[];

/// K0, `OPTION_SLOTS`: an `Option` field its own crate takes, replaces,
/// inserts into, assigns or borrows `&mut`, by `file::Struct.field`: a slot
/// filled and taken. It names a field by its name in the crate, so a field
/// of another struct of that name counts it; it misses a slot filled
/// through a method of the field's own type that takes `&mut self` (an
/// `Option` wrapped in a newtype). The list only shrinks.
const OPTION_SLOTS: &[(&str, &str)] = &[
    (
        "protocols/hil/agent/src/line.rs::Line.end",
        "correct: the asking end a poll gives away through `&mut self` and puts back in the same poll, as its site says; the console lends its commanding value by reference (tasks/717)",
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs::Boot.app_alarm",
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs::Boot.entropy",
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs::Boot.timer",
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs::Boot.timers",
        BY_PUMP,
    ),
    (
        "soc/espressif/family/radio/ieee80211/receive-list/src/lib.rs::Walk.anomaly",
        "tasks/731, 2: a walk that goes on and one that stopped are two states of it; seen since the crate lies with the radio's code",
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/ieee80211/src/transmit.rs::TxAir.anomaly",
        "correct: the diagnostic of the last anomaly, absent before the first; assigned, never taken, and no transition reads it (tasks/712)",
    ),
    (
        "soc/espressif/family/radio/ieee80211/policy/src/rate_control.rs::StaRateControlAssociation.ampdu_runtime",
        "correct: the A-MPDU walk of an HT or HE link, which no other link has (tasks/432)",
    ),
    (
        "soc/espressif/family/radio/ieee80211/policy/src/rate_selection.rs::EspressifRateSelection.control",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/configuration.rs::WifiConfig.access_point",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/configuration.rs::WifiConfig.monitor",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/configuration.rs::WifiPlan.access_point",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/configuration.rs::WifiPlan.monitor",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/coordinator.rs::ChannelCoordinator.last_follow",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::AbsenceTerminal.then_leave",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Arbiter.absence",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Arbiter.cycle",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Arbiter.next_id",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Arbiter.primary",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Lease.access_point",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.absence_end",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.absence_started",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.announce",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.leave",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.moved",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.primary_end",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.primary_started",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Outbox.start",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::StationPlaceReturns.absence",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::StationPlaceReturns.lease",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::StoppedArbiter.next_id",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/ftm.rs::FtmPartialResult.pending",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/ftm.rs::SessionData.last_measurement",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/ftm.rs::SessionData.pending",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/datapath/src/numbers.rs::TxNumbers.tids",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/link_monitor.rs::StaBeaconMonitor.deadline",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/link_monitor.rs::StaBeaconMonitor.last_observation",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.background",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.block_ack",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.confirmation",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.report",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.rsn",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::ConnectedRsn.fault",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::ConnectedRsn.management",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Handshake.management",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Handshake.supplicant",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::NewConnection.confirmation",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::NewHandshake.management",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::NewHandshake.supplicant",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Scan.access_point",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::StaConfig.tx_block_ack",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.absence",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.absence_place",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.epoch",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.place",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.profile",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::TransitionContext.absence",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::TransitionContext.absence_place",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::TransitionContext.epoch",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::TransitionContext.place",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::TransitionContext.profile",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.group",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.request",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.response",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/tx_block_ack.rs::StaTxBlockAck.pending",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/tx_block_ack.rs::StaTxBlockAck.timing",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/request.rs::StationScanChannelOrderIter.preferred",
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ds_channel",
        "correct: a beacon's DS Parameter Set, absent when it carries none (tasks/402)",
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ht_capability_ie",
        "correct: a beacon's HT Capabilities element, absent when it carries none (tasks/402)",
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ht_operation_ie",
        "correct: a beacon's HT Operation element, absent when it carries none (tasks/402)",
    ),
    (
        "protocols/ieee80211/wire/src/security.rs::RsnAssociation.pmkid",
        "correct: the PMKSA an association resumes, absent when it resumes none (tasks/402)",
    ),
    (
        "protocols/ieee80211/wire/src/station_beacon.rs::StaBeaconProtection.he_txop_rts_threshold",
        "correct: a beacon's HE TXOP RTS threshold, absent when it names none (tasks/402)",
    ),
    (
        "protocols/network/core/src/owner.rs::Transmitted.ended",
        BY_PUMP,
    ),
    (
        "protocols/network/contracts/ethernet/src/slot.rs::Slot.held",
        "correct: the run the port knows its buffer holds, absent when it knows of none (tasks/429)",
    ),
    (
        "protocols/network/runtime/src/local.rs::Producer.at",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/local.rs::Producer.ends",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/local.rs::Producer.hold",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/local.rs::Producer.socket",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::Bound.closing",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::Bound.lent",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/service.rs::Bound.open",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/socket.rs::Inbound.stopped",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/socket.rs::LateSocket.loans",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/socket.rs::Socket.inbound",
        BY_PUMP,
    ),
    (
        "protocols/network/runtime/src/streams/connection.rs::Room.block",
        CORRECT,
    ),
    (
        "protocols/network/runtime/src/streams/connection.rs::Text.text",
        CORRECT,
    ),
    (
        "protocols/network/runtime/src/streams/seat.rs::Seat.side",
        CORRECT,
    ),
];

// ---- S8d: an attribute that silences a lint is listed --------------------

/// The lints one attribute silences, each with the attribute's `reason`
/// when it gives one: `allow(…)`, `expect(…)`, and either inside a
/// `cfg_attr` that is not for tests. `None` for any other attribute.
fn silenced_lints(attribute: &TokenStream) -> Option<Vec<(String, Option<String>)>> {
    let tokens = attribute.clone().into_iter().collect::<Vec<_>>();
    let mut silenced = Vec::new();
    match (tokens.first(), tokens.get(1)) {
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(arguments)))
            if (word == "allow" || word == "expect")
                && arguments.delimiter() == Delimiter::Parenthesis =>
        {
            silenced.extend(lint_arguments(&arguments.stream()));
        }
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(arguments)))
            if word == "cfg_attr" && arguments.delimiter() == Delimiter::Parenthesis =>
        {
            let parts = split_commas(&arguments.stream());
            let (condition, attributes) = parts.split_first()?;
            if is_test_condition(condition) {
                return None;
            }
            for attribute in attributes {
                if let Some(lints) = silenced_lints(&attribute.iter().cloned().collect()) {
                    silenced.extend(lints);
                }
            }
        }
        _ => {}
    }
    (!silenced.is_empty()).then_some(silenced)
}

/// `test`, or `all(test, …)`: a condition only tests meet.
fn is_test_condition(condition: &[TokenTree]) -> bool {
    match condition {
        [TokenTree::Ident(word)] => word == "test",
        [TokenTree::Ident(word), TokenTree::Group(inner)] if word == "all" => {
            split_commas(&inner.stream())
                .iter()
                .any(|part| is_test_condition(part))
        }
        _ => false,
    }
}

fn split_commas(stream: &TokenStream) -> Vec<Vec<TokenTree>> {
    let mut parts = vec![Vec::new()];
    for token in stream.clone() {
        match &token {
            TokenTree::Punct(comma) if comma.as_char() == ',' => parts.push(Vec::new()),
            _ => {
                if let Some(last) = parts.last_mut() {
                    last.push(token);
                }
            }
        }
    }
    parts.retain(|part| !part.is_empty());
    parts
}

/// The lints of `allow(…)`/`expect(…)`'s arguments, each with the
/// arguments' `reason`.
fn lint_arguments(arguments: &TokenStream) -> Vec<(String, Option<String>)> {
    let parts = split_commas(arguments);
    let reason = parts.iter().find_map(|part| match part.as_slice() {
        [
            TokenTree::Ident(word),
            TokenTree::Punct(equals),
            TokenTree::Literal(text),
        ] if word == "reason" && equals.as_char() == '=' => {
            // A string continued over lines (`\` at a line's end) is one line.
            let text = text.to_string();
            let text = text.trim_matches('"').split("\\\n").map(str::trim_start);
            Some(text.collect::<Vec<_>>().join(""))
        }
        _ => None,
    });
    parts
        .iter()
        .filter(|part| !matches!(part.first(), Some(TokenTree::Ident(word)) if word == "reason"))
        .map(|part| {
            let lint = part.iter().map(ToString::to_string).collect::<String>();
            (lint, reason.clone())
        })
        .collect()
}

/// Every lint an attribute silences in the built code outside tests, one
/// hit a lint, `file: lint`, with the attribute's reason. Outer attributes
/// come from the walk; an inner one (`#![…]`) is a `#` token followed by
/// `!` and its bracket.
fn silencing_hits() -> Vec<(String, String, Option<String>)> {
    // A hit carries its lints as lines of `lint` and `reason`, tab apart.
    fn encode(lints: Vec<(String, Option<String>)>) -> String {
        lints
            .into_iter()
            .map(|(lint, reason)| format!("{lint}\t{}", reason.unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n")
    }
    let inner: &Finder = &|tokens, at| {
        if !punct_at(tokens, at, '#') || !punct_at(tokens, at + 1, '!') {
            return None;
        }
        let attribute = group_at(tokens, at + 2, Delimiter::Bracket)?;
        silenced_lints(&attribute.stream()).map(encode)
    };
    let outer: &AttributeFinder = &|attribute| silenced_lints(attribute).map(encode);
    scan_hits(&|_| true, inner, outer)
        .into_iter()
        .flat_map(|(file, lints)| {
            lints
                .lines()
                .map(|line| {
                    let (lint, reason) = line.split_once('\t').unwrap_or((line, ""));
                    (
                        file.clone(),
                        lint.to_owned(),
                        (!reason.is_empty()).then(|| reason.to_owned()),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Every attribute that silences a lint (`allow`, `expect`, and either
/// under a `cfg_attr` not for tests) in the built code outside tests is
/// listed by file and lint with its reason; the list only shrinks.
#[test]
fn attributes_that_silence_a_lint_are_listed_and_only_shrink() {
    let hits = silencing_hits()
        .into_iter()
        .map(|(file, lint, _)| (format!("{file}: {lint}"), String::new()))
        .collect::<Vec<_>>();
    let known = SILENCED
        .iter()
        .map(|(file, lint, count, _)| (format!("{file}: {lint}"), *count))
        .collect::<Vec<_>>();
    let known = known
        .iter()
        .map(|(key, count)| (key.as_str(), *count))
        .collect::<Vec<_>>();
    let differences = count_differences(&by_file(&hits), &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    for (file, lint, _, reason) in SILENCED {
        assert!(!reason.is_empty(), "{file}: {lint}");
    }
}

#[test]
fn a_silencing_attribute_is_found_in_each_of_its_forms() {
    let lints = |source: &str| {
        silenced_lints(&source.parse().expect("an attribute"))
            .unwrap_or_default()
            .into_iter()
            .map(|(lint, reason)| format!("{lint}|{}", reason.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
    assert_eq!(lints("allow(dead_code)"), ["dead_code|"]);
    assert_eq!(
        lints("expect(clippy::cast_sign_loss, unsafe_code, reason = \"R2\")"),
        ["clippy::cast_sign_loss|R2", "unsafe_code|R2"]
    );
    assert_eq!(
        lints("cfg_attr(target_arch = \"riscv32\", allow(clippy::panic))"),
        ["clippy::panic|"]
    );
    assert!(lints("cfg_attr(test, allow(clippy::panic))").is_empty());
    assert!(lints("cfg_attr(all(test, feature = \"x\"), allow(clippy::panic))").is_empty());
    assert!(lints("deny(clippy::panic)").is_empty());
    assert!(lints("forbid(unsafe_code)").is_empty());
    assert!(lints("doc = \"allow(dead_code)\"").is_empty());
}

/// S8d: every attribute that silences a lint in the built code outside
/// tests: file, lint, count, reason.
const SILENCED: &[(&str, &str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/entry/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs",
        "dead_code",
        1,
        "only a trace build asks a task set for its observer",
    ),
    (
        "soc/espressif/esp32s31/entry/src/lib.rs",
        "unused_variables",
        1,
        "unknown, to read",
    ),
    (
        "soc/espressif/esp32s31/drivers/psram/src/sequence.rs",
        "unsafe_code",
        1,
        "the PSRAM's driver lends the bytes it mapped, once",
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::panic",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/lib.rs",
        "clippy::struct_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/dma/receive.rs",
        "unsafe_code",
        3,
        "the receive ring's borrowed release: a completed unit / the receive ring's release proof: a completed unit / the receive ring's release proof: the block's reset",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/phy/registers.rs",
        "dead_code",
        11,
        "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs",
        "clippy::disallowed_methods",
        2,
        "the host has no WFI; this fatal path is terminal / the host has no WFI; this reset path is terminal",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs",
        "clippy::infinite_loop",
        2,
        "after the reset trigger the hart waits for the reset; the path that cannot reset returns `AwaitWatchdog` / the terminal wait: it returns `Infallible`, the type the fatal path's halt parameter takes",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/memory/dma_address.rs",
        "clippy::disallowed_methods",
        1,
        "the one module that makes typed DMA addresses",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/memory/dma_address.rs",
        "unsafe_code",
        6,
        "a checked layout within the consumed Placed / an address recorded from a typed one / an element of a placed table / host model addresses are recorded, never dereferenced / the placed source of typed DMA addresses",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/memory/dma_static.rs",
        "unsafe_code",
        3,
        "the caller promises the placement / the placed source of the claimed value's address / the placement constructor's claim: a DMA static gives its value once, with its address",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/root.rs",
        "clippy::disallowed_methods",
        1,
        "a host-test root claims the typed blocks of its fictitious chip",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/root.rs",
        "unsafe_code",
        1,
        "a host-test root claims the typed blocks of its fictitious chip",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs",
        "unsafe_code",
        2,
        "a task line's stores are its trait's contract",
    ),
    (
        "soc/espressif/esp32s31/pac/src/lib.rs",
        "clippy::disallowed_methods",
        1,
        "the PAC root takes its one claim",
    ),
    (
        "soc/espressif/esp32s31/pac/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        "generated, for good: the value form of a one-bit field (`assign_`, `retain_…_if`, `with_…_assigned`, `store_assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument",
    ),
    (
        "ip/espressif/timg/block/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument",
    ),
    (
        "soc/espressif/esp32s31/pac/src/lib.rs",
        "unsafe_code",
        1,
        "the PAC root takes its one claim",
    ),
    (
        "soc/espressif/esp32s31/platform/board/src/lib.rs",
        "unsafe_code",
        1,
        "adopting the bootstrap's PSRAM mapping",
    ),
    (
        "soc/espressif/esp32s31/bootstrap/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/esp32s31/bootstrap/src/main.rs",
        "dead_code",
        1,
        "unknown, to read",
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs",
        "clippy::disallowed_macros",
        1,
        "bytemuck's derive asserts the layout at build time",
    ),
    (
        "soc/espressif/esp32s31/composition/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "portable/values/bounded/src/copy.rs",
        "clippy::disallowed_methods",
        1,
        "the one home of the block copy: both slices are cut to one length",
    ),
    (
        "portable/values/bounded/src/lib.rs",
        "clippy::indexing_slicing",
        2,
        "the one home of a table's read by its index: reduced below the table's length",
    ),
    (
        "soc/espressif/esp32s31/ip/cache/block/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "an address and a size of the chip have 32 bits",
    ),
    (
        "soc/espressif/esp32s31/ip/cache/block/src/lib.rs",
        "clippy::disallowed_macros",
        1,
        "bytemuck's derive asserts the layout at build time",
    ),
    (
        "soc/espressif/family/boot/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/boot/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/drivers/pmu/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/drivers/pmu/src/lib.rs",
        "clippy::struct_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/drivers/usb-serial-jtag/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/drivers/usb-serial-jtag/src/lib.rs",
        "clippy::struct_excessive_bools",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/app_descriptor.rs",
        "unsafe_code",
        1,
        "application descriptor export and linker placement",
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/lib.rs",
        "unsafe_code",
        1,
        "reset entry before the Rust stack exists",
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/runtime.rs",
        "unsafe_code",
        1,
        "publishes and enters the stage-two image",
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/startup.rs",
        "unsafe_code",
        1,
        "enters the stage-two image",
    ),
    (
        "soc/espressif/family/platform/executor/src/binding.rs",
        "clippy::new_without_default",
        2,
        "the one driver is a static, built in a const context / the one storage is a static, built in a const context",
    ),
    (
        "soc/espressif/family/platform/executor/src/executor.rs",
        "clippy::infinite_loop",
        1,
        "the executor runs for good once set up; its `Result<Infallible, Failure>` is the set-up's refusal",
    ),
    (
        "soc/espressif/family/platform/executor/src/executor.rs",
        "unsafe_code",
        3,
        "the executor's signal context contract / zero wake flags are zero bytes",
    ),
    (
        "soc/espressif/family/platform/executor/src/fault.rs",
        "clippy::disallowed_types",
        3,
        "kept owners: removed by step 17",
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/platform/executor/src/software_line.rs",
        "dead_code",
        1,
        "the chip's executor raises",
    ),
    (
        "soc/espressif/family/platform/executor/src/given.rs",
        "clippy::disallowed_types",
        1,
        "the start leaves to the caller, and with it all the handle's destructor would drop: no guard is forgotten",
    ),
    (
        "soc/espressif/family/platform/executor/src/given.rs",
        "unsafe_code",
        1,
        "a start lies in its task's static place, and the one handle to it reads it out once",
    ),
    (
        "soc/espressif/family/platform/executor/src/task.rs",
        "unsafe_code",
        1,
        "task slots hold their futures in static storage polled in place, and the executor's one waker vtable",
    ),
    (
        "soc/espressif/family/platform/executor/src/level/place.rs",
        "unsafe_code",
        1,
        "a level task's place is a static that its line's entry and its owner enter at disjoint times",
    ),
    (
        "soc/espressif/family/interrupt-table/src/binding.rs",
        "clippy::disallowed_types",
        4,
        "kept binding: removed by step 17",
    ),
    (
        "build/chip/render/src/link.rs",
        "clippy::print_stdout",
        1,
        "the directives it prints are the build script's output to Cargo",
    ),
    (
        "soc/espressif/family/platform/runtime/src/hart.rs",
        "unsafe_code",
        1,
        "the hand-off's identity of the hart is the promise `assume` asks",
    ),
    (
        "soc/espressif/family/platform/executor/src/level.rs",
        "unsafe_code",
        1,
        "a level task's place holds its future in static storage entered by its line's entry and its owner at disjoint times, and the one vtable's level kind dereferences the place's wake slot",
    ),
    (
        "soc/espressif/family/platform/executor/src/task.rs",
        "unused_doc_comments",
        1,
        "a task's attributes go on its poll branch for its `cfg`; its doc comment has no item there, and a set whose tasks carry none would leave an expectation unfulfilled",
    ),
    (
        "soc/espressif/family/platform/executor/src/time_driver.rs",
        "unsafe_code",
        1,
        "the slot access proof replaces its Sync promise",
    ),
    (
        "soc/espressif/family/interrupt-table/src/here.rs",
        "unsafe_code",
        1,
        "the promise of an entry's vector, which runs on its hart by construction",
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        "dead_code",
        3,
        "an image without bindings takes no token / no build binds the absent part",
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        "non_upper_case_globals",
        1,
        "image contexts are named by role",
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        "unsafe_code",
        7,
        "a test stands in for the line / a token is unique by contract / the call is its vector's by contract / the interrupt table owns its existing table ABIs / the interrupt table owns its existing vector ABI / the mapping is the table's by contract",
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_PUMP,
    ),
    (
        "soc/espressif/family/contracts/layout/src/handoff.rs",
        "unsafe_code",
        3,
        "minting the entry is the runtime's generated-entry promise / minting the proof is the runtime entry's promise / the trait carries the board's adoption promise",
    ),
    (
        "soc/espressif/family/contracts/layout/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/contracts/layout/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "soc/espressif/family/platform/runtime/src/default_handlers.rs",
        "clippy::panic",
        1,
        "fail-stop: an interrupt without a handler is an image defect; the panic handler records it",
    ),
    (
        "soc/espressif/family/platform/runtime/src/interrupts.rs",
        "clippy::disallowed_types",
        1,
        "kept binding: removed by step 17",
    ),
    (
        "soc/espressif/family/platform/runtime/src/layout.rs",
        "unsafe_code",
        1,
        "the linker script symbols",
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        "dead_code",
        1,
        "the host builds the chip-independent parts for their tests",
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        "unsafe_code",
        7,
        "per-hart interrupt stacks and the trap entries switching onto them / terminal election is placed in boot-initialized SRAM / the boot path admits the hart's interrupts / the critical-section implementation contract / the default trap handlers export linker-visible symbols / the stage-two reset entry is assembly / volatile reads of the installed vector table",
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_EXCEPTION_PATH,
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs",
        "clippy::new_without_default",
        1,
        "the one mailbox is a static, built in a const context",
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs",
        "clippy::too_many_arguments",
        1,
        "the launch's ordered steps",
    ),
    (
        "soc/espressif/family/platform/runtime/src/retained_fault.rs",
        "clippy::mem_forget",
        1,
        "the record keeps the cell's claim, so that no later commit of this boot overwrites it; the CPU exception path as one module",
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs",
        "dead_code",
        3,
        "the chip's launch hands over / the hart's code alone reports",
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs",
        "unsafe_code",
        2,
        "the handshake is placed in internal SRAM / the hart's start admits every level",
    ),
    (
        "soc/espressif/family/platform/runtime/src/stacks.rs",
        "clippy::panic",
        1,
        "fail-stop on a corrupt `mhartid` read before the interrupt stack exists; no caller input",
    ),
    (
        "soc/espressif/family/platform/runtime/src/stacks.rs",
        "dead_code",
        3,
        "the hart's code alone guards / the hart's code alone paints / the hart's vectors alone take the shift",
    ),
    (
        "soc/espressif/family/radio/phy/src/lib.rs",
        "clippy::fn_params_excessive_bools",
        1,
        BY_PHY_PROGRAMS,
    ),
    (
        "hil/probes/esp32s31-boot-smoke/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-boot-smoke/src/main.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image.rs",
        "clippy::infinite_loop",
        1,
        "every step is refused until the next boot; the task's type is `Result<Infallible, Ended>`",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image.rs",
        "clippy::disallowed_methods",
        1,
        "a layout image's word is read by probes alone, at the site: the record carries the control word",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/receive.rs",
        "clippy::disallowed_methods",
        2,
        "a layout image's word is read by probes alone, at the site: the record carries the control word",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/queues.rs",
        "clippy::disallowed_methods",
        1,
        "the HAL reaches no word of queues 4 to 7 (tasks/714); the shared words beside them are read and acknowledged here for the same frames",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/queues.rs",
        "unsafe_code",
        1,
        "the HAL reaches no word of queues 4 to 7 (tasks/714); the shared words beside them are read and acknowledged here for the same frames",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/transmit.rs",
        "clippy::manual_clamp",
        1,
        "`Ord::clamp` asserts its bounds at run time; this form has no panic path",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/main.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/main.rs",
        "dead_code",
        2,
        "the receiver's half is esp32s31-rx-ring's / the two probes share the radio module, each reading its own part: the receive phase is the receive ring's",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image.rs",
        "clippy::large_enum_variant",
        1,
        "the hand-over's outcome is one answer by value or the end a restart asked; its place is sized for the answer",
    ),
    (
        "hil/probes/esp32s31-hart-extensions/src/main.rs",
        "unsafe_code",
        1,
        "the probe owns its cases' machine code and trap handler",
    ),
    (
        "hil/probes/esp32s31-flash-reset/src/main.rs",
        "unsafe_code",
        1,
        "the probe reads one word through the flash's window, at an address the MMU maps",
    ),
    (
        "hil/probes/esp32s31-peer-overdue/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-peer-overdue/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs",
        "clippy::large_enum_variant",
        1,
        "the session's answer to its owner is one answer by value; its place is sized for the largest",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/phy.rs",
        "clippy::disallowed_methods",
        1,
        "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/phy.rs",
        "unsafe_code",
        1,
        "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/main.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/main.rs",
        "dead_code",
        2,
        "the sender's half is esp32s31-case-c-sender's / the two probes share the radio module, each reading its own part: the sender's stop is not this probe's",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_PROBE,
    ),
    (
        "hil/probes/esp32s31-timer-facts/src/comparators.rs",
        "clippy::disallowed_methods",
        1,
        "tasks/380: the probe's second claim of the system timer, approved by the architect",
    ),
    (
        "hil/probes/esp32s31-timer-facts/src/comparators.rs",
        "unsafe_code",
        1,
        "tasks/380: the probe's second claim of the system timer, approved by the architect",
    ),
    (
        "hil/scenarios/aes/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/scenarios/aes/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "hil/scenarios/radio-pair/src/bin/compare.rs",
        "clippy::print_stderr",
        1,
        "its usage and read errors are its output",
    ),
    (
        "hil/scenarios/radio-pair/src/bin/compare.rs",
        "clippy::print_stdout",
        1,
        "the differences it prints are its output",
    ),
    (
        "hil/services/radio-pair/src/lib.rs",
        "clippy::large_enum_variant",
        5,
        "a message: the image builds its answer once and publishes it",
    ),
    (
        "portable/crypto/modes/src/conformance.rs",
        "clippy::disallowed_macros",
        1,
        "unknown, to read",
    ),
    (
        "portable/crypto/modes/src/conformance.rs",
        "clippy::expect_used",
        1,
        "unknown, to read",
    ),
    (
        "portable/crypto/modes/src/conformance.rs",
        "clippy::indexing_slicing",
        1,
        "unknown, to read",
    ),
    (
        "portable/crypto/modes/src/conformance.rs",
        "clippy::panic",
        1,
        "unknown, to read",
    ),
    (
        "portable/crypto/modes/src/conformance.rs",
        "clippy::unwrap_used",
        1,
        "unknown, to read",
    ),
    (
        "portable/records/diagnostics/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/records/diagnostics/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/records/diagnostics/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/records/diagnostics/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/memory/hand-over/src/latch.rs",
        "clippy::disallowed_methods",
        1,
        "the latch is the one home of a set's word outside its crate",
    ),
    (
        "portable/memory/hand-over/src/queue.rs",
        "unsafe_code",
        6,
        "a cursor-visible slot holds one published affine value / bounded SPSC cursor ownership serializes every value slot / queue drop releases every still-published affine value / the producer's Release cursor published this slot's value / the single consumer owns this published SPSC slot / the sole producer's permit retains its proven vacant cell",
    ),
    (
        "portable/memory/dma/src/arena.rs",
        "clippy::mut_from_ref",
        1,
        "a claim-once static: the claim makes this the only reference",
    ),
    (
        "portable/memory/dma/src/arena.rs",
        "unsafe_code",
        8,
        "a brand names its one place / a held buffer's CPU bytes / a held buffer's floor, copied out / a release proof is a claim about the hardware / the borrowed release proof's one constructor / the place's bytes are reached only by custody / the placement proves the address of its static",
    ),
    (
        "portable/memory/placement/src/claim_cell.rs",
        "unsafe_code",
        1,
        "the cell lends or moves its value under one winning exchange",
    ),
    (
        "portable/memory/placement/src/context_cell.rs",
        "unsafe_code",
        3,
        "the owner proves serialization of each cell / the private proof confines access to one context / the proof and borrow flag admit one reference",
    ),
    (
        "portable/memory/dma/src/dma_address.rs",
        "unsafe_code",
        2,
        "the caller promises a placed address / the caller promises a placed layout",
    ),
    (
        "portable/memory/placement/src/execution_context.rs",
        "unsafe_code",
        4,
        "an unavailable context admits no cell access / checked execution entry proves cell access / execution owners establish memory exclusion / non-shareable cells stay on their creating thread",
    ),
    (
        "portable/memory/dma/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_TRANSMIT,
    ),
    (
        "portable/memory/dma/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_TRANSMIT,
    ),
    (
        "portable/memory/placement/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        BY_TRANSMIT,
    ),
    (
        "soc/espressif/family/interrupt-table/src/link.rs",
        "unsafe_code",
        1,
        "slot owners attest symbol names, kinds and exact ABI types",
    ),
    (
        "soc/espressif/family/interrupt-table/src/task.rs",
        "unsafe_code",
        2,
        "a level's task rests on its line being disabled",
    ),
    (
        "portable/memory/placement/src/occupied.rs",
        "unsafe_code",
        1,
        "the handle's borrow of its place is the proof that the place holds a value",
    ),
    (
        "portable/memory/placement/src/once_value.rs",
        "unsafe_code",
        5,
        "Acquire observed the immutable initialized payload / READY ends every write of the cell / exclusive reset owns the initialized retained value / one immutable value follows Release publication / the winning writer owns the unpublished cell",
    ),
    (
        "portable/memory/hand-over/src/request_slot.rs",
        "unsafe_code",
        8,
        "ANSWERED follows an initialized request / ANSWERED grants the unique client the completed exchange / POSTED follows an initialized request / WORKING grants the server exclusive in-place access / the IDLE slot's token holder owns the request place / the slot's state protocol gives each payload place one accessor at a time / the state protocol grants exclusive access to the request's place / the state protocol says the request is initialized",
    ),
    (
        "portable/memory/placement/src/retained.rs",
        "clippy::new_without_default",
        1,
        "unknown, to read",
    ),
    (
        "portable/memory/placement/src/retained.rs",
        "unsafe_code",
        1,
        "reading retained memory as a value needs the any-bits promise",
    ),
    (
        "portable/machine/mmio/src/volatile.rs",
        "unsafe_code",
        2,
        "a volatile load of a shared borrow / a volatile store through an exclusive borrow",
    ),
    (
        "portable/memory/dma/src/volatile_cell.rs",
        "unsafe_code",
        1,
        "the volatile accesses of a cell's own value",
    ),
    (
        "portable/memory/placement/src/zeroed.rs",
        "clippy::expect_used",
        1,
        "documented panic: a second claim of a once-claimed static is a defect of the caller",
    ),
    (
        "portable/memory/placement/src/zeroed.rs",
        "clippy::mut_from_ref",
        1,
        "a take-once cell: the swap of `taken` makes this the only reference",
    ),
    (
        "portable/memory/placement/src/zeroed.rs",
        "unsafe_code",
        2,
        "the cell hands its value to one claimant / the first claimant receives the only reference",
    ),
    (
        "portable/machine/mmio/src/lib.rs",
        "clippy::type_complexity",
        1,
        "the refusal returns both parts unchanged",
    ),
    (
        "portable/machine/mmio/src/lib.rs",
        "non_snake_case",
        1,
        "one binding per part type",
    ),
    (
        "portable/machine/mmio/src/lib.rs",
        "unsafe_code",
        3,
        "the caller promises exclusive registers / the two volatile operations on checked register bytes / the two volatile operations on checked register words",
    ),
    (
        "portable/machine/riscv/src/hart.rs",
        "unsafe_code",
        1,
        "the promise of code that runs on its hart by construction",
    ),
    (
        "portable/machine/riscv/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/machine/riscv/src/lib.rs",
        "unsafe_code",
        4,
        "an ordering instruction / architectural CSR and wait instructions",
    ),
    (
        "portable/time/contracts/settle/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/records/trace/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "portable/memory/waker/src/lib.rs",
        "unsafe_code",
        5,
        "the caller holds the cell / the waker is reached only under the state word / the winning exchange holds the waker / the winning fetch holds the waker",
    ),
    (
        "portable/values/wire/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "protocols/ieee80211/contracts/lower-mac/src/lib.rs",
        "missing_docs",
        2,
        "preserve the carried service vocabulary's documentation coverage",
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs",
        "clippy::large_enum_variant",
        1,
        "the owned transition retains the arbiter inline without requiring an allocator",
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs",
        "clippy::result_large_err",
        1,
        "a missing gate terminal returns the complete affine bank without allocation",
    ),
    (
        "protocols/ieee80211/core/datapath/src/engine/receive.rs",
        "clippy::too_many_arguments",
        2,
        "the round, the agreements, the network's room and end, the controller and the links / the round, the unit, the network's room and end, the controller, the links, the clock and its place",
    ),
    (
        "protocols/ieee80211/core/datapath/src/engine/receive/pressure.rs",
        "clippy::too_many_arguments",
        1,
        "the unit, its need, link and place, the port's places, the clock and the room",
    ),
    (
        "protocols/ieee80211/core/roles/ap/src/machine.rs",
        "clippy::large_enum_variant",
        1,
        "the machine is built once in its place, which is sized for the network it serves",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/ftm.rs",
        "clippy::result_large_err",
        2,
        "refusal returns the complete affine session without allocation / scheduling refusal retains the complete session",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_CONTROLLER,
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs",
        "clippy::large_enum_variant",
        4,
        "one bounded EAPOL response is owned in place; the station has no allocator / phase payloads stay resident and are never passed through transitions by value / a message of the handshake waits in its step; the station has no allocator / an SAE exchange changes in the join's place, sized for it; the station has no allocator",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs",
        "clippy::new_without_default",
        1,
        "the proof is made in a const item, not by a default value",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs",
        "clippy::result_large_err",
        1,
        "a refused profile returns by value so its secrets stay with their owner",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/deferred_eapol.rs",
        "clippy::large_enum_variant",
        1,
        "the two affine frame places are bounded and owned in place without allocation",
    ),
    (
        "protocols/ieee80211/core/security/rsn/src/frames/transmit.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_CONFORMANCE,
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::disallowed_macros",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::disallowed_methods",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::expect_used",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::panic",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/conformance/src/lib.rs",
        "clippy::unwrap_used",
        1,
        "the suite's checks are assertions over a test's port",
    ),
    (
        "protocols/ieee80211/testing/model/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_CONFORMANCE,
    ),
    (
        "protocols/ieee80211/wire/src/data.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "protocols/ieee80211/wire/src/ftm.rs",
        "clippy::too_many_arguments",
        1,
        "the constructor mirrors the finite standard element fields",
    ),
    (
        "protocols/ieee80211/wire/src/fuzz.rs",
        "clippy::should_implement_trait",
        1,
        "an endless generator, not an iterator",
    ),
    (
        "protocols/network/core/src/tcp/table.rs",
        "clippy::large_enum_variant",
        1,
        "a place is sized for the connection it may have, and nothing moves it",
    ),
    (
        "protocols/network/runtime/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_PUMP,
    ),
    (
        "protocols/radio/regulatory/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        BY_UNOWNED_ROWS,
    ),
    (
        "board/device/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "board/device/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "board/device/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "board/device/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "board/device/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "board/device/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::cast_lossless",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::enum_glob_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::large_types_passed_by_value",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-analysis/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::allow_attributes_without_reason",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::cast_lossless",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-application/src/library.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "analysis/blobray-application/src/library/queries.rs",
        "clippy::too_many_arguments",
        3,
        "unknown, to read",
    ),
    (
        "analysis/blobray-application/src/library/summaries.rs",
        "clippy::too_many_arguments",
        6,
        "unknown, to read",
    ),
    (
        "analysis/blobray-application/src/mmio_diff.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "analysis/blobray-application/src/registers.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "analysis/blobray-artifacts/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-artifacts/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-artifacts/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-artifacts/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-domain/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-domain/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray-domain/src/lib.rs",
        "clippy::trivially_copy_pass_by_ref",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/blobray-domain/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::match_wildcard_for_single_variants",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::trivially_copy_pass_by_ref",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/blobray/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/cli/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/elf/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::allow_attributes_without_reason",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::cast_lossless",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::enum_glob_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::large_types_passed_by_value",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::unreachable",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::unwrap_in_result",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::unwrap_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-analysis/src/tables.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "analysis/riscv-analysis/src/values.rs",
        "clippy::too_many_arguments",
        3,
        "unknown, to read",
    ),
    (
        "analysis/riscv-analysis/src/values/alignment.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "analysis/riscv-analysis/src/values/alignment/relations.rs",
        "clippy::too_many_arguments",
        4,
        "unknown, to read",
    ),
    (
        "analysis/riscv-decode/src/lib.rs",
        "clippy::enum_glob_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-decode/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-decode/src/lib.rs",
        "clippy::option_option",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::unwrap_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-lift/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::cast_lossless",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::unreachable",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-model/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-program/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "analysis/riscv-program/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-program/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "analysis/riscv-program/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/cli/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/cli/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/harness/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/link/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/link/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "hil/host/link/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/link/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "hil/host/link/src/test_support.rs",
        "clippy::expect_used",
        1,
        "test support: a test may panic",
    ),
    (
        "hil/host/link/src/test_support.rs",
        "clippy::indexing_slicing",
        1,
        "test support: a test may panic",
    ),
    (
        "build/image/build/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/build/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/build/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/build/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/build/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/build/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/interrupts/code.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::allow_attributes_without_reason",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/checks/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/fw/src/main.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/esp-idf/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/esp-idf/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/compiler-facts/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/compiler-facts/src/main.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/compiler-facts/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/cha.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "build/image/stack/src/cha/audit.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "build/image/stack/src/dwarf.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "build/image/stack/src/dwarf/locations.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::allow_attributes_without_reason",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::cast_lossless",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::match_wildcard_for_single_variants",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::too_many_arguments",
        2,
        "unknown, to read",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::unwrap_in_result",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::unwrap_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/image/stack/src/lib.rs",
        "clippy::wildcard_imports",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::cast_possible_wrap",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::cast_precision_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::float_arithmetic",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/arbiter/src/lib.rs",
        "clippy::trivially_copy_pass_by_ref",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/board/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/board/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::unreachable",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/cli/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/client/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/client/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/client/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::expect_used",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-probe/main.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-net-client.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture-helpers/src/bin/open-radio-net-client.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/fixture/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/fixture/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/fixture/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/model/src/lib.rs",
        "clippy::cast_precision_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/model/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/model/src/lib.rs",
        "clippy::float_arithmetic",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/model/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/router/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::exit",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::infinite_loop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/service/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "lab/stand/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/process/src/lib.rs",
        "unsafe_code",
        1,
        "adopts the socket descriptor systemd passes and clears its variables",
    ),
    (
        "os/process/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "os/process/src/linux_socket.rs",
        "unsafe_code",
        1,
        "rustix binds foreign address types through SocketAddrArg",
    ),
    (
        "os/serial/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "os/serial/src/lib.rs",
        "unsafe_code",
        1,
        "adopts the port descriptor serialport hands over",
    ),
    (
        "build/pins/artifacts/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/pins/artifacts/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/pins/cli/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/pins/cli/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/cli/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/cli/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/evidence/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/evidence/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/evidence/src/lib.rs",
        "let_underscore_drop",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::cast_sign_loss",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/generate/src/lib.rs",
        "clippy::string_slice",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/chip_model/facts.rs",
        "clippy::too_many_arguments",
        1,
        "one pointer fact and the facts it is checked against",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::match_wildcard_for_single_variants",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/registers/model/src/lib.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/regulatory/generate/src/lib.rs",
        "clippy::float_arithmetic",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/regulatory/generate/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "build/regulatory/generate/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/test/ui-cases/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/test/ui-cases/src/lib.rs",
        "clippy::expect_used",
        1,
        "a test runner reports a broken case by panicking with its name",
    ),
    (
        "tools/test/ui-cases/src/lib.rs",
        "clippy::panic",
        1,
        "a test runner reports a broken case by panicking with its name",
    ),
    (
        "tools/vendor/blobray/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/copies.rs",
        "clippy::too_many_arguments",
        1,
        "unknown, to read",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::allow_attributes_without_reason",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::cast_possible_truncation",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::let_underscore_must_use",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::arithmetic_side_effects",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::indexing_slicing",
        1,
        "host tool: the ban covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/cli/src/main.rs",
        "clippy::use_debug",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/lib.rs",
        "clippy::allow_attributes",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/lib.rs",
        "clippy::else_if_without_else",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/lib.rs",
        "clippy::float_arithmetic",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/lib.rs",
        "clippy::print_stderr",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/lib.rs",
        "clippy::print_stdout",
        1,
        "host tool: the rule covers the code an image reaches",
    ),
    (
        "tools/vendor/provenance/src/registry.rs",
        "clippy::type_complexity",
        1,
        "read once and split by the survey",
    ),
];

/// Direct PAC authority is admitted by exact package path or by the role
/// [`role_of_path`] gives a package.
mod pac_authority {
    use std::path::Path;

    /// The timer facts probe: its one second claim of the system timer
    /// (`tasks/380`) names the PAC's part types.
    const TIMER_FACTS: &str = "hil/probes/esp32s31-timer-facts";
    /// The receive ring's probe: its one claim of the modem's bus clock word,
    /// opened behind the HAL to read the modem's words at rest, names the PAC's
    /// part type.
    const RX_RING: &str = "hil/probes/esp32s31-rx-ring";
    /// The pair's sender: its one claim of the MAC's transmit words, for the
    /// frames it sends on queues 4 to 7, which the HAL has no operation for
    /// (`tasks/714`), names the PAC's part types.
    const SENDER: &str = "hil/probes/esp32s31-case-c-sender";
    /// The CPU clock driver: its tests place its blocks' partitions over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const CPU_CLOCK: &str = "soc/espressif/esp32s31/drivers/cpu-clock";
    /// The brownout driver: its tests place the detector's and the bus's
    /// partitions over the register journal (a dev-dependency; its code
    /// names no PAC item).
    const BROWNOUT: &str = "soc/espressif/esp32s31/drivers/brownout";
    /// The low-power clocks' driver: its tests place the counter's, its
    /// target word's and LP-fast's selector's partitions over the register
    /// journal (a dev-dependency; its code names no PAC item).
    const LP_CLOCKS: &str = "soc/espressif/esp32s31/drivers/lp-clocks";
    /// The caches' driver: its tests place the caches' partition over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const CACHE: &str = "soc/espressif/esp32s31/drivers/cache";
    /// The watchdogs' driver: its tests place the watchdogs' and the group
    /// clocks' partitions over the register journal (a dev-dependency; its
    /// code names no PAC item).
    const WATCHDOG: &str = "soc/espressif/esp32s31/drivers/watchdog";
    /// The PSRAM's driver: its tests place its blocks' partitions over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const PSRAM: &str = "soc/espressif/esp32s31/drivers/psram";
    /// The flash's driver: its tests place the command port's partition
    /// over host memory (a dev-dependency; its code names no PAC item).
    const FLASH: &str = "soc/espressif/esp32s31/drivers/flash";
    const ECC: &str = "soc/espressif/esp32s31/drivers/ecc";
    const PAC: &str = "oer-soc-espressif-esp32s31-pac";

    fn inspect(
        owner: &str,
        value: &toml::Value,
        workspace: Option<&toml::Value>,
        found: &mut Vec<String>,
    ) {
        let Some(table) = value.as_table() else {
            return;
        };
        for (key, value) in table {
            if matches!(
                key.as_str(),
                "dependencies" | "dev-dependencies" | "build-dependencies"
            ) {
                for (alias, spec) in value.as_table().expect("dependency table") {
                    let spec = if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true)
                    {
                        workspace
                            .and_then(|values| values.get(alias))
                            .unwrap_or(spec)
                    } else {
                        spec
                    };
                    let name = spec
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(alias);
                    let admitted = matches!(
                        owner,
                        "soc/espressif/esp32s31/hal" | TIMER_FACTS | RX_RING | SENDER
                    ) || matches!(
                        super::role(owner),
                        Some(super::Role::Ip | super::Role::ChipModels | super::Role::BlockModel)
                    ) || (matches!(
                        owner,
                        CPU_CLOCK | BROWNOUT | LP_CLOCKS | CACHE | WATCHDOG | PSRAM | FLASH | ECC
                    ) && key == "dev-dependencies");
                    if name == PAC && !admitted {
                        found.push(format!("{owner}: direct PAC dependency"));
                    }
                }
            } else {
                inspect(owner, value, workspace, found);
            }
        }
    }

    #[test]
    fn only_the_hal_the_ip_blocks_the_chip_models_and_the_named_probes_may_depend_on_the_pac() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let workspace: toml::Value =
            toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml")).unwrap()).unwrap();
        let mut found = Vec::new();
        for member in workspace["workspace"]["members"].as_array().unwrap() {
            let member = member.as_str().unwrap();
            let manifest: toml::Value = toml::from_str(
                &std::fs::read_to_string(root.join(member).join("Cargo.toml")).unwrap(),
            )
            .unwrap();
            inspect(
                member,
                &manifest,
                workspace["workspace"].get("dependencies"),
                &mut found,
            );
        }
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn aliases_targets_and_other_facts_suffixes_do_not_expand_the_exception() {
        let spec: toml::Value = toml::from_str("[target.'cfg(test)'.dependencies]\nrenamed = { package = 'oer-soc-espressif-esp32s31-pac', path = 'pac' }\n").unwrap();
        for owner in [
            TIMER_FACTS,
            RX_RING,
            SENDER,
            "soc/espressif/esp32s31/hal",
            "soc/espressif/esp32s31/ip/pmu/block",
        ] {
            let mut found = Vec::new();
            inspect(owner, &spec, None, &mut found);
            assert!(found.is_empty());
        }
        for owner in [
            "hil/probes/esp32s31-case-c-sender-2",
            "hil/probes/other-facts",
            "hil/probes/esp32s31-rx-ring-2",
            "examples/x",
            "soc/espressif/esp32s31/ip/unlisted",
            CPU_CLOCK,
            CACHE,
        ] {
            let mut found = Vec::new();
            inspect(owner, &spec, None, &mut found);
            assert_eq!(found.len(), 1);
        }
    }

    #[test]
    fn workspace_aliases_are_resolved_at_the_actual_consumer() {
        let workspace: toml::Value = toml::from_str(
            "renamed = { package = 'oer-soc-espressif-esp32s31-pac', path = 'pac' }",
        )
        .unwrap();
        let consumer: toml::Value =
            toml::from_str("[dependencies]\nrenamed = { workspace = true }").unwrap();
        let mut found = Vec::new();
        inspect(
            "hil/probes/other-facts",
            &consumer,
            Some(&workspace),
            &mut found,
        );
        assert_eq!(found.len(), 1);
    }
}

/// A block that is a unit is the component `block` of its directory in
/// `ip/<vendor>/`, whatever its package is named, and stands on `portable/`
/// alone: the chip stands on it, never it on a chip.
#[test]
fn a_unit_is_bound_to_no_chip_and_the_chip_stands_on_it() {
    assert_eq!(role("ip/espressif/timg/block"), Some(Role::Unit));
    assert_eq!(role("ip/another/block/block"), Some(Role::Unit));
    assert_eq!(role("ip/ap-memory/octal-psram/block"), Some(Role::Unit));
    for part in [
        "ip/espressif/timg",
        "ip/espressif/timg/facts",
        "ip/espressif/block",
    ] {
        assert_eq!(role(part), None, "{part}");
    }
    let unit = "ip/espressif/timg/block";
    for from in [Role::Pac, Role::Hal, Role::IpDriver] {
        assert!(role_allows(from, Role::Unit, unit), "{from:?}");
    }
    assert!(role_allows(
        Role::Unit,
        Role::HardwareAccess,
        "portable/machine/mmio"
    ));
    assert!(role_allows(
        Role::Unit,
        Role::Portable,
        "portable/values/bounded"
    ));
    for (to, path) in [
        (Role::Pac, "soc/espressif/esp32s31/pac"),
        (Role::Hal, "soc/espressif/esp32s31/hal"),
        (Role::Ip, "soc/espressif/esp32s31/ip/pmu/block"),
        (Role::Unit, unit),
        (Role::Facts, "soc/espressif/esp32s31/knowledge"),
    ] {
        assert!(!role_allows(Role::Unit, to, path), "{path}");
    }
    // A chip's own block stands on its PAC, never on a unit.
    assert!(!role_allows(Role::Ip, Role::Unit, unit));
}

/// A model is the component `model` of its unit's or its block's directory,
/// whatever its package is named.
#[test]
fn a_model_is_the_model_component_of_its_unit_s_directory() {
    assert_eq!(
        role("soc/espressif/esp32s31/ip/memspi3/model"),
        Some(Role::BlockModel)
    );
    assert_eq!(role("ip/another/unit/model"), Some(Role::UnitModel));
    assert_eq!(
        role("soc/espressif/esp32s31/ip/memspi3/block"),
        Some(Role::Ip)
    );
    assert_eq!(role("soc/espressif/esp32s31/ip/memspi3"), None);
    assert_eq!(
        role("soc/espressif/esp32s31/testing/models"),
        Some(Role::ChipModels)
    );
    assert_eq!(role("ip/another/unit/model/extra"), None);
}

/// A unit's model stands on its unit, values and the journal; a chip's
/// block's on the PAC, its block and the journal; the chip's composition joins
/// them.
#[test]
fn the_models_edges_keep_a_unit_s_model_off_the_chip() {
    assert!(role_allows(
        Role::BlockModel,
        Role::Pac,
        "soc/espressif/esp32s31/pac"
    ));
    assert!(role_allows(
        Role::BlockModel,
        Role::TestSupport,
        "portable/machine/model"
    ));
    assert!(!role_allows(Role::BlockModel, Role::Unit, "ip/v/u/block"));
    assert!(!role_allows(
        Role::BlockModel,
        Role::UnitModel,
        "ip/v/u/model"
    ));
    assert!(role_allows(Role::UnitModel, Role::Unit, "ip/v/u/block"));
    assert!(role_allows(
        Role::UnitModel,
        Role::TestSupport,
        "portable/machine/model"
    ));
    assert!(!role_allows(
        Role::UnitModel,
        Role::Pac,
        "soc/espressif/esp32s31/pac"
    ));
    assert!(!role_allows(Role::Unit, Role::UnitModel, "ip/v/u/model"));
    assert!(role_allows(
        Role::ChipModels,
        Role::UnitModel,
        "ip/v/u/model"
    ));
    assert!(role_allows(
        Role::ChipModels,
        Role::BlockModel,
        "soc/espressif/esp32s31/ip/b/model"
    ));
    assert!(!role_allows(
        Role::Ip,
        Role::BlockModel,
        "soc/espressif/esp32s31/ip/b/model"
    ));
    assert!(!role_allows(
        Role::IpDriver,
        Role::UnitModel,
        "ip/v/u/model"
    ));
}
