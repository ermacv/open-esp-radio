//! The trap entries an image installs in place of the chip's, in
//! `[package.metadata.open-radio]`: `installed-trap`, a list of tables
//! `{ entry, installer, holder }` (`holder` optional). The link's analysis
//! and the checks after the build hold each against the image
//! (`oer_tools_image_checks::roots::check_installed`).

use oer_tools_image_checks::roots::InstalledTrap;
use serde_json::Value;

use crate::Result;

const KEY: &str = "installed-trap";

/// The installed traps `package` declares in the workspace `metadata`.
///
/// # Errors
///
/// The workspace has no `package`, or the key is malformed.
pub(crate) fn of_metadata(metadata: &Value, package: &str) -> Result<Vec<InstalledTrap>> {
    match crate::manifest::declared(metadata, package, KEY)? {
        None => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            format!("{package}: `{KEY}` is a list of {{ entry, installer, holder }}: {error}")
                .into()
        }),
    }
}

/// [`of_metadata`] of the checkout at `root`.
pub(crate) fn declared(
    parent: oer_tools_os_process::Parent,
    root: &std::path::Path,
    package: &str,
) -> Result<Vec<InstalledTrap>> {
    of_metadata(&crate::manifest::workspace_metadata(parent, root)?, package)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(open_radio: Value) -> Value {
        serde_json::json!({ "packages": [
            { "name": "image", "metadata": { "open-radio": open_radio } },
        ] })
    }

    #[test]
    fn each_installed_trap_is_read_with_its_holder_where_named() {
        let traps = of_metadata(
            &metadata(serde_json::json!({ KEY: [
                { "entry": "ext_trap", "installer": "ext_enter", "holder": "ext_vectors" },
                { "entry": "other", "installer": "install" },
            ] })),
            "image",
        )
        .unwrap();
        assert_eq!(
            traps,
            [
                InstalledTrap {
                    entry: "ext_trap".into(),
                    installer: "ext_enter".into(),
                    holder: Some("ext_vectors".into()),
                },
                InstalledTrap {
                    entry: "other".into(),
                    installer: "install".into(),
                    holder: None,
                },
            ]
        );
        assert!(
            of_metadata(&metadata(serde_json::json!({})), "image")
                .unwrap()
                .is_empty()
        );
        // An unknown field or a missing installer is refused.
        for wrong in [
            serde_json::json!([{ "entry": "e", "installer": "i", "vector": "v" }]),
            serde_json::json!([{ "entry": "e" }]),
        ] {
            assert!(of_metadata(&metadata(serde_json::json!({ KEY: wrong })), "image").is_err());
        }
    }
}
