//! The numbers of an image's radio, in `[package.metadata.open-radio.radio]`
//! ([`oer_build_image_radio`]).

use oer_build_image_radio::Numbers;
use serde::Deserialize;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "radio";

/// The numbers that `package` declares, none where it says nothing.
///
/// # Errors
///
/// `radio` is not of its form.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Option<Numbers>> {
    declared
        .map(Numbers::deserialize)
        .transpose()
        .map_err(|error| format!("{package}: `{KEY}`: {error}").into())
}

/// Hand `command`, a build of an image that declares `numbers`, what its radio's recipe reads, in the place of
/// whatever the environment has: of an image that declares none too, by which a radio's recipe refuses.
///
/// # Errors
///
/// The numbers have no text.
pub(crate) fn hand(
    command: &mut oer_host_os_process::Program,
    numbers: Option<Numbers>,
) -> Result<()> {
    command.env(
        oer_build_image_radio::VARIABLE,
        oer_build_image_radio::handed(numbers)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handed(declared: Option<&Value>) -> Result<String> {
        Ok(oer_build_image_radio::handed(read("image", declared)?)?)
    }

    #[test]
    fn a_radios_recipe_reads_what_the_manifest_says() {
        let table = serde_json::json!({
            "receive-window": 4, "longest-chain": 6, "gathers": "beside-the-air", "ring": 8, "units-over-buffers": 2, "highest-format": "ht",
        });
        let value = handed(Some(&table)).unwrap();
        let constants = oer_build_image_radio::rendered(Some(&value)).unwrap();
        assert!(constants.contains("WINDOW: usize = 4;"), "{constants}");
        assert!(constants.contains("CHAIN: usize = 6;"), "{constants}");
        assert!(constants.contains("RING: usize = 8;"), "{constants}");
    }

    #[test]
    fn a_radio_without_numbers_is_refused_and_so_is_half_of_them() {
        let value = handed(None).unwrap();
        assert!(oer_build_image_radio::rendered(Some(&value)).is_err());
        let half = serde_json::json!({ "receive-window": 4 });
        assert!(handed(Some(&half)).is_err());
    }
}
