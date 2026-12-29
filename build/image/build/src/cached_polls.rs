//! The functions of a probe that wait in a loop on a word behind the data
//! cache on purpose, in `[package.metadata.open-radio]`: `cached-polls`, a
//! list of their paths. The check `polls` lets these through and refuses a
//! name that none answers to (`oer_build_image_checks`).

use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "cached-polls";

/// The functions that `package` declares, none where it says nothing.
///
/// # Errors
///
/// The key is no list of names, or `package` is no probe: no hart of a product polls such a word.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Vec<String>> {
    let Some(value) = declared else {
        return Ok(Vec::new());
    };
    if !package.starts_with(crate::probe::PROBE_PACKAGE_PREFIX) {
        return Err(format!("{package}: `{KEY}` is for a package of hil/probes alone").into());
    }
    serde_json::from_value(value.clone()).map_err(|error| {
        format!("{package}: `{KEY}` is a list of functions' paths: {error}").into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_alone_declares_the_functions_that_poll_a_cached_word() {
        let probe = "oer-hil-probes-chip-harts";
        let named = serde_json::json!(["harts::poll"]);
        assert_eq!(read(probe, Some(&named)).unwrap(), ["harts::poll"]);
        assert!(read(probe, None).unwrap().is_empty());
        let image = "oer-hil-images-network";
        assert!(read(image, Some(&named)).is_err());
        let wrong = serde_json::json!("harts::poll");
        assert!(read(probe, Some(&wrong)).is_err());
    }
}
