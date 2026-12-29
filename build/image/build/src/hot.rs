//! The hot code an image takes, in `[package.metadata.open-radio]`:
//! `hot = N`, the highest level of `#[hot(N)]` functions the link places in
//! SRAM (`oer-portable-memory-hot`); absent, none. The image linker writes the
//! image's part of the link with those levels
//! (`oer_build_chip_render::parts::image`).

use oer_build_image_checks::linker::hot::Level;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "hot";

/// The highest hot level `package` takes by its declaration.
///
/// # Errors
///
/// `hot` is not a level the attribute takes.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Option<Level>> {
    declared
        .map(|value| {
            let level = value
                .as_u64()
                .and_then(|level| u8::try_from(level).ok())
                .ok_or_else(|| format!("{package}: `{KEY}` is a level, not {value}"))?;
            Level::try_from(level).map_err(|error| format!("{package}: `{KEY}`: {error}").into())
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_names_its_highest_level_or_none() {
        assert_eq!(read("image", None).unwrap(), None);
        assert_eq!(
            read("image", Some(&serde_json::json!(2)))
                .unwrap()
                .map(u8::from),
            Some(2)
        );
    }

    #[test]
    fn a_level_the_attribute_does_not_take_is_refused() {
        for value in [
            serde_json::json!(0),
            serde_json::json!(4),
            serde_json::json!(300),
            serde_json::json!(-1),
            serde_json::json!("1"),
        ] {
            let error = read("image", Some(&value)).unwrap_err().to_string();
            assert!(error.starts_with("image: `hot`"), "{error}");
        }
    }
}
