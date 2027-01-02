//! The passes as data: what `cargo metadata` says of the workspace,
//! which of its packages are an image's code, and the arguments of each
//! pass. The program `cargo lint` starts them; the layer tests read which
//! code is an image's here.

#![forbid(unsafe_code)]

use std::fmt;

/// The roots of the host's code: the developer's machine, the stand and
/// the scenarios' host programs.
const HOST: [&str; 8] = [
    "host-os/",
    "analysis/",
    "build/",
    "board/",
    "lab/",
    "tools/",
    "hil/host/",
    "hil/scenarios/",
];

/// The roots of the programs over the application entry: each turns on the
/// features of `oer` that it needs.
const PROGRAMS: [&str; 2] = ["examples/", "hil/images/"];

/// The chip of the application entry the pass for the chip selects, as the
/// image pipeline does from the board, and the target its images are built
/// for (`soc/espressif/esp32s31/facts/chip.toml`; a test compares them).
const CHIP: &str = "esp32s31";
pub const TARGET: &str = "riscv32imafc-unknown-none-elf";
/// The application entry's package.
const ENTRY: &str = "oer";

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
    /// The pass for the chip is of packages named, and none is.
    Unnamed,
    /// This package is no image's code: the chip never builds it.
    Host(String),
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
            Self::Unnamed => write!(f, "--chip takes the packages to check, each with -p"),
            Self::Host(name) => write!(f, "{name} is the host's code: the chip never builds it"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A package of the workspace.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Package {
    name: String,
    /// Its directory, relative to the root.
    path: String,
    /// The names of what it depends on, of every kind and target.
    dependencies: Vec<String>,
}

impl Package {
    /// Whether it is a program over the application entry. Cargo gives a
    /// package the features that all the packages of one call ask of it, so
    /// such a program beside another has parts of `oer` that it never asked
    /// for: it is checked alone, as it is built.
    fn is_checked_alone(&self) -> bool {
        PROGRAMS.iter().any(|root| self.path.starts_with(root))
    }

    /// Whether it compiles for the chip only beside the application entry
    /// with a chip: the entry and what depends on it take the chip from the
    /// entry's feature, a package of the family from the port that chip's platform
    /// fills.
    fn needs_chip(&self) -> bool {
        self.name == ENTRY
            || self.dependencies.iter().any(|name| name == ENTRY)
            || (self.path.starts_with("soc/") && self.path.split('/').any(|part| part == "family"))
    }
}

/// The workspace as the passes read it.
#[derive(Debug, Eq, PartialEq)]
pub struct Workspace {
    /// The packages, by name.
    packages: Vec<Package>,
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
        let mut dependencies = Vec::new();
        for dependency in package
            .get("dependencies")
            .and_then(serde_json::Value::as_array)
            .ok_or(Refusal::Metadata("dependencies of a package"))?
        {
            let name = dependency
                .get("name")
                .and_then(serde_json::Value::as_str)
                .ok_or(Refusal::Metadata("name of a dependency"))?;
            dependencies.push(name.to_owned());
        }
        packages.push(Package {
            name: name.to_owned(),
            path: directory.trim_matches('/').to_owned(),
            dependencies,
        });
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
            .filter(|package| image_code(&package.path))
            .map(|package| package.name.as_str())
    }

    /// The packages `named`, in that order.
    fn chosen(&self, named: &[String]) -> Result<Vec<&Package>, Refusal> {
        named
            .iter()
            .map(|name| {
                self.packages
                    .iter()
                    .find(|package| package.name == *name)
                    .ok_or_else(|| Refusal::Package(name.clone()))
            })
            .collect()
    }

    /// What an image's code is given after `--`: the lints of all code
    /// without its tests and those of an image's alone, each denied.
    fn image_flags(&self) -> Vec<String> {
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
    let mut chosen = workspace.chosen(named)?;
    for name in named {
        common.extend([String::from("-p"), name.clone()]);
    }
    if named.is_empty() {
        common.push(String::from("--workspace"));
        chosen.extend(&workspace.packages);
    }
    let of = |images: bool| -> Vec<&str> {
        chosen
            .iter()
            .filter(|package| image_code(&package.path) == images)
            .map(|package| package.name.as_str())
            .collect()
    };
    Ok(Passes {
        common,
        code: over_code(&of(false), denied(&workspace.code_lints)),
        image: over_code(&of(true), workspace.image_flags().into_iter()),
    })
}

/// Cargo's arguments of each pass for the chip over the packages `named`,
/// which are an image's code: the code alone, for the chip's target, with the
/// lints of all code and an image's own. A program over the application entry
/// has a pass to itself, the others share the first. Where one of them needs a chip, the
/// application entry is checked beside them with it. `features` are the
/// caller's own, `more` what it gives after `--`.
///
/// # Errors
///
/// [`Refusal::Unnamed`] without a name, [`Refusal::Package`] for a name the
/// workspace does not have, [`Refusal::Host`] for the host's code.
pub fn chip_passes(
    workspace: &Workspace,
    named: &[String],
    features: &[String],
    more: &[String],
) -> Result<Vec<Vec<String>>, Refusal> {
    let chosen = workspace.chosen(named)?;
    if chosen.is_empty() {
        return Err(Refusal::Unnamed);
    }
    if let Some(host) = chosen.iter().find(|package| !image_code(&package.path)) {
        return Err(Refusal::Host(host.name.clone()));
    }
    let (alone, together): (Vec<&Package>, Vec<&Package>) = chosen
        .iter()
        .partition(|package| package.is_checked_alone());
    Ok((!together.is_empty())
        .then_some(together)
        .into_iter()
        .chain(alone.into_iter().map(|package| vec![package]))
        .map(|chosen| chip_pass(workspace, &chosen, features, more))
        .collect())
}

/// One pass for the chip, over the packages `chosen`.
fn chip_pass(
    workspace: &Workspace,
    chosen: &[&Package],
    features: &[String],
    more: &[String],
) -> Vec<String> {
    let mut packages: Vec<&str> = chosen.iter().map(|package| package.name.as_str()).collect();
    let mut features = features.to_vec();
    if chosen.iter().any(|package| package.needs_chip()) {
        if !packages.contains(&ENTRY) {
            packages.push(ENTRY);
        }
        features.push(format!("{ENTRY}/{CHIP}"));
    }
    let mut arguments = vec![String::from("clippy"), String::from("--no-deps")];
    arguments.extend([String::from("--target"), String::from(TARGET)]);
    if !features.is_empty() {
        arguments.extend([String::from("--features"), features.join(",")]);
    }
    arguments.extend(
        packages
            .iter()
            .flat_map(|name| [String::from("-p"), (*name).to_owned()]),
    );
    arguments.push(String::from("--"));
    arguments.extend(workspace.image_flags());
    arguments.extend_from_slice(more);
    arguments
}

#[cfg(test)]
mod tests {
    use super::{CHIP, Passes, Refusal, TARGET, chip_passes, image_code, passes, workspace};

    const METADATA: &str = r#"{
        "workspace_root": "/r",
        "packages": [
            { "name": "oer-tools-fw", "manifest_path": "/r/tools/fw/Cargo.toml", "dependencies": [] },
            { "name": "oer-portable-values-bounded", "manifest_path": "/r/portable/values/bounded/Cargo.toml", "dependencies": [] },
            { "name": "oer", "manifest_path": "/r/oer/Cargo.toml", "dependencies": [] },
            { "name": "oer-ip-espressif-ecc-model", "manifest_path": "/r/ip/espressif/ecc/model/Cargo.toml", "dependencies": [] }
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
            "soc/espressif/esp32s31/root",
            "oer",
            "examples/blink",
            "hil/agent",
            "hil/services/aes",
            "hil/images/station",
            "hil/probes/esp32s31-hart-1",
        ] {
            assert!(image_code(path), "{path}");
        }
        for path in [
            "host-os/process",
            "analysis/elf",
            "build/chip/facts",
            "board/device",
            "lab/service",
            "tools/fw",
            "board/host-link",
            "hil/scenarios/aes",
            "ip/espressif/ecc/model",
            "soc/espressif/esp32s31/testing/models",
            "protocols/ieee80211/testing/conformance",
            "protocols/ieee80211/testing/radios",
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

    /// `METADATA` with one more image package.
    fn with(name: &str, path: &str, dependency: &str) -> super::Workspace {
        let package = format!(
            r#""packages": [{{ "name": "{name}", "manifest_path": "/r/{path}/Cargo.toml",
                "dependencies": [{{ "name": "{dependency}" }}] }},"#
        );
        workspace(METADATA.replace(r#""packages": ["#, &package).as_bytes()).expect("the metadata")
    }

    const RULES: &str = "-- -D clippy::panic -D clippy::unwrap_used -D clippy::exit";

    #[test]
    fn a_package_is_checked_for_the_chip_with_the_entry_where_it_takes_the_chip_from_it() {
        let image = "clippy --no-deps --target riscv32imafc-unknown-none-elf";
        let workspace_ = workspace(METADATA.as_bytes()).expect("the metadata");
        // One that names no chip is checked alone, by the caller's features.
        assert_eq!(
            chip_passes(&workspace_, &split("oer-portable-values-bounded"), &[], &[]),
            Ok(vec![split(&format!(
                "{image} -p oer-portable-values-bounded {RULES}"
            ))])
        );
        assert_eq!(
            chip_passes(
                &workspace_,
                &split("oer-portable-values-bounded"),
                &split("one"),
                &split("--force-warn clippy::todo")
            ),
            Ok(vec![split(&format!(
                "{image} --features one -p oer-portable-values-bounded {RULES} \
                 --force-warn clippy::todo"
            ))])
        );
        assert_eq!(
            chip_passes(&workspace_, &split("oer"), &split("oer/console"), &[]),
            Ok(vec![split(&format!(
                "{image} --features oer/console,oer/esp32s31 -p oer {RULES}"
            ))])
        );
        // What depends on the entry, and a package of the family.
        for (path, dependency) in [
            ("examples/x", "oer"),
            ("soc/espressif/family/platform/x", "other"),
        ] {
            assert_eq!(
                chip_passes(&with("x", path, dependency), &split("x"), &[], &[]),
                Ok(vec![split(&format!(
                    "{image} --features oer/esp32s31 -p x -p oer {RULES}"
                ))]),
                "{path}"
            );
        }
    }

    /// Two images of one call would have each other's parts of `oer`.
    #[test]
    fn a_program_over_the_entry_is_checked_for_the_chip_by_itself() {
        let programs = METADATA.replace(
            r#""packages": ["#,
            r#""packages": [
            { "name": "log", "manifest_path": "/r/examples/log/Cargo.toml", "dependencies": [{ "name": "oer" }] },
            { "name": "station", "manifest_path": "/r/hil/images/station/Cargo.toml", "dependencies": [{ "name": "oer" }] },"#,
        );
        let workspace = workspace(programs.as_bytes()).expect("the metadata");
        let image =
            "clippy --no-deps --target riscv32imafc-unknown-none-elf --features oer/esp32s31";
        assert_eq!(
            chip_passes(
                &workspace,
                &split("log oer oer-portable-values-bounded station"),
                &[],
                &[]
            ),
            Ok(vec![
                split(&format!(
                    "{image} -p oer -p oer-portable-values-bounded {RULES}"
                )),
                split(&format!("{image} -p log -p oer {RULES}")),
                split(&format!("{image} -p station -p oer {RULES}")),
            ])
        );
    }

    #[test]
    fn the_pass_for_the_chip_takes_an_images_packages_by_name() {
        let workspace_ = workspace(METADATA.as_bytes()).expect("the metadata");
        let refused = |named: &str| chip_passes(&workspace_, &split(named), &[], &[]).unwrap_err();
        assert_eq!(refused(""), Refusal::Unnamed);
        assert_eq!(refused("oer-x"), Refusal::Package("oer-x".into()));
        assert_eq!(
            refused("oer oer-tools-fw"),
            Refusal::Host("oer-tools-fw".into())
        );
    }

    #[test]
    fn the_target_is_the_one_the_chips_facts_state() {
        let facts = include_str!("../../../soc/espressif/esp32s31/facts/chip.toml");
        assert!(facts.contains(&format!("rust-target = \"{TARGET}\"\n")));
        assert!(facts.contains(&format!("\"{CHIP}\"")));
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
