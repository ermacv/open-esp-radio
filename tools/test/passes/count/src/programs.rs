//! The programs of the passes. A package declares its own in `[[package.metadata.passes]]` of its manifest, so this tool
//! names none of them:
//!
//! ```toml
//! [[package.metadata.passes]]
//! program = "oer-tools-test-passes-station"  # a binary of the package
//! chip = "esp32s31"                          # whose processor runs it
//! bus = "devices"                            # what answers it: the models of the chip's devices, or "nothing"
//! image = "oer-hil-images-station"           # whose radio's numbers its build is handed; left out, none
//! words = "tools/test/passes/radio.toml"     # what its cases are told by ([`crate::words`]); left out, as a whole
//! plays = "station"                          # the role of its application in the scenarios, or several: "one, another"
//! scenarios = "tools/test/passes/scenarios"  # their directory
//! path = ["station, sent: 32 datagrams"]     # the cases that are the path of its role's frames ([`crate::path`])
//! runs-by = "oer-tools-test-passes-count"    # the package whose command `path` an image's build starts for them: this one
//! ```

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;

use crate::Result;

/// What lies behind the bus of a program.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Bus {
    /// The program reads and writes its own memory alone.
    Nothing,
    /// The models of the chip's devices.
    Devices,
}

/// A program, as its package declares it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct Program {
    /// Its binary.
    #[serde(rename = "program")]
    pub(crate) name: String,
    pub(crate) chip: String,
    pub(crate) bus: Bus,
    /// The package of the image whose radio's numbers it has.
    pub(crate) image: Option<String>,
    /// The file of its words, by its path in the checkout.
    pub(crate) words: Option<String>,
    /// The roles that its application plays in the scenarios, and the directory of the scenarios in the checkout.
    pub(crate) plays: Option<String>,
    pub(crate) scenarios: Option<String>,
    /// The cases that are the path of its role's frames ([`crate::path`]), by their names.
    #[serde(default)]
    pub(crate) path: Vec<String>,
    /// Who runs them for the build of an image, which reads it; there is this runner alone.
    pub(crate) runs_by: Option<String>,
    /// The package that it is a binary of, and the features that the binary asks for.
    #[serde(skip)]
    pub(crate) package: String,
    #[serde(skip)]
    pub(crate) features: Vec<String>,
}

/// What is read of a package in `cargo metadata`.
#[derive(Deserialize)]
struct Package {
    name: String,
    metadata: Option<Metadata>,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    passes: Vec<Program>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    #[serde(default, rename = "required-features")]
    required_features: Vec<String>,
}

/// The programs that the packages of `workspace`, its `cargo metadata`, declare: by the packages, and in a package in its
/// order.
///
/// # Errors
///
/// A declaration is not of its form, or names a binary that its package has not.
pub(crate) fn of(workspace: &Value) -> Result<Vec<Program>> {
    let packages = workspace
        .get("packages")
        .and_then(Value::as_array)
        .ok_or("the metadata of the workspace has no packages")?;
    let mut programs = Vec::new();
    for package in packages {
        let declares = package.pointer("/metadata/passes").is_some();
        if !declares {
            continue;
        }
        let Package {
            name: package,
            metadata,
            targets,
        } = Package::deserialize(package)
            .map_err(|error| format!("{}: {error}", package.get("name").unwrap_or(&Value::Null)))?;
        for program in metadata.map(|metadata| metadata.passes).unwrap_or_default() {
            let target = targets
                .iter()
                .find(|target| {
                    target.name == program.name && target.kind.iter().any(|kind| kind == "bin")
                })
                .ok_or_else(|| format!("{package} has no binary {}", program.name))?;
            programs.push(Program {
                package: package.clone(),
                features: target.required_features.clone(),
                ..program
            });
        }
    }
    Ok(programs)
}

/// The program `name` that `manifest`, the text of a package's, declares. Of its package and its features nothing is said.
///
/// # Errors
///
/// The text is no manifest, or declares no such program.
pub(crate) fn declared(manifest: &str, name: &str) -> Result<Program> {
    #[derive(Deserialize)]
    struct Manifest {
        package: Package,
    }
    #[derive(Deserialize)]
    struct Package {
        metadata: Option<Metadata>,
    }
    let manifest: Manifest = toml::from_str(manifest)?;
    let programs = manifest.package.metadata.map(|metadata| metadata.passes);
    let found = programs.unwrap_or_default().into_iter();
    found
        .into_iter()
        .find(|of| of.name == name)
        .ok_or_else(|| format!("it declares no program {name}").into())
}

