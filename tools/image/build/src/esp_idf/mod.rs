//! The firmware catalog's ESP-IDF images: vendor references and peers whose
//! own ESP-IDF bootloader loads them ([`catalog`]). A catalog build's
//! `flasher_args.json` must place its bootloader, partition table and
//! application where the chip's boot chain reads them ([`flash_files`]).

pub mod catalog;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use oer_tools_image_bundle::Content;
use oer_tools_os_durable::FileSystem;

use crate::Result;

/// The bootloader and partition table the ESP-IDF build at `build` in `fs`
/// flashes, refused unless its `flasher_args.json` places them and the
/// application where `flash` places them.
pub fn flash_files(
    fs: &dyn FileSystem,
    build: &Path,
    flash: &BTreeMap<Content, u32>,
) -> Result<(PathBuf, PathBuf)> {
    let arguments: serde_json::Value =
        serde_json::from_slice(&fs.read(&build.join("flasher_args.json"))?)?;
    let entry = |name: &str, content: Content| -> Result<PathBuf> {
        let expected = *flash
            .get(&content)
            .ok_or_else(|| format!("the chip places no {}", content.description()))?;
        let offset = arguments[name]["offset"]
            .as_str()
            .and_then(|offset| u32::from_str_radix(offset.trim_start_matches("0x"), 16).ok())
            .ok_or_else(|| format!("flasher_args.json names no {name} offset"))?;
        if offset != expected {
            return Err(format!(
                "the catalog build places the {name} at {offset:#x}, the chip profile at \
                 {expected:#x}"
            )
            .into());
        }
        Ok(build.join(
            arguments[name]["file"]
                .as_str()
                .ok_or_else(|| format!("flasher_args.json names no {name} file"))?,
        ))
    };
    entry("app", Content::Application)?;
    Ok((
        entry("bootloader", Content::Bootloader)?,
        entry("partition-table", Content::PartitionTable)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> BTreeMap<Content, u32> {
        BTreeMap::from([
            (Content::Bootloader, 0x2000),
            (Content::PartitionTable, 0x8000),
            (Content::Application, 0x10000),
        ])
    }

    /// A file system holding the build `/build` whose `flasher_args.json`
    /// is `arguments`.
    fn build_with(arguments: &str) -> oer_tools_os_durable::Memory {
        let fs = oer_tools_os_durable::Memory::new();
        fs.put(Path::new("/build/flasher_args.json"), arguments.as_bytes())
            .unwrap();
        fs
    }

    #[test]
    fn the_catalog_build_must_place_its_files_where_the_profile_says() {
        let build = build_with(
            r#"{
                "bootloader": { "offset": "0x2000", "file": "bootloader/bootloader.bin" },
                "partition-table": { "offset": "0x8000", "file": "partition_table/partition-table.bin" },
                "app": { "offset": "0x10000", "file": "app.bin" }
            }"#,
        );
        let directory = Path::new("/build");
        let (bootloader, partition_table) = flash_files(&build, directory, &layout()).unwrap();
        assert_eq!(bootloader, directory.join("bootloader/bootloader.bin"));
        assert_eq!(
            partition_table,
            directory.join("partition_table/partition-table.bin")
        );

        let moved = build_with(
            r#"{
                "bootloader": { "offset": "0x0", "file": "bootloader/bootloader.bin" },
                "partition-table": { "offset": "0x8000", "file": "p.bin" },
                "app": { "offset": "0x10000", "file": "app.bin" }
            }"#,
        );
        let error = flash_files(&moved, directory, &layout())
            .unwrap_err()
            .to_string();
        assert!(error.contains("bootloader at 0x0"), "{error}");
        assert!(flash_files(&build_with("{}"), directory, &layout()).is_err());
        // A build without its arguments file is refused.
        assert!(flash_files(&build, Path::new("/other"), &layout()).is_err());
    }
}
