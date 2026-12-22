//! Refuse pins before an older executable tries to parse newer chip facts:
//! every layer file a chip's facts read must be the one this build compiled
//! in (`oer_tools_chip_facts::tracked`).

use std::path::Path;

use oer_tools_analysis_riscv_model::Result;
use oer_tools_chip_facts::{Source, tracked};
use oer_tools_os_durable::{FileSystem, Kind};

/// The layer files below a repository root in `fs`, as they are now.
struct Tree<'a> {
    fs: &'a dyn FileSystem,
    root: &'a Path,
}

impl Tree<'_> {
    fn is_file(&self, path: &Path) -> bool {
        matches!(self.fs.kind(path), Ok(Some(Kind::File)))
    }

    fn text(&self, path: &str) -> std::io::Result<String> {
        String::from_utf8(self.fs.read(&self.root.join(path))?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    }
}

impl Source for Tree<'_> {
    fn read(&mut self, path: &str) -> oer_tools_chip_facts::Result<String> {
        self.text(path)
            .map_err(|error| format!("{path}: {error}").into())
    }

    fn files(&mut self, directory: &str) -> oer_tools_chip_facts::Result<Vec<String>> {
        let directory = self.root.join(directory);
        let Ok(names) = self.fs.read_dir(&directory) else {
            return Ok(Vec::new());
        };
        Ok(names
            .into_iter()
            .filter(|name| self.is_file(&directory.join(name)))
            .map(|name| name.to_string_lossy().into_owned())
            .collect())
    }
}

/// Refuse `chip`'s pins when a layer file its facts read below `root` in
/// `fs` is not the one this build compiled in.
pub fn check(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<()> {
    let chip_file = oer_tools_chip_facts::chip_file(chip);
    let mut tree = Tree { fs, root };
    // Let the pin loader report a chip without pins with the chips that have them.
    if !tree.is_file(&root.join(&chip_file)) {
        return Ok(());
    }
    let stale = |file: &str| {
        super::invalid(&format!(
            "Blobray is stale for {}; run `cargo blobray ...` from the repository root to rebuild it",
            root.join(file).display()
        ))
    };
    let files = oer_tools_chip_facts::top_layer(&mut tree, chip)
        .and_then(|top| oer_tools_chip_facts::chain(&mut tree, &top))
        .map_err(|_| stale(&chip_file))?;
    for file in files {
        let current = tree.text(&file).map_err(super::io_error)?;
        if tracked::text(&file) != Some(current.as_str()) {
            return Err(stale(&file));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    const ROOT: &str = "/checkout";

    fn write(fs: &Memory, path: &str, bytes: &[u8]) {
        fs.put(&Path::new(ROOT).join(path), bytes).unwrap();
    }

    fn tracked_tree() -> Memory {
        let fs = Memory::new();
        for (path, text) in tracked::FILES {
            write(&fs, path, text.as_bytes());
        }
        fs
    }

    fn check_in(fs: &Memory, chip: &str) -> Result<()> {
        check(fs, Path::new(ROOT), chip)
    }

    #[test]
    fn current_chip_facts_pass_the_pin_loader() {
        let fs = tracked_tree();
        for chip in tracked::ids() {
            check_in(&fs, chip).unwrap();
        }
    }

    #[test]
    fn a_fact_added_after_build_is_refused_with_a_rebuild_command() {
        let fs = tracked_tree();
        let chip = tracked::ids()[0];
        for path in [
            oer_tools_chip_facts::chip_file(chip),
            "soc/espressif/family/facts/layers/family.toml".to_owned(),
        ] {
            let built = tracked::text(&path).unwrap();
            write(
                &fs,
                &path,
                format!("{built}\n[new-fact]\nvalue = 1\n").as_bytes(),
            );
            let error = check_in(&fs, chip).unwrap_err().to_string();
            assert!(error.contains("Blobray is stale"), "{error}");
            assert!(error.contains(&path), "{error}");
            assert!(error.contains("cargo blobray"), "{error}");
            write(&fs, &path, built.as_bytes());
            check_in(&fs, chip).unwrap();
        }
    }

    #[test]
    fn a_layer_or_chip_added_after_build_is_also_refused() {
        let fs = tracked_tree();
        let chip = tracked::ids()[0];
        write(
            &fs,
            &format!("soc/espressif/{chip}/facts/boards/another.toml"),
            b"schema = 2\n",
        );
        let error = check_in(&fs, chip).unwrap_err();
        assert!(error.to_string().contains("Blobray is stale"), "{error}");

        let fs = Memory::new();
        write(
            &fs,
            "soc/espressif/new-chip/facts/chip.toml",
            b"schema = 2\n",
        );
        let error = check_in(&fs, "new-chip").unwrap_err();
        assert!(error.to_string().contains("Blobray is stale"), "{error}");
    }

    #[test]
    fn an_unsupported_chip_is_left_to_the_pin_loader() {
        check_in(&Memory::new(), "no-such-chip").unwrap();
    }
}
