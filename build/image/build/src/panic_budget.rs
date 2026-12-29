//! The panic check's contract of an image: the crate layer of every
//! workspace package, from its directory, and the image's per-layer budget,
//! `[package.metadata.open-radio.panic-budget]`:
//!
//! ```toml
//! [package.metadata.open-radio.panic-budget]
//! runtime = { hal = 2, core = 14, hardware = 6 }
//! bootstrap = { core = 3 }
//! ```
//!
//! What the budget does not name has 0.

use std::path::Path;

use serde_json::Value;

use oer_build_image_checks::panics::{Budget, Contract, Layers};

use crate::Result;

pub(crate) const KEY: &str = "panic-budget";

/// The budget of `declared`, `package`'s table.
///
/// # Errors
///
/// It is malformed.
pub(crate) fn read(package: &str, declared: &Value) -> Result<Budget> {
    Budget::parse(Some(declared)).map_err(|error| format!("{package}: {error}").into())
}

/// The panic contract of `package`, which declares `budget`, in the workspace `metadata`.
///
/// # Errors
///
/// The package declares no budget, or a package of the workspace has no place in it.
pub(crate) fn contract(
    metadata: &Value,
    package: &str,
    budget: Option<&Budget>,
) -> Result<Contract> {
    let budget = budget
        .ok_or_else(|| format!("{package} declares no panic budget"))?
        .clone();
    let workspace = metadata
        .get("workspace_root")
        .and_then(Value::as_str)
        .map(Path::new)
        .ok_or("cargo metadata names no workspace root")?;
    let mut packages = Vec::new();
    for entry in metadata
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(manifest)) = (
            entry.get("name").and_then(Value::as_str),
            entry.get("manifest_path").and_then(Value::as_str),
        ) else {
            return Err("a cargo metadata package has no name or manifest path".into());
        };
        let directory = Path::new(manifest)
            .parent()
            .and_then(|directory| directory.strip_prefix(workspace).ok())
            .ok_or_else(|| format!("{name}'s manifest is outside the workspace"))?;
        packages.push((name, directory));
    }
    Ok(Contract {
        layers: Layers::of_packages(packages),
        budget,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_image_bundle::CheckedElf;
    use oer_build_image_checks::panics::Layer;

    fn metadata(declared: Value) -> Value {
        serde_json::json!({
            "workspace_root": "/w",
            "packages": [
                { "name": "oer-soc-espressif-esp32s31-pac", "manifest_path": "/w/soc/espressif/esp32s31/pac/Cargo.toml",
                  "metadata": null },
                { "name": "oer-soc-espressif-esp32s31-hal", "manifest_path": "/w/soc/espressif/esp32s31/hal/Cargo.toml",
                  "metadata": null },
                { "name": "image", "manifest_path": "/w/examples/image/Cargo.toml",
                  "metadata": { "open-radio": { "panic-budget": declared } } },
            ],
        })
    }

    fn contract_of(metadata: Value, package: &str) -> Result<Contract> {
        crate::manifest::Manifest::of(metadata, package)?.panics()
    }

    #[test]
    fn the_budget_and_the_layers_of_the_workspace_are_read() {
        let contract = contract_of(
            metadata(serde_json::json!({ "runtime": { "hal": 2 }, "bootstrap": { "core": 1 } })),
            "image",
        )
        .unwrap();
        assert_eq!(contract.budget.of(CheckedElf::Runtime, Layer::Hal), 2);
        assert_eq!(contract.budget.of(CheckedElf::Runtime, Layer::Core), 0);
        assert_eq!(contract.budget.of(CheckedElf::Bootstrap, Layer::Core), 1);
        assert_eq!(
            contract.layers.of("oer_soc_espressif_esp32s31_pac::x"),
            Layer::Pac
        );
        assert_eq!(
            contract.layers.of("oer_soc_espressif_esp32s31_hal::x"),
            Layer::Hal
        );
        assert_eq!(contract.layers.of("image::main"), Layer::Firmware);
    }

    #[test]
    fn every_image_declares_a_budget_that_parses() -> Result<()> {
        for text in [
            include_str!("../../../../hil/probes/esp32s31-hart-1/Cargo.toml"),
            include_str!("../../../../hil/images/aes/Cargo.toml"),
        ] {
            let manifest: toml::Value = toml::from_str(text).expect("the manifest parses");
            let name = manifest["package"]["name"]
                .as_str()
                .expect("a package name");
            let declared = manifest["package"]["metadata"]["open-radio"]
                .get("panic-budget")
                .map(|budget| serde_json::to_value(budget).expect("TOML converts to JSON"));
            contract_of(metadata(declared.unwrap_or(Value::Null)), "image")
                .map_err(|error| format!("{name}: {error}"))?;
        }
        Ok(())
    }

    #[test]
    fn a_missing_budget_is_a_configuration_error() {
        for missing in [false, true] {
            let mut metadata = metadata(Value::Null);
            if missing {
                metadata["packages"][2]["metadata"] = Value::Null;
            }
            let error = contract_of(metadata, "image").unwrap_err().to_string();
            assert_eq!(error, "image declares no panic budget");
        }
    }

    #[test]
    fn a_malformed_budget_names_the_package() {
        for declared in [
            serde_json::json!({ "runtime": { "hardware": "two" } }),
            serde_json::json!({ "runtime": { "drivers": 1 } }),
            serde_json::json!({ "bootstrap": { "esp-hal": 1 } }),
            serde_json::json!({ "stage-two": { "core": 1 } }),
            serde_json::json!({ "runtime": { "core": -1 } }),
            serde_json::json!(3),
        ] {
            let error = contract_of(metadata(declared), "image")
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("image: "), "{error}");
        }
    }
}
