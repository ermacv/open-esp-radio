//! The layers of each protocol, and what a protocol takes from outside.

use crate::edges::{Deviation, Edge, deviation_differences};
use crate::roles::{ProtocolRole, Role, role, workspace_roles};
use crate::sans_io::forbidden_paths;
use crate::tree::{
    Built, Member, member, normal_dependencies, root, scoped_dependencies,
    workspace_dependency_graph, workspace_members, workspace_package_paths,
};
use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The IEEE 802.11 cores above the lower-MAC port.
const IEEE80211_CORES: [&str; 7] = [
    "oer-protocols-ieee80211-core-upper-mac",
    "oer-protocols-ieee80211-core-security-rsn",
    "oer-protocols-ieee80211-core-roles-sta",
    "oer-protocols-ieee80211-core-roles-ap",
    "oer-protocols-ieee80211-core-arbiter",
    "oer-protocols-ieee80211-core-controller",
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

/// The workspace packages among `dependencies` outside `allowed`, judged by
/// name or by directory.
pub(crate) fn disallowed_workspace_dependencies(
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
            "oer-soc-espressif-esp32s31-root".into(),
            "soc/espressif/esp32s31/root".into(),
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
hal = { package = "oer-soc-espressif-esp32s31-root", version = "1", optional = true }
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
            "oer-soc-espressif-esp32s31-root (soc/espressif/esp32s31/root)",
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

/// Direct normal uses of external async crates and of the RustCrypto AES
/// cipher. Transitive dependencies of the network stack and bt-hci are
/// outside this rule; dev dependencies are outside `Member::dependencies`.
fn external_crate_allowed(path: &str, role: Role, dependency: &str) -> bool {
    match dependency {
        "embassy-futures" => !matches!(
            role,
            Role::Facts
                | Role::Pac
                | Role::Root
                | Role::CoreSidePolicy
                | Role::Protocol(ProtocolRole::Wire | ProtocolRole::Cipher | ProtocolRole::Core)
        ),
        "embassy-sync" | "embassy-time" | "embassy-time-driver" | "bt-hci" => false,
        // The RustCrypto cipher is a product dependency of the software AES
        // engine alone; a host tool may take it as its reference.
        "aes" => path.starts_with("portable/crypto/software/") || role == Role::Tool,
        // The RustCrypto hashes are the software hash engine's alone, and HMAC's algorithm is
        // `oer-portable-crypto-modes`'. The probe measures the compressions beside the
        // accelerator.
        "sha1" | "sha2" => {
            path.starts_with("portable/crypto/software/")
                || path == "hil/probes/esp32s31-ecc-facts"
                || role == Role::Tool
        }
        "hmac" | "pbkdf2" => role == Role::Tool,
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
/// dependency: the observer of a chip's owner, trace records, transport serialization, HIL and the network
/// codec. Its owners report to the sink their caller lends a call
/// (`oer-portable-records-contracts-events`); a composition or an image chooses what an event becomes and how
/// it leaves the device. Network fields reach it only through the bridge
/// (`protocols/bridges/ieee80211-ethernet`).
fn ieee80211_foreign_dependency(dependency: &str) -> bool {
    matches!(
        dependency,
        "oer-portable-records-contracts-observer"
            | "oer-portable-records-trace"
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
            "oer-portable-values-power",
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
observer = { package = "oer-portable-records-contracts-observer", path = "../../../portable/records/contracts/observer" }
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
            "oer-portable-records-contracts-observer",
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
    for dependency in ["embassy-time", "embassy-time-driver", "bt-hci"] {
        for path in [
            "portable/time/contracts/clock",
            "protocols/ieee80211/runtime",
            "soc/espressif/esp32s31/root",
            "soc/espressif/family/platform/executor",
            "lab/fixture",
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
        "lab/fixture",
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
        "ip/espressif/aes/driver",
        "hil/services/aes",
        "hil/probes/esp32s31-port",
        "portable/crypto/contracts/engine",
        "portable/crypto/modes",
    ] {
        assert!(
            !external_crate_allowed(path, role(path).unwrap(), "aes"),
            "{path} -> aes"
        );
    }
    // The hashes: the software engine, the probe that measures them and host tools; the security
    // core, the algorithms over an engine and the driver take none.
    for (path, dependency) in [
        ("portable/crypto/software/hash", "sha1"),
        ("portable/crypto/software/hash", "sha2"),
        ("hil/probes/esp32s31-ecc-facts", "sha1"),
        ("hil/scenarios/ecc-facts", "hmac"),
    ] {
        assert!(
            external_crate_allowed(path, role(path).unwrap(), dependency),
            "{path} -> {dependency}"
        );
    }
    for path in [
        "protocols/ieee80211/core/security/rsn",
        "portable/crypto/modes",
        "ip/espressif/sha/driver",
    ] {
        for dependency in ["sha1", "sha2", "hmac", "pbkdf2"] {
            assert!(
                !external_crate_allowed(path, role(path).unwrap(), dependency),
                "{path} -> {dependency}"
            );
        }
    }
    // P-256: the software curve engine, the probe that measures it and host
    // tools; the security core, a role, a driver and the operations' contract
    // take none of it.
    for path in [
        "portable/crypto/software/curve",
        "ip/espressif/ecc/model",
        "hil/probes/esp32s31-ecc-facts",
        "lab/fixture",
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
        "ip/espressif/ecc/driver",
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
        ("soc/espressif/esp32s31/pac", false),
        ("soc/espressif/esp32s31/root", false),
        ("protocols/ieee80211/runtime", true),
        ("protocols/ieee80211/contracts/lower-mac", true),
        ("protocols/network/testing/model", true),
        ("hil/probes/esp32s31-flash-reset", true),
        ("lab/fixture", true),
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
        } else {
            // Not a source.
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

/// Every network package and the workspace packages it may take, normal or
/// build: the codec stands on `oer-portable-values-wire` and the IEEE 802 wire alone
/// and the contract on the two.
const NETWORK_LAYERS: [(&str, &[&str]); 7] = [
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
        &[
            "oer-portable-time-values",
            "oer-portable-values-bounded",
            "oer-protocols-ieee802-wire",
            "oer-protocols-network-wire",
        ],
    ),
    (
        "protocols/network/core",
        &[
            "oer-portable-memory-hand-over",
            "oer-portable-values-bounded",
            "oer-portable-records-contracts-events",
            "oer-portable-time-chance",
            "oer-portable-time-values",
            "oer-portable-values-wire",
            "oer-protocols-ieee802-wire",
            "oer-protocols-network-contracts-ethernet",
            "oer-protocols-network-wire",
            "oer-portable-memory-placement",
        ],
    ),
    // An application's protocol: it stands on its messages alone, and knows neither the network's core nor its sockets.
    (
        "protocols/network/mdns/core",
        &[
            "oer-portable-memory-placement",
            "oer-portable-time-chance",
            "oer-portable-time-values",
            "oer-portable-values-bounded",
            "oer-protocols-network-wire",
        ],
    ),
    // Its program stands over a socket, so it knows the network's runtime and what that says of the core.
    (
        "protocols/network/mdns/runtime",
        &[
            "oer-portable-memory-hand-over",
            "oer-portable-memory-placement",
            "oer-portable-time-contracts-clock",
            "oer-portable-time-values",
            "oer-portable-values-bounded",
            "oer-protocols-network-contracts-ethernet",
            "oer-protocols-network-core",
            "oer-protocols-network-mdns-core",
            "oer-protocols-network-runtime",
            "oer-protocols-network-wire",
        ],
    ),
    (
        "protocols/network/runtime",
        &[
            "oer-portable-memory-placement",
            "oer-portable-values-bounded",
            "oer-portable-time-contracts-clock",
            "oer-portable-records-contracts-events",
            "oer-portable-memory-hand-over",
            "oer-portable-time-values",
            "oer-portable-values-counter",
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
