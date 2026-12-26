//! The tables of texts by which a command shows what a board says.

use std::path::{Path, PathBuf};

use oer_build_image_build::Result;
use oer_build_image_bundle::texts::{Shown, Texts};
use oer_protocols_host_link_line::Texts as Table;

/// The tables that were read, and where.
pub(crate) struct Tables {
    read: Vec<Texts>,
    /// Where they lie, as a line without a table says it.
    pub(crate) looked: String,
}

impl Tables {
    /// Those of the image `image`, as it is built now, and of the file `texts`.
    pub(crate) fn of(root: &Path, image: Option<&str>, texts: Option<PathBuf>) -> Result<Self> {
        let built = image
            .map(|name| -> Result<PathBuf> {
                oer_build_image_build::images::bundle(&oer_os_files::Host, root, name, None)?
                    .texts()
                    .ok_or_else(|| format!("{name} has no table of texts").into())
            })
            .transpose()?;
        Self::read(built.into_iter().chain(texts).collect())
    }

    pub(crate) fn read(files: Vec<PathBuf>) -> Result<Self> {
        let read = files
            .iter()
            .map(|path| {
                let refused =
                    |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
                let bytes = std::fs::read(path).map_err(|error| refused(&error))?;
                serde_json::from_slice(&bytes).map_err(|error| refused(&error).into())
            })
            .collect::<Result<_>>()?;
        let names: Vec<_> = files
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let looked = if names.is_empty() {
            "no file: name the image or its texts.json".to_owned()
        } else {
            names.join(", ")
        };
        Ok(Self { read, looked })
    }

    /// Each table under its name.
    pub(crate) fn shown(&self) -> Result<Vec<Shown<'_>>> {
        let tables = self.read.iter().map(Texts::tables);
        Ok(tables.collect::<Result<Vec<_>>>()?.concat())
    }
}

/// `shown` as a line is shown by.
pub(crate) fn by_name<'a>(shown: &'a [Shown<'a>]) -> Vec<Table<'a>> {
    shown
        .iter()
        .map(|(name, entries)| Table {
            name: *name,
            entries,
        })
        .collect()
}
