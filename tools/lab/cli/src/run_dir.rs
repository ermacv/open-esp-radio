//! The run of the LAB service this tree publishes: `cargo stand`'s own
//! executable, which serves as `stand serve`, and a copy of the tree's
//! files the service reads (`oer_tools_chip_profile::service_inputs`),
//! under `stand-tool/runs/<id>/`, `<id>` a digest of those bytes. The
//! service's unit, installed once, starts `stand-tool/current/stand serve`:
//! publishing a run makes `current` name it, by one rename of a link, and
//! removes every other run. A run is published only where no service runs
//! from another: before the first start, or after the running service
//! answered that it ends ([`oer_tools_lab_client::client::Greeting::Retiring`]).

use std::path::{Path, PathBuf};

use oer_tools_os_durable::{FileSystem, Kind};

use crate::Result;

/// The directory of the runs, below the tool's directory.
const RUNS: &str = "runs";
/// The link to the published run, below the tool's directory.
const CURRENT: &str = "current";
/// The executable's name in a run.
const EXECUTABLE: &str = "stand";
/// The directory of the tree's files in a run.
const TREE: &str = "tree";
/// The characters of the digest a run is named by.
const ID_LENGTH: usize = 16;

/// This tree's run: its name and what it holds.
pub(crate) struct Run {
    pub(crate) id: String,
    executable: PathBuf,
    root: PathBuf,
    files: Vec<PathBuf>,
}

/// The run of the executable at `executable`, with the service's files of
/// the tree at `root`: named by the digest of the executable's bytes and of
/// each file's path and bytes, in order.
pub(crate) fn run(fs: &dyn FileSystem, executable: &Path, root: &Path) -> Result<Run> {
    let files = oer_tools_chip_profile::service_inputs(fs, root)?;
    let mut summary = oer_tools_os_durable::sha256_bytes(&fs.read(executable)?);
    for file in &files {
        summary.push('\n');
        summary.push_str(&file.to_string_lossy());
        summary.push('\0');
        summary.push_str(&oer_tools_os_durable::sha256_bytes(
            &fs.read(&root.join(file))?,
        ));
    }
    let digest = oer_tools_os_durable::sha256_bytes(summary.as_bytes());
    Ok(Run {
        id: digest.chars().take(ID_LENGTH).collect(),
        executable: executable.to_owned(),
        root: root.to_owned(),
        files,
    })
}

/// Whether `tool` has a published run.
pub(crate) fn published(fs: &dyn FileSystem, tool: &Path) -> Result<bool> {
    Ok(fs.symlink_metadata(&tool.join(CURRENT)).is_ok())
}

/// Publish `run` below `tool`: its directory, whole before its name
/// appears, then `current` naming it, then every other run removed. A run
/// already there is reused.
pub(crate) fn publish(fs: &dyn FileSystem, tool: &Path, run: &Run) -> Result<()> {
    let runs = tool.join(RUNS);
    create_all(fs, &runs)?;
    let place = runs.join(&run.id);
    if fs.kind(&place)?.is_none() {
        let staging = runs.join(format!(".{}.new", run.id));
        if fs.kind(&staging)?.is_some() {
            fs.remove_dir_all(&staging)?;
        }
        fs.create_dir(&staging)?;
        fs.copy(&run.executable, &staging.join(EXECUTABLE))?;
        fs.set_mode(&staging.join(EXECUTABLE), 0o755)?;
        for file in &run.files {
            let to = staging.join(TREE).join(file);
            if let Some(parent) = to.parent() {
                create_all(fs, parent)?;
            }
            fs.copy(&run.root.join(file), &to)?;
        }
        fs.rename(&staging, &place)?;
    }
    let link = tool.join(format!("{CURRENT}.new"));
    if fs.symlink_metadata(&link).is_ok() {
        fs.remove_file(&link)?;
    }
    fs.create_symlink(&Path::new(RUNS).join(&run.id), &link)?;
    fs.rename(&link, &tool.join(CURRENT))?;
    for name in fs.read_dir(&runs)? {
        if name != run.id.as_str() {
            fs.remove_dir_all(&runs.join(name))?;
        }
    }
    Ok(())
}

