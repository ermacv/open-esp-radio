//! The trap entries an image installs in place of the chip's, in
//! `[package.metadata.open-radio]`: `installed-trap`, a list of tables
//! `{ entry, installer, holder }` (`holder` optional). The link's analysis
//! and the checks after the build hold each against the image
//! (`oer_build_image_checks::roots::check_installed`).

use oer_build_image_checks::roots::InstalledTrap;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "installed-trap";

/// The installed traps that `package` declares, none where it says nothing.
///
/// # Errors
///
/// The key is malformed.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Vec<InstalledTrap>> {
    match declared {
        None => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            format!("{package}: `{KEY}` is a list of {{ entry, installer, holder }}: {error}")
                .into()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_installed_trap_is_read_with_its_holder_where_named() {
        let traps = read(
            "image",
            Some(&serde_json::json!([
                { "entry": "ext_trap", "installer": "ext_enter", "holder": "ext_vectors" },
                { "entry": "other", "installer": "install" },
            ])),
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
        assert!(read("image", None).unwrap().is_empty());
        // An unknown field or a missing installer is refused.
        for wrong in [
            serde_json::json!([{ "entry": "e", "installer": "i", "vector": "v" }]),
            serde_json::json!([{ "entry": "e" }]),
        ] {
            assert!(read("image", Some(&wrong)).is_err());
        }
    }
}
