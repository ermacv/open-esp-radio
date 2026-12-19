//! The tracked layer files, and each chip's stack policy, as this build
//! compiled them in: a [`Source`] for host tests, for the build scripts that
//! generate from the facts and for tools that detect a tree newer than
//! themselves.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::{Facts, Result, Source};

/// Every tracked layer file (the ROM's of each revision included), the
/// partition table each chip's `[flash]` names and each chip's stack policy
/// (`chips/<id>/facts/stack.toml`, whose default task stack the layout
/// takes): its path relative to the root and its text.
pub const FILES: &[(&str, &str)] = &[
    (
        "chips/family/facts/layers/family.toml",
        include_str!("../../../../chips/family/facts/layers/family.toml"),
    ),
    (
        "chips/esp32s31/facts/chip.toml",
        include_str!("../../../../chips/esp32s31/facts/chip.toml"),
    ),
    (
        "chips/esp32s31/facts/rom-rev0.toml",
        include_str!("../../../../chips/esp32s31/facts/rom-rev0.toml"),
    ),
    (
        "chips/esp32s31/facts/partitions/applications.csv",
        include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv"),
    ),
    (
        "chips/esp32s31/facts/stack.toml",
        include_str!("../../../../chips/esp32s31/facts/stack.toml"),
    ),
    (
        "chips/esp32s31/facts/modules/esp32-s31-wroom.toml",
        include_str!("../../../../chips/esp32s31/facts/modules/esp32-s31-wroom.toml"),
    ),
    (
        "chips/esp32s31/facts/boards/esp32-s31-function-coreboard-1.toml",
        include_str!("../../../../chips/esp32s31/facts/boards/esp32-s31-function-coreboard-1.toml"),
    ),
];

/// The text of the tracked file at `path`.
pub fn text(path: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(file, _)| *file == path)
        .map(|(_, text)| *text)
}

/// The ids of the tracked chips, sorted.
pub fn ids() -> Vec<&'static str> {
    let mut ids: Vec<_> = FILES
        .iter()
        .filter_map(|(path, _)| {
            path.strip_prefix("chips/")?
                .strip_suffix("/facts/chip.toml")
        })
        .collect();
    ids.sort_unstable();
    ids
}

/// The tracked files as a [`Source`].
pub struct Tracked;

impl Source for Tracked {
    fn read(&mut self, path: &str) -> Result<String> {
        text(path)
            .map(ToString::to_string)
            .ok_or_else(|| format!("{path} is not a tracked layer file").into())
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

/// The tracked facts of chip `id` and the files they resolve from,
/// relative to the repository root: what a build script generates from and
/// reruns on.
pub fn facts(id: &str) -> Result<(Facts, Vec<String>)> {
    let layers = crate::load(&mut Tracked, id)?;
    let top = layers.top().to_string();
    let mut table = layers.table;
    for registry in crate::REGISTRY {
        table.remove(*registry);
    }
    let facts = Facts::from_table(&mut Tracked, id, &top, table)?;
    let mut files = layers.files;
    if let Some(flash) = &facts.flash {
        files.push(flash.partitions.file.clone());
    }
    Ok((facts, files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn toml_files(directory: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries {
            let path = entry.expect("a readable entry").path();
            if path.is_dir() {
                toml_files(&path, found);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                found.push(path);
            }
        }
    }

    /// The layer files of the tree this crate is built from: the family's
    /// and, for every tracked chip, its chip layer, the ROM layer of each of
    /// its revisions that has one, its partition table, stack policy,
    /// modules and boards.
    #[test]
    fn the_tracked_files_are_every_layer_of_the_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let chips = root.join("chips");
        let mut found = Vec::new();
        toml_files(&chips.join("family/facts/layers"), &mut found);
        for entry in std::fs::read_dir(&chips).expect("chips/ is readable") {
            let entry = entry.expect("a readable entry").path();
            let facts = entry.join("facts");
            if facts.join("chip.toml").is_file() {
                let chip = std::fs::read_to_string(facts.join("chip.toml"))
                    .expect("a readable chip layer");
                let chip: toml::Table = toml::from_str(&chip).expect("a TOML chip layer");
                for revision in chip["revisions"].as_array().expect("revisions") {
                    let rom = facts.join(format!(
                        "rom-{}.toml",
                        revision.as_str().expect("a revision name")
                    ));
                    if rom.is_file() {
                        found.push(rom);
                    }
                }
                if let Some(table) = chip.get("flash").and_then(|flash| flash.get("partitions")) {
                    found.push(root.join(table.as_str().expect("a partition table path")));
                }
                found.push(facts.join("chip.toml"));
                found.push(facts.join("stack.toml"));
                toml_files(&facts.join("modules"), &mut found);
                toml_files(&facts.join("boards"), &mut found);
            }
        }
        let mut found: Vec<String> = found
            .iter()
            .map(|path| {
                path.strip_prefix(&root)
                    .expect("below the root")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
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
        assert_eq!(ids(), ["esp32s31"]);
    }
}
