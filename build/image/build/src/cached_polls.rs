//! The functions of a probe that wait in a loop on a word behind the data
//! cache on purpose, in `[package.metadata.open-radio]`: `cached-polls`, a
//! list of their paths. The check `polls` lets these through and refuses a
//! name that none answers to (`oer_build_image_checks`).

use serde_json::Value;

use crate::Result;

const KEY: &str = "cached-polls";

/// The functions `package` declares in the workspace `metadata`.
///
/// # Errors
///
/// The workspace has no `package`, the key is no list of names, or `package`
/// is no probe: no hart of a product polls such a word.
fn of_metadata(metadata: &Value, package: &str) -> Result<Vec<String>> {
    let Some(value) = crate::manifest::declared(metadata, package, KEY)? else {
        return Ok(Vec::new());
    };
    if !package.starts_with(crate::probe::PROBE_PACKAGE_PREFIX) {
        return Err(format!("{package}: `{KEY}` is for a package of hil/probes alone").into());
    }
    serde_json::from_value(value.clone()).map_err(|error| {
        format!("{package}: `{KEY}` is a list of functions' paths: {error}").into()
    })
}

/// [`of_metadata`] of the checkout at `root`.
pub(crate) fn declared(
    parent: oer_os_process::Parent,
    root: &std::path::Path,
    package: &str,
) -> Result<Vec<String>> {
    of_metadata(&crate::manifest::workspace_metadata(parent, root)?, package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_alone_declares_the_functions_that_poll_a_cached_word() {
        let metadata = |package: &str, open_radio: Value| {
            serde_json::json!({ "packages": [
                { "name": package, "metadata": { "open-radio": open_radio } },
            ] })
        };
        let probe = "oer-hil-probes-chip-harts";
        let named = serde_json::json!({ KEY: ["harts::poll"] });
        assert_eq!(
            of_metadata(&metadata(probe, named.clone()), probe).unwrap(),
            ["harts::poll"]
        );
        assert!(
            of_metadata(&metadata(probe, serde_json::json!({})), probe)
                .unwrap()
                .is_empty()
        );
        let image = "oer-hil-images-network";
        assert!(of_metadata(&metadata(image, named), image).is_err());
        let wrong = serde_json::json!({ KEY: "harts::poll" });
        assert!(of_metadata(&metadata(probe, wrong), probe).is_err());
    }
}
