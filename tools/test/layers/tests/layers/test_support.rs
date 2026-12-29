//! What is for tests alone reaches tests alone.

use crate::roles::{ProtocolRole, Role, role, role_allows, role_by_package};
use crate::tree::{
    dependency_entries, feature_enables_test_support, feature_names_dependency, packages,
    read_toml, root,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The feature through which a package gives its tests' support to the
/// tests of the packages above it.
pub(crate) const TEST_SUPPORT: &str = "test-support";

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
            Some(
                Role::TestSupport
                    | Role::ChipModels
                    | Role::ChipRadio
                    | Role::BlockModel
                    | Role::UnitModel
            )
        ) || matches!(
            role(path),
            Some(
                Role::Tool
                    | Role::TestSupport
                    | Role::ChipModels
                    | Role::ChipRadio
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
    // The radios of a test are a test's own code, which no product package
    // reaches (`no_product_package_depends_on_a_conformance_suite_or_a_model`).
    if matches!(
        role(path),
        Some(
            Role::Tool
                | Role::TestSupport
                | Role::ChipModels
                | Role::ChipRadio
                | Role::BlockModel
                | Role::UnitModel
                | Role::Protocol(ProtocolRole::Radios)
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

/// `soc/<vendor>/<soc>/testing/radio` makes the radio of what only the PAC's partitions give on the chip: a normal
/// dependency on it is a host tool's alone.
#[test]
fn the_radio_of_a_test_is_taken_by_tests_and_host_tools() {
    let radio = "soc/espressif/esp32s31/testing/radio";
    assert_eq!(role(radio), Some(Role::ChipRadio));
    let taken = |by: &str, table: &str, optional: bool| {
        let manifest = toml::from_str(&format!(
            "[{table}]\nradio = {{ path = \"radio\", optional = {optional} }}\n\
             [features]\ntest-support = [\"dep:radio\"]\n"
        ))
        .expect("a manifest");
        let workspace = toml::Value::Table(toml::Table::new());
        let of = |name: &str| (name == "radio").then_some(Role::ChipRadio);
        test_support_breaches(by, &manifest, &workspace, of)
    };
    let driver = "soc/espressif/esp32s31/drivers/radio/phy";
    assert!(!taken(driver, "dependencies", false).is_empty());
    assert!(!taken(driver, "dependencies", true).is_empty());
    assert!(taken(driver, "dev-dependencies", false).is_empty());
    assert!(taken("tools/vendor/run", "dependencies", false).is_empty());
    // The HAL's own `test-support` may name a model; what stands on the HAL it never takes.
    assert!(!role_allows(Role::Hal, Role::ChipRadio, radio));
    assert!(!role_allows(Role::HardwareDriver, Role::ChipRadio, radio));
    assert!(!role_allows(Role::Composition, Role::ChipRadio, radio));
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
        Role::Application,
        Role::ObservationContract,
        Role::HilProtocol,
        Role::HilAgent,
        Role::HilBinding,
        Role::HilChipAgent,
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
    // The radios of a test take a dependency's test-support, and no
    // test support of the chip.
    let radios = "protocols/ieee80211/testing/radios";
    let found = breaches(radios, tool);
    assert!(found.contains(&format!("{radios}: only the HAL takes support")));
    assert!(!found.contains(&format!("{radios}: below is taken with test-support")));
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
            let radios = role(path) == Some(Role::Protocol(ProtocolRole::Radios));
            for (package, feature) in &reaching {
                for table in ["dependencies", "build-dependencies"] {
                    if !radios && enables_feature(manifest, workspace, table, package, feature) {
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
/// `ResetMac::for_journal` among them, which make what only an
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
        // image (`tools/vendor/run`), and the radio of a test is a test's code, which no product
        // package takes ([`the_radio_of_a_test_is_taken_by_tests_and_host_tools`]).
        let tool = matches!(role(path), Some(Role::Tool | Role::ChipRadio));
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
    r#"target_feature="f""#,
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
