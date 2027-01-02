//! The tables of texts by which a command shows what a board says.

use std::path::{Path, PathBuf};

use oer_board_host_link::Functions;
use oer_build_image_build::Result;
use oer_build_image_bundle::ImageBundle;
use oer_build_image_bundle::texts::{Shown, Texts};
use oer_protocols_host_link_line::Texts as Table;

/// The tables that were read, and where, and the functions of the images that they are of.
pub(crate) struct Tables {
    read: Vec<Texts>,
    /// Where they lie, as a line without a table says it.
    pub(crate) looked: String,
    /// Of the ELF files of the image that was named; none of an image of another build.
    pub(crate) functions: Vec<Functions>,
}

impl Tables {
    /// Those of the image `image`, as it is built now, and of the file `texts`.
    pub(crate) fn of(root: &Path, image: Option<&str>, texts: Option<PathBuf>) -> Result<Self> {
        let bundle = image
            .map(|name| -> Result<_> {
                let host = &oer_host_os_files::Host;
                let bundle = oer_build_image_build::images::bundle(host, root, name, None)?;
                match bundle.texts() {
                    Some(_) => Ok(bundle),
                    None => Err(format!("{name} has no table of texts").into()),
                }
            })
            .transpose()?;
        let built = bundle.as_ref().and_then(ImageBundle::texts);
        let functions = bundle.as_ref().map(functions).transpose()?;
        Self::read(
            built.into_iter().chain(texts).collect(),
            functions.unwrap_or_default(),
        )
    }

    /// Those of `bundle`.
    pub(crate) fn of_bundle(bundle: &ImageBundle) -> Result<Self> {
        Self::read(bundle.texts().into_iter().collect(), functions(bundle)?)
    }

    fn read(files: Vec<PathBuf>, functions: Vec<Functions>) -> Result<Self> {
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
        Ok(Self {
            read,
            looked,
            functions,
        })
    }

    /// Each table under its name.
    pub(crate) fn shown(&self) -> Result<Vec<Shown<'_>>> {
        let tables = self.read.iter().map(Texts::tables);
        Ok(tables.collect::<Result<Vec<_>>>()?.concat())
    }
}

/// The functions of both images of `bundle`, the program's first.
fn functions(bundle: &ImageBundle) -> Result<Vec<Functions>> {
    let elfs = [
        ("runtime", Some(bundle.runtime_elf())),
        ("bootstrap", bundle.bootstrap_elf()),
    ];
    let elfs = elfs
        .into_iter()
        .filter_map(|(label, elf)| Some((label, elf?)));
    elfs.map(|(label, elf)| {
        let bytes = std::fs::read(&elf).map_err(|error| error.to_string());
        let read = bytes.and_then(|bytes| Functions::of_elf(label, &bytes));
        read.map_err(|error| format!("{}: {error}", elf.display()).into())
    })
    .collect()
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
