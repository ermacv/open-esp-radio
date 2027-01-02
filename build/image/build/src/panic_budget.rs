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
//! What the budget does not name has 0, and so has all of a package without one: only a probe whose
//! subject is a panic declares any.

use std::path::Path;

use serde_json::Value;

use oer_build_image_checks::panics::{Budget, Contract, Layers};

use crate::Result;

pub(crate) const KEY: &str = "panic-budget";

/// The budget of `declared`, `package`'s table; 0 everywhere where it has none.
///
/// # Errors
///
/// It is malformed.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Budget> {
    Budget::parse(declared).map_err(|error| format!("{package}: {error}").into())
}

/// The panic contract of an image of the workspace `metadata` with `budget`.
///
/// # Errors
///
/// A package of the workspace has no place in it.
pub(crate) fn contract(metadata: &Value, budget: &Budget) -> Result<Contract> {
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
        budget: budget.clone(),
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
                { "name": "oer-soc-espressif-esp32s31-root", "manifest_path": "/w/soc/espressif/esp32s31/root/Cargo.toml",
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
        assert_eq!(contract.budget.of(CheckedElf::Runtime, Layer::Soc), 2);
        assert_eq!(contract.budget.of(CheckedElf::Runtime, Layer::Core), 0);
        assert_eq!(contract.budget.of(CheckedElf::Bootstrap, Layer::Core), 1);
        assert_eq!(
            contract.layers.of("oer_soc_espressif_esp32s31_pac::x"),
            Layer::Pac
        );
        assert_eq!(
            contract.layers.of("oer_soc_espressif_esp32s31_root::x"),
            Layer::Soc
        );
        assert_eq!(contract.layers.of("image::main"), Layer::Firmware);
    }

    /// The two probes whose subject is a panic have one site each, and no other image says a word.
    #[test]
    fn a_probe_of_a_panic_states_its_site() {
        for text in [
            include_str!("../../../../hil/probes/esp32s31-hart-1/Cargo.toml"),
            include_str!("../../../../hil/probes/esp32s31-last-boot/Cargo.toml"),
        ] {
            let manifest: toml::Value = toml::from_str(text).expect("the manifest parses");
            let declared = &manifest["package"]["metadata"]["open-radio"]["panic-budget"];
            let declared = serde_json::to_value(declared).expect("TOML converts to JSON");
            let budget = read("probe", Some(&declared)).expect("a budget");
            for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
                let stated = Layer::ALL
                    .map(|layer| budget.of(elf, layer))
                    .iter()
                    .sum::<usize>();
                assert_eq!(stated, usize::from(elf == CheckedElf::Runtime));
                assert_eq!(budget.hardware(elf), 0);
            }
        }
    }

    #[test]
    fn an_image_that_declares_no_budget_has_none_to_spend() {
        let mut metadata = metadata(Value::Null);
        metadata["packages"][2]["metadata"] = Value::Null;
        let contract = contract_of(metadata, "image").unwrap();
        for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
            assert!(
                Layer::ALL
                    .iter()
                    .all(|layer| contract.budget.of(elf, *layer) == 0)
            );
            assert_eq!(contract.budget.hardware(elf), 0);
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
