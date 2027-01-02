//! A package is named by its path.

use crate::tree::{
    Built, Member, TREE, has_binary, member, packages, read_toml, root, workspace_members,
};
use oer_host_os_files::Memory;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;
use std::path::Path;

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
/// included; what an application names (`oer/`) is `oer`.
pub(crate) fn expected_name(path: &str) -> String {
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
            "hil/probes/esp32s31-hart-1",
            "oer-hil-probes-esp32s31-hart-1",
        ),
        ("hil/scenarios/aes", "oer-hil-scenarios-aes"),
        ("hil/services/aes", "oer-hil-services-aes"),
        ("hil/scenarios/wifi-port", "oer-hil-scenarios-wifi-port"),
        ("hil/services/wifi-port", "oer-hil-services-wifi-port"),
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
            "hil/probes/esp32s31-hart-1",
            "oer-hil-probes-esp32s31-hart-1",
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
