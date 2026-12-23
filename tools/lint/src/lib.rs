//! The two passes as data: what `cargo metadata` says of the workspace,
//! which of its packages are an image's code, and the arguments of each
//! pass. The program `cargo lint` starts them; the layer tests read which
//! code is an image's here.

#![forbid(unsafe_code)]

use std::fmt;

/// The roots of the host's code: the developer's machine, the stand and
/// the scenarios' host programs.
const HOST: [&str; 8] = [
    "os/",
    "analysis/",
    "build/",
    "board/",
    "lab/",
    "tools/",
    "hil/host/",
    "hil/scenarios/",
];

/// Whether the package at `path`, relative to the workspace's root, is an
/// image's code: what an image is built of. The host's code is not, nor is
/// a host model of hardware or a testing package.
pub fn image_code(path: &str) -> bool {
    let model = path
        .rsplit('/')
        .next()
        .is_some_and(|last| last == "model" || last == "models");
    !HOST.iter().any(|root| path.starts_with(root))
        && !path.split('/').any(|part| part == "testing")
        && !model
}

/// Why the two passes cannot be planned.
#[derive(Debug, Eq, PartialEq)]
pub enum Refusal {
    /// `cargo metadata` printed what is not its JSON, or lacks this member.
    Metadata(&'static str),
    /// The root manifest's image list gives a lint a level the second pass
    /// does not raise it to.
    Level { lint: String, level: String },
    /// No package of the workspace has this name.
    Package(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Metadata(member) => write!(f, "cargo metadata: no {member}"),
            Self::Level { lint, level } => write!(
                f,
                "[workspace.metadata.open-radio.image-lints]: {lint} is \"{level}\", and the \
                 list holds only \"deny\""
            ),
            Self::Package(name) => write!(f, "no package {name} in the workspace"),
        }
    }
}

impl std::error::Error for Refusal {}

/// The workspace as the two passes read it.
#[derive(Debug, Eq, PartialEq)]
pub struct Workspace {
    /// Each package's name with its directory relative to the root, by
    /// name.
    packages: Vec<(String, String)>,
    /// An image's lints, each with its tool (`clippy::unwrap_used`), by
    /// name.
    image_lints: Vec<String>,
}

/// The workspace `cargo metadata --no-deps` describes in `metadata`.
///
/// # Errors
///
/// A [`Refusal`] where the text is not that JSON, or the image list holds
/// a level other than `deny`.
pub fn workspace(metadata: &[u8]) -> Result<Workspace, Refusal> {
    let metadata: serde_json::Value =
        serde_json::from_slice(metadata).map_err(|_| Refusal::Metadata("JSON"))?;
    let root = metadata
        .get("workspace_root")
        .and_then(serde_json::Value::as_str)
        .ok_or(Refusal::Metadata("workspace_root"))?;
    let mut packages = Vec::new();
    for package in metadata
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .ok_or(Refusal::Metadata("packages"))?
    {
        let name = package
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or(Refusal::Metadata("name of a package"))?;
        let directory = package
            .get("manifest_path")
            .and_then(serde_json::Value::as_str)
            .and_then(|manifest| manifest.strip_prefix(root))
            .and_then(|manifest| manifest.strip_suffix("Cargo.toml"))
            .ok_or(Refusal::Metadata("manifest_path below the root"))?;
        packages.push((name.to_owned(), directory.trim_matches('/').to_owned()));
    }
    packages.sort();
    let tools = metadata
        .pointer("/metadata/open-radio/image-lints")
        .and_then(serde_json::Value::as_object)
        .ok_or(Refusal::Metadata("metadata.open-radio.image-lints"))?;
    let mut image_lints = Vec::new();
    for (tool, lints) in tools {
        for (lint, level) in lints
            .as_object()
            .ok_or(Refusal::Metadata("table of an image's lints"))?
        {
            let lint = format!("{tool}::{lint}");
            if level.as_str() != Some("deny") {
                return Err(Refusal::Level {
                    lint,
                    level: level
                        .as_str()
                        .map_or_else(|| level.to_string(), str::to_owned),
                });
            }
            image_lints.push(lint);
        }
    }
    image_lints.sort();
    Ok(Workspace {
        packages,
        image_lints,
    })
}

impl Workspace {
    /// The names of the packages that are an image's code.
    pub fn image_packages(&self) -> impl Iterator<Item = &str> {
        self.packages
            .iter()
            .filter(|(_, path)| image_code(path))
            .map(|(name, _)| name.as_str())
    }

    /// What the second pass gives Clippy after `--`: each of an image's
    /// lints, denied.
    pub fn image_flags(&self) -> Vec<String> {
        self.image_lints
            .iter()
            .flat_map(|lint| [String::from("-D"), lint.clone()])
            .collect()
    }
}

/// Cargo's arguments for the two passes.
#[derive(Debug, Eq, PartialEq)]
pub struct Passes {
    /// The rules of all code and of all tests, over every target of the
    /// packages named.
    pub common: Vec<String>,
    /// The rules of an image's code, over the code alone of those of the
    /// packages named that are an image's; none where none of them is.
    pub image: Option<Vec<String>>,
}

