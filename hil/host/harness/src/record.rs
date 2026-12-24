//! Where a run's record lies: `open-esp-radio/hil/` of the user's data
//! directory (`oer_os_files::xdg`), which no build and no cleaned checkout
//! takes away.
//!
//! - `runs/<scenario>-<time>/`: a run's own files, its results
//!   ([`RESULTS`]) and the octets of the operations beside it. The time is in
//!   nanoseconds, so two runs never share a directory.
//! - `images/<SHA-256>.elf`: the ELF files of the images that ran. Most runs
//!   repeat an image, so a file is kept once, under the digest of its bytes,
//!   and each run's results name it.
//!
//! Nothing here is deleted by itself.

use std::path::{Path, PathBuf};

use oer_os_files::{FileSystem, jsonl::Durability};

use crate::stand::Result;

/// The results' file of a run.
pub(crate) const RESULTS: &str = "results.json";
/// The images' directory as a run's results name it, from the run's own.
const IMAGES: &str = "../../images";

/// The directory of the runs' records.
#[derive(Clone, Debug)]
pub(crate) struct Records(PathBuf);

/// An ELF file that is kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KeptElf {
    /// What it is of the image: `runtime` or `bootstrap`.
    pub(crate) label: &'static str,
    pub(crate) path: PathBuf,
}

impl KeptElf {
    /// Its path from the directory of a run.
    pub(crate) fn relative_to_run(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        format!("{IMAGES}/{}", name.to_string_lossy())
    }
}

impl Records {
    /// The user's.
    ///
    /// # Errors
    /// The environment names no data directory.
    pub(crate) fn of_the_user() -> Result<Self> {
        oer_os_files::xdg::path(oer_os_files::xdg::Base::Data, "hil").map(Self)
    }

    /// The directory of the run of `scenario` that starts now; it is not made.
    pub(crate) fn run(&self, scenario: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        self.0.join("runs").join(format!("{scenario}-{nanos}"))
    }

    /// Keep the ELF file `built`, the image's `label`, as it is now: the next
    /// build of the image writes over it. One that is kept already is not
    /// written again, unless a copy cut short left it shorter.
    ///
    /// # Errors
    /// It cannot be read, or not be kept.
    pub(crate) fn keep(
        &self,
        fs: &dyn FileSystem,
        label: &'static str,
        built: &Path,
    ) -> Result<KeptElf> {
        let bytes = fs
            .read(built)
            .map_err(|error| format!("{}: {error}", built.display()))?;
        let images = self.0.join("images");
        let path = images.join(format!("{}.elf", oer_os_files::sha256_bytes(&bytes)));
        let whole = fs.kind(&path)?.is_some()
            && usize::try_from(fs.metadata(&path)?.len).is_ok_and(|kept| kept == bytes.len());
        if !whole {
            oer_os_files::create_directories(fs, &images, Durability::Cached)?;
            oer_os_files::write(fs, &path, &bytes, oer_os_files::NEW_FILE_MODE)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok(KeptElf { label, path })
    }
}

#[cfg(test)]
mod tests {
    use oer_os_files::{Errno, Fault, Memory, Operation};

    use super::*;

    const BUILT: &str = "/target/runtime.elf";

    fn records() -> (Memory, Records) {
        let fs = Memory::new();
        for directory in ["/target", "/data"] {
            fs.create_dir(Path::new(directory)).unwrap();
        }
        fs.put(Path::new(BUILT), b"first build").unwrap();
        (fs, Records(PathBuf::from("/data/hil")))
    }

    fn keep(fs: &Memory, records: &Records) -> Result<KeptElf> {
        records.keep(fs, "runtime", Path::new(BUILT))
    }

    #[test]
    fn an_image_s_elf_outlives_the_next_build_and_is_kept_once() {
        let (fs, records) = records();
        let first = keep(&fs, &records).unwrap();
        let writes = fs.asked(Operation::Create).len();
        assert_eq!(keep(&fs, &records).unwrap(), first);
        assert_eq!(fs.asked(Operation::Create).len(), writes, "not again");
        fs.put(Path::new(BUILT), b"second build").unwrap();
        let second = keep(&fs, &records).unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(fs.read(&first.path).unwrap(), b"first build");
        assert_eq!(fs.read(&second.path).unwrap(), b"second build");
        // A run's results find it from the run's own directory.
        let run = records.run("aes");
        assert_eq!(run.parent().unwrap(), Path::new("/data/hil/runs"));
        let name = first.relative_to_run();
        let below = name.strip_prefix("../../").unwrap();
        assert_eq!(Path::new("/data/hil").join(below), first.path);
    }

    #[test]
    fn a_copy_cut_short_is_an_error_and_is_written_whole_by_the_next_run() {
        let (fs, records) = records();
        fs.fail(
            Operation::Write,
            Fault::Short {
                written: 4,
                error: Errno::NOSPC,
            },
        );
        assert!(keep(&fs, &records).is_err());
        fs.heal();
        let kept = keep(&fs, &records).unwrap();
        assert_eq!(fs.read(&kept.path).unwrap(), b"first build");
    }
}