/// `directory` and every missing one above it.
fn create_all(fs: &dyn FileSystem, directory: &Path) -> Result<()> {
    match fs.kind(directory)? {
        Some(Kind::Directory) => Ok(()),
        Some(_) => Err(format!("{} is not a directory", directory.display()).into()),
        None => {
            if let Some(parent) = directory.parent() {
                create_all(fs, parent)?;
            }
            Ok(fs.create_dir(directory)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    const TOOL: &str = "/data/stand-tool";

    /// A checkout at `root` of the tracked facts, the chip's layer with
    /// `facts` after it (a comment: another fact's bytes).
    fn tree(fs: &Memory, root: &str, facts: &str) {
        let root = Path::new(root);
        for (path, text) in oer_tools_chip_facts::tracked::FILES {
            let text = if path.ends_with("esp32s31/facts/chip.toml") {
                format!("{text}\n# {facts}\n")
            } else {
                (*text).to_owned()
            };
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        fs.put(
            &root.join("soc/espressif/esp32s31/registers/chip.toml"),
            b"model",
        )
        .unwrap();
        fs.put(
            &root.join("soc/espressif/esp32s31/pac/src/lib.rs"),
            b"not read",
        )
        .unwrap();
        fs.put(&root.join("target/tools/stand"), b"executable")
            .unwrap();
    }

    fn run_of(fs: &Memory, root: &str) -> Run {
        run(
            fs,
            &Path::new(root).join("target/tools/stand"),
            Path::new(root),
        )
        .unwrap()
    }

    #[test]
    fn a_run_is_named_by_its_executable_and_the_service_s_files_alone() {
        let fs = Memory::new();
        tree(&fs, "/a", "facts");
        tree(&fs, "/b", "facts");
        tree(&fs, "/c", "other facts");
        let a = run_of(&fs, "/a");
        assert_eq!(a.id.len(), 16);
        assert_eq!(
            a.id,
            run_of(&fs, "/b").id,
            "the same bytes, another checkout"
        );
        assert_ne!(a.id, run_of(&fs, "/c").id, "a fact changed");
        // A file the service does not read changes nothing.
        fs.put(
            Path::new("/b/soc/espressif/esp32s31/pac/src/lib.rs"),
            b"changed",
        )
        .unwrap();
        assert_eq!(a.id, run_of(&fs, "/b").id);
        fs.put(Path::new("/b/target/tools/stand"), b"rebuilt")
            .unwrap();
        assert_ne!(a.id, run_of(&fs, "/b").id, "the executable changed");
    }

    #[test]
    fn publishing_names_the_run_current_and_removes_every_other() {
        let fs = Memory::new();
        let tool = Path::new(TOOL);
        tree(&fs, "/a", "facts");
        tree(&fs, "/c", "other facts");
        assert!(!published(&fs, tool).unwrap());
        let a = run_of(&fs, "/a");
        publish(&fs, tool, &a).unwrap();
        assert!(published(&fs, tool).unwrap());
        let current = || fs.read_link(&tool.join(CURRENT)).unwrap();
        assert_eq!(current(), Path::new(RUNS).join(&a.id));
        let place = tool.join(RUNS).join(&a.id);
        assert_eq!(fs.read(&place.join(EXECUTABLE)).unwrap(), b"executable");
        assert_eq!(
            fs.read(&place.join("tree/soc/espressif/esp32s31/registers/chip.toml"))
                .unwrap(),
            b"model"
        );
        assert!(
            fs.kind(&place.join("tree/soc/espressif/esp32s31/pac"))
                .unwrap()
                .is_none()
        );
        // Another run replaces it, and the first is gone.
        let c = run_of(&fs, "/c");
        publish(&fs, tool, &c).unwrap();
        assert_eq!(current(), Path::new(RUNS).join(&c.id));
        assert_eq!(fs.read_dir(&tool.join(RUNS)).unwrap(), [c.id.as_str()]);
        // Publishing it again changes nothing.
        publish(&fs, tool, &c).unwrap();
        assert_eq!(current(), Path::new(RUNS).join(&c.id));
        assert_eq!(fs.read_dir(&tool.join(RUNS)).unwrap(), [c.id.as_str()]);
    }
}
