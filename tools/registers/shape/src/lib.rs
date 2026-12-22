//! The shape of a register space bound to no chip: a block reached by MMIO
//! ([`mmio`]), byte registers by index, their fields and dictionaries, and
//! a device's commands; their reading and their render. A chip's register
//! model reads it (`oer-tools-registers-model`: its block types, its analog
//! blocks' byte registers, and a device's type to check the instance a
//! command port reaches); a device's crate renders its type by its recipe. This crate reads no
//! file of a chip and depends on no `tools/chip` crate.
#![forbid(unsafe_code)]

use std::path::Path;

use oer_tools_os_durable::FileSystem;

pub mod bits;
pub mod byte_registers;
pub mod device;
pub mod mmio;
pub mod names;
pub mod review;
pub mod source;
pub mod unit;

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

/// The UTF-8 text of the file at `path` in `fs`.
fn read_text(fs: &dyn FileSystem, path: &Path) -> std::io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}