/// Those of `programs` that are asked for: the one of `name`, with the numbers of `image` where one is named, or all.
///
/// # Errors
///
/// None has the name.
pub(crate) fn asked(
    programs: Vec<Program>,
    name: Option<&str>,
    image: Option<&str>,
) -> Result<Vec<Program>> {
    let Some(name) = name else {
        return Ok(programs);
    };
    let names: Vec<_> = programs.iter().map(|of| of.name.clone()).collect();
    let mut program = programs
        .into_iter()
        .find(|of| of.name == name)
        .ok_or_else(|| format!("no program is named {name}; there are {}", names.join(", ")))?;
    if let Some(image) = image {
        program.image = Some(image.to_owned());
    }
    Ok(vec![program])
}

/// The directories of the packages of `workspace` that `programs` are made of, the programs' own not among them.
fn under(workspace: &Value, programs: &[Program]) -> BTreeSet<String> {
    let empty = Vec::new();
    let packages = workspace.get("packages").and_then(Value::as_array);
    let root = workspace.get("workspace_root").and_then(Value::as_str);
    let root = root.unwrap_or("");
    let directory = |manifest: &str| {
        let directory = manifest.strip_suffix("/Cargo.toml").unwrap_or(manifest);
        let inside = directory.strip_prefix(root).unwrap_or(directory);
        inside.trim_start_matches('/').to_owned()
    };
    let text = |of: &Value, key: &str| of.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut depends: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut left = Vec::new();
    for package in packages.unwrap_or(&empty) {
        let Some(of) = text(package, "manifest_path").map(|path| directory(&path)) else {
            continue;
        };
        if text(package, "name").is_some_and(|name| programs.iter().any(|of| of.package == name)) {
            left.push(of.clone());
        }
        let on = package.get("dependencies").and_then(Value::as_array);
        let on = on.unwrap_or(&empty).iter();
        // What is for the tests alone is in no program.
        let on = on.filter(|on| text(on, "kind").as_deref() != Some("dev"));
        let on = on.filter_map(|on| text(on, "path").map(|path| directory(&path)));
        depends.insert(of, on.collect());
    }
    let own: BTreeSet<String> = left.iter().cloned().collect();
    let mut under = BTreeSet::new();
    while let Some(of) = left.pop() {
        for on in depends.get(&of).into_iter().flatten() {
            if under.insert(on.clone()) {
                left.push(on.clone());
            }
        }
    }
    under.retain(|of| !own.contains(of));
    under
}

