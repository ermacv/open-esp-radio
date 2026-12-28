//! Who may wait, and who may settle.

use crate::edges::Edge;
use crate::roles::{Role, role};
use crate::source::{count_differences, marker_counts, production_file_markers, waiting};
use crate::tree::{TREE, crate_roots, packages, read_toml, root, scoped_dependencies};
use oer_os_files::{FileSystem, Host, Memory};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Who may make the one busy-wait of a driver: hardware code. A unit of `ip/` and its driver,
/// the chip's HAL, IP blocks, drivers and radio crates, the family's boot (its bounded
/// wait is a device's wait), drivers and radio crates, the probes, and
/// the tests' time for its counter.
fn may_settle(path: &str) -> bool {
    path == "soc/espressif/esp32s31/hal"
        || path == "soc/espressif/family/boot"
        || matches!(role(path), Some(Role::ChipBlock | Role::Unit | Role::UnitDriver))
        || path.starts_with("soc/espressif/esp32s31/drivers/")
        || path.starts_with("soc/espressif/family/drivers/")
        || path.starts_with("soc/espressif/family/radio/")
        || path.starts_with("hil/probes/")
        || path == "portable/time/model"
        // The register journal is its run's counter: a test's time, as the
        // virtual clock is.
        || path == "portable/machine/model"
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
        "ip/espressif/wifi-mac/block",
        "ip/espressif/ecc/driver",
        "soc/espressif/esp32s31/hal",
        "ip/espressif/aes/driver",
        "ip/espressif/sha/driver",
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
        "soc/espressif/esp32s31/interrupt-table",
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
pub(crate) fn waits_by_its_dependencies(name: &str) -> bool {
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
/// under `protocols/` but a bridge, whose ends tell each other, a runtime, a model, an agent, the
/// device's half of the host link, a package under `testing/` and [`CONTRACTS_THAT_WAKE`]. They take inputs and return
/// actions as values; the set is computed, so a new core is covered the day
/// it appears.
fn must_not_wait(path: &str) -> bool {
    let Some(below) = path.strip_prefix("protocols/") else {
        return false;
    };
    let leaf = below.rsplit('/').next().unwrap_or(below);
    !["runtime", "model", "agent", "device"].contains(&leaf)
        && !below.starts_with("bridges/")
        && !below.split('/').any(|part| part == "testing")
        && !CONTRACTS_THAT_WAKE.contains(&path)
}

/// The production files of a package that must not wait which still do,
/// with their exact marker counts and the change that removes each. The
/// list only shrinks: a lower count lowers its entry, and a file without
/// markers leaves it. No new file belongs here.
const WAITING_DEVIATIONS: &[(&str, usize, &str)] = &[];

/// The identifiers of waiting: an `async` item and the task vocabulary.
pub(crate) const WAITING: [&str; 5] = ["async", "Future", "Poll", "Waker", "Context"];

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
        "protocols/bridges/ieee80211-ethernet",
        "protocols/network/contracts/ethernet",
        "protocols/example/model",
        "protocols/hil/agent",
        "protocols/host-link/device",
        "protocols/ieee80211/testing/conformance",
        "protocols/ieee80211/testing/radios",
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
