//! The tracked boot-chain files as this build compiled them in: a
//! [`Source`] for host tests and for the build scripts that generate from
//! them (`LAYOUT`, the linker scripts), beside the chip facts' own
//! (`oer_build_chip_facts::tracked`).

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::{Result, Source, second_stage::SecondStage};

/// Every tracked chip's second stage and partition table: its path relative
/// to the root and its text.
pub const FILES: &[(&str, &str)] = &[
    (
        "soc/espressif/esp32s31/vendor/esp-idf/second-stage.toml",
        include_str!("../../../../soc/espressif/esp32s31/vendor/esp-idf/second-stage.toml"),
    ),
    (
        "soc/espressif/esp32s31/vendor/esp-idf/partitions/applications.csv",
        include_str!(
            "../../../../soc/espressif/esp32s31/vendor/esp-idf/partitions/applications.csv"
        ),
    ),
];

/// The text of the tracked file at `path`.
pub fn text(path: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(file, _)| *file == path)
        .map(|(_, text)| *text)
}

/// The tracked files as a [`Source`].
pub struct Tracked;

impl Source for Tracked {
    fn read(&mut self, path: &str) -> Result<String> {
        text(path)
            .map(ToString::to_string)
            .ok_or_else(|| format!("{path} is not a tracked boot-chain file").into())
    }

    fn files(&mut self, directory: &str) -> Result<Vec<String>> {
        let prefix = format!("{directory}/");
        Ok(FILES
            .iter()
            .filter_map(|(path, _)| path.strip_prefix(&prefix))
            .filter(|name| !name.contains('/'))
            .map(ToString::to_string)
            .collect())
    }
}

/// The tracked second stage of chip `id` and the file it is read from,
/// relative to the root: what a build script generates from and reruns on.
pub fn second_stage(id: &str) -> Result<(SecondStage, String)> {
    let stage = crate::second_stage::read(&mut Tracked, id)?;
    let file = stage.file.clone();
    Ok((stage, file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The tracked files are, for every chip with chip facts, its second
    /// stage and partition table, and each is the file of the tree.
    #[test]
    fn the_tracked_files_are_each_chip_s_boot_chain() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut found = Vec::new();
        for id in oer_build_chip_facts::tracked::ids() {
            found.push(crate::second_stage::file(id));
            found.push(crate::partitions::file(id));
        }
        found.sort();
        let mut tracked: Vec<String> = FILES.iter().map(|(path, _)| path.to_string()).collect();
        tracked.sort();
        assert_eq!(tracked, found);
        for (path, text) in FILES {
            assert_eq!(
                std::fs::read_to_string(root.join(path)).expect("readable"),
                *text,
                "{path}"
            );
        }
    }

    #[test]
    fn the_tracked_second_stage_names_its_file() {
        let (stage, file) = second_stage("esp32s31").unwrap();
        assert_eq!(
            file,
            "soc/espressif/esp32s31/vendor/esp-idf/second-stage.toml"
        );
        assert_eq!(stage.file, file);
        assert!(second_stage("chip-x").is_err());
    }
}
