//! The shape of a register space bound to no chip: a block reached by MMIO
//! ([`mmio`]), byte registers by index, their fields and dictionaries, and
//! the commands of a part beside the SoC; their reading and their render. A chip's register
//! model reads it (`oer-build-registers-model`: its block types, its analog
//! blocks' byte registers, and such a part's type to check the instance a
//! command port reaches); a unit's crate renders its type by its recipe, and
//! [`space`] says which of the two kinds a unit is. This crate reads no
//! file of a chip and depends on no `build/chip` crate.
#![forbid(unsafe_code)]

use std::path::Path;

use oer_host_os_files::FileSystem;

pub mod bits;
pub mod byte_registers;
pub mod device;
pub mod layouts;
pub mod mmio;
pub mod names;
pub mod review;
pub mod source;
pub mod unit;
pub mod words;

/// Why an entity of the shape was refused, or did not render.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{entity}: {reason}")]
pub struct Error {
    pub entity: String,
    pub reason: String,
}

impl Error {
    /// `entity` refused for `reason`.
    pub fn new(entity: &str, reason: impl ToString) -> Self {
        Self {
            entity: entity.to_owned(),
            reason: reason.to_string(),
        }
    }
}

/// Append `text` and a line's end to `output`.
pub(crate) fn line(output: &mut String, text: std::fmt::Arguments<'_>) {
    output.push_str(&std::fmt::format(text));
    output.push('\n');
}

/// Append `text` to `output`.
pub(crate) fn text(output: &mut String, text: std::fmt::Arguments<'_>) {
    output.push_str(&std::fmt::format(text));
}

/// By what a unit's registers are reached, as its type says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Space {
    /// A block inside a SoC ([`unit`]). Its type file names no space.
    Mmio,
    /// A part beside the SoC, by index and by its commands ([`device`]).
    ByteRegisters,
}

/// The space of the unit at `directory` (`ip/<vendor>/<unit>`).
///
/// # Errors
///
/// Its type file is not read, or names a space there is none of.
pub fn space(fs: &dyn FileSystem, directory: &Path) -> Result<Space, Error> {
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(rename = "type")]
        header: Header,
    }
    #[derive(serde::Deserialize)]
    struct Header {
        #[serde(default)]
        space: Option<String>,
    }
    let path = directory.join("facts/type.toml");
    let entity = path.display().to_string();
    let text = read_text(fs, &path).map_err(|error| Error::new(&entity, error))?;
    let file: File = toml_edit::de::from_str(&text).map_err(|error| Error::new(&entity, error))?;
    match file.header.space.as_deref() {
        None => Ok(Space::Mmio),
        Some(device::SPACE) => Ok(Space::ByteRegisters),
        Some(other) => Err(Error::new(
            &entity,
            format!("no unit is of the space `{other}`"),
        )),
    }
}

/// The UTF-8 text of the file at `path` in `fs`.
fn read_text(fs: &dyn FileSystem, path: &Path) -> std::io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_host_os_files::Memory;

    #[test]
    fn a_unit_s_space_is_its_type_s_and_no_space_is_mmio() {
        let of = |header: &str| {
            let fs = Memory::new();
            let directory = Path::new("/ip/v/u");
            fs.put(
                &directory.join("facts/type.toml"),
                format!("[type]\nname = \"U\"\n{header}").as_bytes(),
            )
            .unwrap();
            space(&fs, directory)
        };
        assert_eq!(of(""), Ok(Space::Mmio));
        assert_eq!(of("space = \"byte-registers\""), Ok(Space::ByteRegisters));
        let refused = of("space = \"analog-i2c\"").unwrap_err();
        assert!(refused.reason.contains("analog-i2c"), "{refused}");
        assert!(space(&Memory::new(), Path::new("/ip/v/none")).is_err());
    }
}
