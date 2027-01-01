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
//! ```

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
}
