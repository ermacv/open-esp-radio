//! The numbers of an image's radio, in `[package.metadata.open-radio.radio]`
//! ([`oer_build_image_radio`]).

use serde::Deserialize;
use serde_json::Value;

use crate::Result;

const KEY: &str = "radio";

/// The value that hands the numbers of `package`'s radio in the workspace
/// `metadata` to its build: of a package that declares none too, by which a
/// radio's recipe refuses.
///
/// # Errors
///
/// The workspace has no `package`, or `radio` is not of its form.
fn of_metadata(metadata: &Value, package: &str) -> Result<String> {
    let numbers = crate::manifest::declared(metadata, package, KEY)?
        .map(oer_build_image_radio::Numbers::deserialize)
        .transpose()
        .map_err(|error| format!("{package}: `{KEY}`: {error}"))?;
    Ok(oer_build_image_radio::handed(numbers)?)
}

/// Hand `command`, a build of `package` from the workspace at `root`, the
/// numbers of its radio, in the place of whatever the environment has.
pub(crate) fn hand(
    parent: oer_os_process::Parent,
    command: &mut oer_os_process::Program,
    root: &std::path::Path,
    package: &str,
) -> Result<()> {
    let handed = of_metadata(&crate::manifest::workspace_metadata(parent, root)?, package)?;
    command.env(oer_build_image_radio::VARIABLE, handed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handed(open_radio: Value) -> Result<String> {
        let metadata = serde_json::json!({ "packages": [
            { "name": "image", "metadata": { "open-radio": open_radio } },
        ] });
        of_metadata(&metadata, "image")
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

    #[test]
    fn a_radio_without_numbers_is_refused_and_so_is_half_of_them() {
        let value = handed(serde_json::json!({})).unwrap();
        assert!(oer_build_image_radio::rendered(Some(&value)).is_err());
        let half = serde_json::json!({ "radio": { "receive-window": 4 } });
        assert!(handed(half).is_err());
    }
}
