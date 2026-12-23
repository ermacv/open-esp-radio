//! The passes as data: what `cargo metadata` says of the workspace,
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

/// Why the passes cannot be planned.
#[derive(Debug, Eq, PartialEq)]
pub enum Refusal {
    /// `cargo metadata` printed what is not its JSON, or lacks this member.
    Metadata(&'static str),
    /// A list of the root manifest gives a lint a level no pass raises it
    /// to.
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
                "[workspace.metadata.open-radio]: {lint} is \"{level}\", and the lists hold \
                 only \"deny\""
            ),
            Self::Package(name) => write!(f, "no package {name} in the workspace"),
        }
    }
}

impl std::error::Error for Refusal {}

/// The workspace as the passes read it.
#[derive(Debug, Eq, PartialEq)]
pub struct Workspace {
    /// Each package's name with its directory relative to the root, by
    /// name.
    packages: Vec<(String, String)>,
    /// The lints of all code without its tests, each with its tool
    /// (`clippy::unwrap_used`), by name.
    code_lints: Vec<String>,
    /// The lints of an image's code alone, the same way.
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
    Ok(Workspace {
        packages,
        code_lints: listed(&metadata, "code-lints")?,
        image_lints: listed(&metadata, "image-lints")?,
    })
}

/// The lints of the list `list` of the root manifest, each with its tool, by
/// name.
fn listed(metadata: &serde_json::Value, list: &'static str) -> Result<Vec<String>, Refusal> {
    let tools = metadata
        .pointer("/metadata/open-radio")
        .and_then(|lists| lists.get(list))
        .and_then(serde_json::Value::as_object)
        .ok_or(Refusal::Metadata(list))?;
    let mut found = Vec::new();
    for (tool, lints) in tools {
        for (lint, level) in lints.as_object().ok_or(Refusal::Metadata(list))? {
            let lint = format!("{tool}::{lint}");
            if level.as_str() != Some("deny") {
                return Err(Refusal::Level {
                    lint,
                    level: level
                        .as_str()
                        .map_or_else(|| level.to_string(), str::to_owned),
                });
            }
            found.push(lint);
        }
    }
    found.sort();
    Ok(found)
}

/// `lints` as Clippy's arguments: each denied.
fn denied(lints: &[String]) -> impl Iterator<Item = String> {
    lints
        .iter()
        .flat_map(|lint| [String::from("-D"), lint.clone()])
}

impl Workspace {
    /// The names of the packages that are an image's code.
    pub fn image_packages(&self) -> impl Iterator<Item = &str> {
        self.packages
            .iter()
            .filter(|(_, path)| image_code(path))
            .map(|(name, _)| name.as_str())
    }

    /// What an image's code is given after `--`: the lints of all code
    /// without its tests and those of an image's alone, each denied.
    pub fn image_flags(&self) -> Vec<String> {
        denied(&self.code_lints)
            .chain(denied(&self.image_lints))
            .collect()
    }
}

/// Cargo's arguments for each pass. A package is in two: the first, and
/// one of the others.
#[derive(Debug, Eq, PartialEq)]
pub struct Passes {
    /// The rules of all code and of all tests, over every target of the
    /// packages named.
    pub common: Vec<String>,
    /// The rules of code without its tests, over the packages named that are
    /// not an image's; none where none of them is.
    pub code: Option<Vec<String>>,
    /// The same rules and an image's own, over the packages named that are an
    /// image's; none where none of them is.
    pub image: Option<Vec<String>>,
}

/// The pass that gives `flags` to the code alone of `packages`.
fn over_code(packages: &[&str], flags: impl Iterator<Item = String>) -> Option<Vec<String>> {
    (!packages.is_empty()).then(|| {
        ["clippy", "--no-deps"]
            .into_iter()
            .chain(packages.iter().flat_map(|name| ["-p", *name]))
            .chain(["--"])
            .map(str::to_owned)
            .chain(flags)
            .collect()
    })
}

/// The passes over the packages `named`, or over the whole workspace
/// where none is named. None denies warnings itself: `[workspace.lints]`
/// does, in every package.
///
/// # Errors
///
/// [`Refusal::Package`] for a name the workspace does not have.
pub fn passes(workspace: &Workspace, named: &[String]) -> Result<Passes, Refusal> {
    let mut common = vec![String::from("clippy"), String::from("--all-targets")];
    let mut chosen = Vec::new();
    for name in named {
        let package = workspace
            .packages
            .iter()
            .find(|(package, _)| package == name)
            .ok_or_else(|| Refusal::Package(name.clone()))?;
        common.extend([String::from("-p"), name.clone()]);
        chosen.push(package);
    }
    if named.is_empty() {
        common.push(String::from("--workspace"));
        chosen.extend(&workspace.packages);
    }
    let of = |images: bool| -> Vec<&str> {
        chosen
            .iter()
            .filter(|(_, path)| image_code(path) == images)
            .map(|(name, _)| name.as_str())
            .collect()
    };
    Ok(Passes {
        common,
        code: over_code(&of(false), denied(&workspace.code_lints)),
        image: over_code(&of(true), workspace.image_flags().into_iter()),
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
        "metadata": { "open-radio": {
            "code-lints": { "clippy": { "unwrap_used": "deny", "panic": "deny" } },
            "image-lints": { "clippy": { "exit": "deny" } }
        } }
    }"#;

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

    /// The two packages of the metadata that are not an image's code.
    const CODE: &str = "clippy --no-deps -p oer-ip-espressif-ecc-model -p oer-tools-fw -- \
                        -D clippy::panic -D clippy::unwrap_used";
    const IMAGE: &str = "clippy --no-deps -p oer -p oer-portable-values-bounded -- \
                         -D clippy::panic -D clippy::unwrap_used -D clippy::exit";

    fn split(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_whole_workspace_is_one_pass_and_each_package_one_more_by_its_kind() {
        let workspace = workspace(METADATA.as_bytes()).expect("the metadata");
        assert_eq!(
            passes(&workspace, &[]),
            Ok(Passes {
                common: split("clippy --all-targets --workspace"),
                code: Some(split(CODE)),
                image: Some(split(IMAGE)),
            })
        );
    }

    #[test]
    fn a_named_package_is_in_the_first_pass_and_in_the_one_of_its_kind() {
        let workspace = workspace(METADATA.as_bytes()).expect("the metadata");
        assert_eq!(
            passes(&workspace, &split("oer-tools-fw")),
            Ok(Passes {
                common: split("clippy --all-targets -p oer-tools-fw"),
                code: Some(split(
                    "clippy --no-deps -p oer-tools-fw -- -D clippy::panic -D clippy::unwrap_used"
                )),
                image: None,
            })
        );
        assert_eq!(
            passes(&workspace, &split("oer")),
            Ok(Passes {
                common: split("clippy --all-targets -p oer"),
                code: None,
                image: Some(split(
                    "clippy --no-deps -p oer -- \
                     -D clippy::panic -D clippy::unwrap_used -D clippy::exit"
                )),
            })
        );
    }

    #[test]
    fn a_name_the_workspace_lacks_and_a_level_the_list_does_not_hold_are_refused() {
        let workspace_ = workspace(METADATA.as_bytes()).expect("the metadata");
        assert_eq!(
            passes(&workspace_, &split("oer-nothing")),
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
        for list in ["code-lints", "image-lints"] {
            assert_eq!(
                workspace(METADATA.replace(list, "other").as_bytes()),
                Err(Refusal::Metadata(list))
            );
        }
        assert_eq!(workspace(b"{"), Err(Refusal::Metadata("JSON")));
    }
}