/// The two passes over the packages `named`, or over the whole workspace
/// where none is named.
///
/// # Errors
///
/// [`Refusal::Package`] for a name the workspace does not have.
pub fn passes(workspace: &Workspace, named: &[String]) -> Result<Passes, Refusal> {
    let warnings = ["--", "-D", "warnings"].map(String::from);
    let mut common = vec![String::from("clippy"), String::from("--all-targets")];
    let mut image = vec![String::from("clippy"), String::from("--no-deps")];
    let mut any = false;
    for name in named {
        let (_, path) = workspace
            .packages
            .iter()
            .find(|(package, _)| package == name)
            .ok_or_else(|| Refusal::Package(name.clone()))?;
        common.extend([String::from("-p"), name.clone()]);
        if image_code(path) {
            image.extend([String::from("-p"), name.clone()]);
            any = true;
        }
    }
    if named.is_empty() {
        common.push(String::from("--workspace"));
        for name in workspace.image_packages() {
            image.extend([String::from("-p"), name.to_owned()]);
            any = true;
        }
    }
    common.extend(warnings.clone());
    image.extend(warnings);
    image.extend(workspace.image_flags());
    Ok(Passes {
        common,
        image: any.then_some(image),
    })
}

#[cfg(test)]
mod tests {
    use super::{Passes, Refusal, image_code, passes, workspace};

    const METADATA: &str = r#"{
        "workspace_root": "/r",
        "packages": [
            { "name": "oer-tools-fw", "manifest_path": "/r/tools/fw/Cargo.toml" },
            { "name": "oer-portable-values-bounded", "manifest_path": "/r/portable/values/bounded/Cargo.toml" },
            { "name": "oer", "manifest_path": "/r/oer/Cargo.toml" },
            { "name": "oer-ip-espressif-ecc-model", "manifest_path": "/r/ip/espressif/ecc/model/Cargo.toml" }
        ],
        "metadata": { "open-radio": { "image-lints": { "clippy": {
            "unwrap_used": "deny",
            "panic": "deny"
        } } } }
    }"#;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn an_images_code_is_what_an_image_is_built_of() {
        for path in [
            "portable/values/bounded",
            "protocols/ieee80211/wire",
            "ip/espressif/ecc/block",
            "soc/espressif/esp32s31/hal",
            "oer",
            "examples/blink",
            "hil/agent",
            "hil/services/aes",
            "hil/images/station",
            "hil/probes/esp32s31-boot-smoke",
        ] {
            assert!(image_code(path), "{path}");
        }
        for path in [
            "os/process",
            "analysis/elf",
            "build/chip/facts",
            "board/device",
            "lab/service",
            "tools/fw",
            "hil/host/link",
            "hil/scenarios/aes",
            "ip/espressif/ecc/model",
            "soc/espressif/esp32s31/testing/models",
            "protocols/ieee80211/testing/conformance",
            "portable/time/model",
        ] {
            assert!(!image_code(path), "{path}");
        }
    }

    #[test]
    fn the_whole_workspace_is_both_passes_and_the_second_names_an_images_packages() {
        let workspace = workspace(METADATA.as_bytes()).expect("the metadata");
        assert_eq!(
            passes(&workspace, &[]),
            Ok(Passes {
                common: words(&[
                    "clippy",
                    "--all-targets",
                    "--workspace",
                    "--",
                    "-D",
                    "warnings"
                ]),
                image: Some(words(&[
                    "clippy",
                    "--no-deps",
                    "-p",
                    "oer",
                    "-p",
                    "oer-portable-values-bounded",
                    "--",
                    "-D",
                    "warnings",
                    "-D",
                    "clippy::panic",
                    "-D",
                    "clippy::unwrap_used",
                ])),
            })
        );
    }

    #[test]
    fn a_named_package_is_in_the_second_pass_only_where_it_is_an_images_code() {
        let workspace = workspace(METADATA.as_bytes()).expect("the metadata");
        let host = passes(
            &workspace,
            &words(&["oer-tools-fw", "oer-ip-espressif-ecc-model"]),
        )
        .expect("two host packages");
        assert_eq!(
            host.common,
            words(&[
                "clippy",
                "--all-targets",
                "-p",
                "oer-tools-fw",
                "-p",
                "oer-ip-espressif-ecc-model",
                "--",
                "-D",
                "warnings",
            ])
        );
        assert_eq!(host.image, None);
        let both = passes(&workspace, &words(&["oer-tools-fw", "oer"])).expect("one of each");
        assert_eq!(
            both.image.as_deref().and_then(|image| image.get(..4)),
            Some(words(&["clippy", "--no-deps", "-p", "oer"]).as_slice())
        );
    }

    #[test]
    fn a_name_the_workspace_lacks_and_a_level_the_list_does_not_hold_are_refused() {
        let workspace_ = workspace(METADATA.as_bytes()).expect("the metadata");
        assert_eq!(
            passes(&workspace_, &words(&["oer-nothing"])),
            Err(Refusal::Package(String::from("oer-nothing")))
        );
        let warned = METADATA.replace(r#""panic": "deny""#, r#""panic": "warn""#);
        assert_eq!(
            workspace(warned.as_bytes()),
            Err(Refusal::Level {
                lint: String::from("clippy::panic"),
                level: String::from("warn"),
            })
        );
        let without = METADATA.replace("image-lints", "other");
        assert_eq!(
            workspace(without.as_bytes()),
            Err(Refusal::Metadata("metadata.open-radio.image-lints"))
        );
        assert_eq!(workspace(b"{"), Err(Refusal::Metadata("JSON")));
    }
}