/// Whether the files of `changed` are of the cases or of their count, and none of what is counted: of what the programs of
/// `workspace` are made of, or of what builds it.
pub(crate) fn is_the_count_alone(
    workspace: &Value,
    programs: &[Program],
    changed: &[String],
) -> bool {
    let under = under(workspace, programs);
    let inside = |file: &str, directory: &str| {
        let rest = file.strip_prefix(directory);
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    let of_the_count = |file: &String| inside(file, "tools/test/passes");
    let of_the_product = |file: &String| {
        under.iter().any(|directory| inside(file, directory))
            || inside(file, "build")
            || ["Cargo.lock", "Cargo.toml", "rust-toolchain.toml"].contains(&file.as_str())
    };
    changed.iter().any(of_the_count) && !changed.iter().any(of_the_product)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn workspace(passes: &Value) -> Value {
        json!({ "packages": [
            { "name": "none", "metadata": null, "targets": [] },
            { "name": "other", "metadata": { "open-radio": {} }, "targets": [] },
            { "name": "has", "metadata": { "passes": passes }, "targets": [
                { "name": "first", "kind": ["bin"], "required-features": ["one"] },
                { "name": "second", "kind": ["bin"] },
                { "name": "library", "kind": ["lib"] },
            ] },
        ] })
    }

    fn declared() -> Value {
        json!([
            { "program": "second", "chip": "c", "bus": "nothing" },
            { "program": "first", "chip": "c", "bus": "devices", "image": "an-image" },
        ])
    }

    /// A program comes from its package's manifest alone, with the features that its binary asks for.
    #[test]
    fn a_package_s_programs_are_those_that_it_declares() {
        let programs = of(&workspace(&declared())).unwrap();
        let second = Program {
            name: "second".to_owned(),
            chip: "c".to_owned(),
            bus: Bus::Nothing,
            image: None,
            words: None,
            plays: None,
            scenarios: None,
            path: Vec::new(),
            runs_by: None,
            package: "has".to_owned(),
            features: Vec::new(),
        };
        let first = Program {
            name: "first".to_owned(),
            bus: Bus::Devices,
            image: Some("an-image".to_owned()),
            features: vec!["one".to_owned()],
            ..second.clone()
        };
        assert_eq!(programs, [second, first]);
    }

    #[test]
    fn a_declaration_that_is_not_of_its_form_is_refused() {
        for (passes, says) in [
            (
                json!([{ "program": "first", "chip": "c", "bus": "wire" }]),
                "wire",
            ),
            (
                json!([{ "program": "first", "chip": "c", "bus": "nothing", "imaeg": "a" }]),
                "imaeg",
            ),
            (
                json!([{ "program": "library", "chip": "c", "bus": "nothing" }]),
                "library",
            ),
        ] {
            let refused = of(&workspace(&passes)).unwrap_err().to_string();
            assert!(
                refused.contains("has") && refused.contains(says),
                "{refused}"
            );
        }
    }

    /// Of a manifest's text, without Cargo: the same table.
    #[test]
    fn a_program_is_found_in_its_manifest_alone() {
        let manifest = "[package]\nname = \"has\"\n\n[[package.metadata.passes]]\nprogram = \"first\"\n\
                        chip = \"c\"\nbus = \"nothing\"\npath = [\"a, sent\"]\n";
        let found = super::declared(manifest, "first").unwrap();
        assert_eq!(
            (found.chip.as_str(), found.path.as_slice()),
            ("c", &["a, sent".to_owned()][..])
        );
        let refused = super::declared(manifest, "second").unwrap_err().to_string();
        assert!(refused.contains("no program second"), "{refused}");
        assert!(super::declared("[package]\nname = \"has\"\n", "first").is_err());
    }

    /// One program is counted with another image's numbers, and nothing is edited.
    #[test]
    fn a_program_is_asked_for_by_its_name_and_with_another_image() {
        let programs = of(&workspace(&declared())).unwrap();
        assert_eq!(asked(programs.clone(), None, None).unwrap(), programs);
        let one = asked(programs.clone(), Some("first"), Some("small")).unwrap();
        let expected = Program {
            image: Some("small".to_owned()),
            ..programs.last().unwrap().clone()
        };
        assert_eq!(one, [expected]);
        let refused = asked(programs, Some("third"), None)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("second, first"), "{refused}");
    }

    /// A change of the cases alone is one of no package that a program is made of, near or far.
    #[test]
    fn a_change_of_the_cases_alone_is_known_by_its_files() {
        let package = |name: &str, path: &str, on: &[(&str, Option<&str>)]| {
            let on: Vec<_> = on
                .iter()
                .map(|(path, kind)| json!({ "path": format!("/w/{path}"), "kind": kind }))
                .collect();
            json!({ "name": name, "manifest_path": format!("/w/{path}/Cargo.toml"), "dependencies": on })
        };
        let workspace = json!({ "workspace_root": "/w", "packages": [
            package("has", "tools/test/passes/chip", &[("protocols/a", None), ("tools/other", Some("dev"))]),
            package("a", "protocols/a", &[("portable/b", None)]),
            package("b", "portable/b", &[]),
            package("o", "tools/other", &[]),
        ] });
        let programs = of(&super::tests::workspace(&declared())).unwrap();
        for (changed, alone) in [
            (vec!["tools/test/passes/chip/src/whole.rs"], true),
            (
                vec![
                    "tools/test/passes/count/src/count.rs",
                    "docs/a.md",
                    "tools/other/src/lib.rs",
                ],
                true,
            ),
            (vec!["docs/a.md"], false),
            (
                vec!["tools/test/passes/radio.toml", "portable/b/src/lib.rs"],
                false,
            ),
            (vec!["tools/test/passes/radio.toml", "Cargo.lock"], false),
        ] {
            let files: Vec<String> = changed.iter().map(|file| (*file).to_owned()).collect();
            assert_eq!(
                is_the_count_alone(&workspace, &programs, &files),
                alone,
                "{changed:?}"
            );
        }
    }
}
