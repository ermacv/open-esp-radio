//! The numbers of an image's radio, in `[package.metadata.open-radio.radio]`, or in
//! `[package.metadata.open-radio.features.<feature>.radio]` for a build with that feature
//! ([`oer_build_image_radio`]).

use serde::Deserialize;
use serde_json::Value;

use crate::Result;

const KEY: &str = "radio";

/// The value that hands the numbers of `application`'s radio in the workspace
/// `metadata` to its build: those of a feature that it enables, or else the
/// package's, and of one that declares none too, by which a radio's recipe
/// refuses.
///
/// # Errors
///
/// The workspace has no such package, `radio` is not of its form, or two of the
/// build's features name one.
fn of_metadata(metadata: &Value, application: &crate::Application) -> Result<String> {
    let package = application.package.as_str();
    let enabled = crate::manifest::enabled_features(
        metadata,
        package,
        &application.features,
        application.default_features,
    )?;
    let mut declared = crate::manifest::declared(metadata, package, KEY)?;
    let mut by = None;
    for (feature, table) in crate::manifest::declared(metadata, package, "features")?
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let Some(numbers) = table.get(KEY).filter(|_| enabled.contains(feature)) else {
            continue;
        };
        if let Some(other) = by.replace(feature) {
            return Err(format!(
                "{package}: `{KEY}` stands for both features, {other} and {feature}, and a program has one radio"
            )
            .into());
        }
        declared = Some(numbers);
    }
    let numbers = declared
        .map(oer_build_image_radio::Numbers::deserialize)
        .transpose()
        .map_err(|error| format!("{package}: `{KEY}`: {error}"))?;
    Ok(oer_build_image_radio::handed(numbers)?)
}

/// Hand `command`, a build of `application` from the workspace at `root`, the
/// numbers of its radio, in the place of whatever the environment has.
pub(crate) fn hand(
    parent: oer_os_process::Parent,
    command: &mut oer_os_process::Program,
    root: &std::path::Path,
    application: &crate::Application,
) -> Result<()> {
    let handed = of_metadata(
        &crate::manifest::workspace_metadata(parent, root)?,
        application,
    )?;
    command.env(oer_build_image_radio::VARIABLE, handed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handed(open_radio: Value) -> Result<String> {
        handed_with(open_radio, &[])
    }

    fn handed_with(open_radio: Value, features: &[&str]) -> Result<String> {
        let metadata = serde_json::json!({ "packages": [
            {
                "name": "image",
                "features": { "small": [], "least": ["small"], "tiny": [] },
                "metadata": { "open-radio": open_radio },
            },
        ] });
        of_metadata(
            &metadata,
            &crate::Application {
                package: "image".to_owned(),
                binary: "image".to_owned(),
                features: features.iter().map(|&feature| feature.to_owned()).collect(),
                default_features: true,
            },
        )
    }

    #[test]
    fn a_radios_recipe_reads_what_the_manifest_says() {
        let table = serde_json::json!({
            "receive-window": 4, "longest-chain": 6, "gathers": "beside-the-air", "ring": 8,
        });
        let value = handed(serde_json::json!({ "radio": table })).unwrap();
        let constants = oer_build_image_radio::rendered(Some(&value)).unwrap();
        assert!(constants.contains("WINDOW: usize = 4;"), "{constants}");
        assert!(constants.contains("CHAIN: usize = 6;"), "{constants}");
        assert!(constants.contains("RING: usize = 8;"), "{constants}");
    }

    /// A feature's numbers stand for the package's in a build that enables it, also through another feature.
    #[test]
    fn a_feature_has_numbers_of_its_own() {
        let ring = |ring: u16| {
            serde_json::json!({ "radio": {
            "receive-window": 4, "longest-chain": 6, "gathers": "beside-the-air", "ring": ring,
        } })
        };
        let mut image = ring(32);
        image["features"] = serde_json::json!({ "small": ring(8), "tiny": ring(4) });
        let told = |features: &[&str]| {
            let value = handed_with(image.clone(), features)?;
            Result::Ok(oer_build_image_radio::rendered(Some(&value))?)
        };
        assert!(told(&[]).unwrap().contains("RING: usize = 32;"));
        assert!(told(&["small"]).unwrap().contains("RING: usize = 8;"));
        assert!(told(&["least"]).unwrap().contains("RING: usize = 8;"));
        assert!(told(&["small", "tiny"]).is_err(), "a program has one radio");
    }

    #[test]
    fn a_radio_without_numbers_is_refused_and_so_is_half_of_them() {
        let value = handed(serde_json::json!({})).unwrap();
        assert!(oer_build_image_radio::rendered(Some(&value)).is_err());
        let half = serde_json::json!({ "radio": { "receive-window": 4 } });
        assert!(handed(half).is_err());
    }
}
