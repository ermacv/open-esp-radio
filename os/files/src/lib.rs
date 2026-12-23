//! Host files shared by every repository tool: a plain write ([`write`]),
//! a directory chain ([`create_directories`]), content digests, JSON Lines
//! logs ([`jsonl`]), wall-clock timestamps and the user's state directories
//! ([`xdg`]). Every function that touches a file takes the file system as a
//! value ([`FileSystem`]): [`Host`] in production, `Memory` (feature
//! `test-support`) in a test.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sha2::{Digest, Sha256};

pub use fs::{Creation, File, FileSystem, Host, Kind, Metadata, NEW_FILE_MODE};
use jsonl::Durability;
#[cfg(any(test, feature = "test-support"))]
pub use memory::{Errno, Fault, Memory, Operation, UMASK};

mod fs;
pub mod inputs;
pub mod jsonl;
#[cfg(any(test, feature = "test-support"))]
mod memory;
pub mod xdg;

/// The error type of every durable file operation.
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The directory that holds `path`'s name: its parent, or the current
/// directory for a bare name, whose parent is the empty path. A path with
/// no parent (a root, the empty path) names no file; its callers refuse it
/// by its missing name.
pub(crate) fn holder(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        Some(_) | None => Path::new("."),
    }
}

/// Create `directory` and every missing ancestor in `fs`. A link another
/// process creates meanwhile is taken as it is. [`Durability::Synced`]
/// makes each link the call created durable: the directory that holds it is
/// synced; [`Durability::Cached`] syncs nothing.
pub fn create_directories(
    fs: &dyn FileSystem,
    directory: &Path,
    durability: Durability,
) -> Result<()> {
    // The ancestors that are no directory, innermost first; the root and a
    // relative path's empty start always exist. One that cannot be looked
    // at is refused, not taken as missing.
    let mut missing: Vec<&Path> = Vec::new();
    for ancestor in directory.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        match fs.kind(ancestor) {
            Ok(Some(Kind::Directory)) => break,
            Ok(Some(Kind::File | Kind::Other | Kind::Link) | None) => missing.push(ancestor),
            Err(error) => return Err(format!("read {}: {error}", ancestor.display()).into()),
        }
    }
    for created in missing.iter().rev() {
        match fs.create_dir(created) {
            Ok(()) => {}
            // Made by another since it was looked at: taken as it is, once
            // it is seen to be a directory.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                match fs.kind(created) {
                    Ok(Some(Kind::Directory)) => {}
                    Ok(Some(Kind::File | Kind::Other | Kind::Link) | None) => {
                        return Err(format!("create {}: {error}", created.display()).into());
                    }
                    Err(error) => {
                        return Err(format!("read {}: {error}", created.display()).into());
                    }
                }
            }
            Err(error) => return Err(format!("create {}: {error}", created.display()).into()),
        }
    }
    if durability == Durability::Synced {
        for created in missing.iter().rev() {
            let parent = holder(created);
            fs.sync_directory(parent)
                .map_err(|error| format!("sync {}: {error}", parent.display()))?;
        }
    }
    Ok(())
}

/// Write `bytes` to the file `path` of `fs` plainly: the file is cut to
/// empty, or made at `mode` (less the umask) in a directory that exists,
/// then written. A write cut short leaves a part of `bytes`, which a
/// reader of the file sees; the next write replaces it.
pub fn write(fs: &dyn FileSystem, path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    fs.create(path, mode)?.write_all(bytes)
}

/// The SHA-256 of the file at `path` in `fs`, as lowercase hex.
pub fn sha256_file(fs: &dyn FileSystem, path: &Path) -> Result<String> {
    sha256_reader(fs.open(path)?.as_mut())
}

/// The SHA-256 of everything `reader` gives, as lowercase hex.
fn sha256_reader(reader: &mut dyn File) -> Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = File::read(reader, &mut buffer)?;
        if read == 0 {
            break;
        }
        let bytes = buffer.get(..read).ok_or_else(|| {
            format!(
                "a read reported {read} bytes into a buffer of {}",
                buffer.len()
            )
        })?;
        digest.update(bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// The SHA-256 of `bytes`, as lowercase hex.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Why the wall clock gave no time since the Unix epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockError {
    /// The clock is set before the epoch, by this much.
    BeforeEpoch(Duration),
    /// The milliseconds since the epoch do not fit a `u64`.
    TooLate(Duration),
}

impl std::fmt::Display for ClockError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BeforeEpoch(by) => write!(
                formatter,
                "the wall clock is set {} ms before the Unix epoch",
                by.as_millis()
            ),
            Self::TooLate(since) => write!(
                formatter,
                "the wall clock is {} s past the Unix epoch, beyond a count of milliseconds",
                since.as_secs()
            ),
        }
    }
}

impl std::error::Error for ClockError {}

/// Wall-clock milliseconds since the Unix epoch, read now.
pub fn unix_millis() -> std::result::Result<u64, ClockError> {
    unix_millis_at(SystemTime::now())
}

/// `time`'s milliseconds since the Unix epoch.
pub fn unix_millis_at(time: SystemTime) -> std::result::Result<u64, ClockError> {
    let since = since_epoch(time)?;
    u64::try_from(since.as_millis()).map_err(|_| ClockError::TooLate(since))
}

/// Wall-clock seconds since the Unix epoch, read now.
pub fn unix_seconds() -> std::result::Result<u64, ClockError> {
    unix_seconds_at(SystemTime::now())
}

/// `time`'s whole seconds since the Unix epoch.
pub fn unix_seconds_at(time: SystemTime) -> std::result::Result<u64, ClockError> {
    Ok(since_epoch(time)?.as_secs())
}

fn since_epoch(time: SystemTime) -> std::result::Result<Duration, ClockError> {
    time.duration_since(UNIX_EPOCH)
        .map_err(|before| ClockError::BeforeEpoch(before.duration()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_before_the_epoch_is_refused_with_by_how_much() {
        let before = UNIX_EPOCH - Duration::from_millis(1500);
        let refusal = ClockError::BeforeEpoch(Duration::from_millis(1500));
        assert_eq!(unix_millis_at(before), Err(refusal));
        assert_eq!(unix_seconds_at(before), Err(refusal));
        let at = UNIX_EPOCH + Duration::from_millis(1500);
        assert_eq!(unix_millis_at(at), Ok(1500));
        assert_eq!(unix_seconds_at(at), Ok(1));
    }

    #[test]
    fn milliseconds_beyond_a_u64_are_refused_and_seconds_still_count() {
        let since = Duration::from_secs(u64::MAX / 1000 + 1);
        let late = UNIX_EPOCH.checked_add(since).unwrap();
        assert_eq!(unix_millis_at(late), Err(ClockError::TooLate(since)));
        assert_eq!(unix_seconds_at(late), Ok(since.as_secs()));
    }

    /// The names in `directory` of `fs`, as text.
    fn names(fs: &Memory, directory: &str) -> Vec<String> {
        fs.names(Path::new(directory))
            .unwrap()
            .into_iter()
            .map(|name| name.into_string().unwrap())
            .collect()
    }

    #[test]
    fn a_plain_write_replaces_the_content_in_place_and_a_cut_one_leaves_a_part() {
        let fs = Memory::new();
        fs.create_dir(Path::new("/state")).unwrap();
        let path = Path::new("/state/record");
        write(&fs, path, b"first", 0o600).unwrap();
        assert_eq!(fs.metadata(path).unwrap().mode, 0o600);
        write(&fs, path, b"two", NEW_FILE_MODE).unwrap();
        assert_eq!(fs.read(path).unwrap(), b"two");
        // The file keeps the mode it was made with; nothing else is made.
        assert_eq!(fs.metadata(path).unwrap().mode, 0o600);
        assert_eq!(names(&fs, "/state"), ["record"]);
        fs.fail(
            Operation::Write,
            Fault::Short {
                written: 2,
                error: Errno::NOSPC,
            },
        );
        let error = write(&fs, path, b"third", NEW_FILE_MODE).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::NOSPC.raw_os_error()));
        fs.heal();
        assert_eq!(fs.read(path).unwrap(), b"th");
        // A write makes no directory.
        let error = write(&fs, Path::new("/none/record"), b"", NEW_FILE_MODE).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn file_and_byte_digests_agree() {
        let fs = Memory::new();
        let path = Path::new("/file");
        fs.put(path, b"abc").unwrap();
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_bytes(b"abc"), expected);
        assert_eq!(sha256_file(&fs, path).unwrap(), expected);
        // A file longer than the digest's buffer is read to its end.
        let long = vec![b'x'; 3 * 64 * 1024 + 5];
        fs.put(path, &long).unwrap();
        assert_eq!(sha256_file(&fs, path).unwrap(), sha256_bytes(&long));
        fs.fail(Operation::ReadFile, Fault::Refuse(Errno::IO));
        let error = sha256_file(&fs, path).unwrap_err();
        let error = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
    }

    #[test]
    fn a_read_that_reports_more_than_it_was_lent_is_refused() {
        struct Overreport;
        impl File for Overreport {
            fn size(&self) -> std::io::Result<u64> {
                Ok(0)
            }
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                Ok(buffer.len() + 1)
            }
            fn read_exact_at(&self, _: &mut [u8], _: u64) -> std::io::Result<()> {
                unreachable!()
            }
            fn write_all(&mut self, _: &[u8]) -> std::io::Result<()> {
                unreachable!()
            }
            fn set_len(&mut self, _: u64) -> std::io::Result<()> {
                unreachable!()
            }
            fn sync_data(&self) -> std::io::Result<()> {
                unreachable!()
            }
            fn sync_all(&self) -> std::io::Result<()> {
                unreachable!()
            }
        }
        let error = sha256_reader(&mut Overreport).unwrap_err().to_string();
        assert_eq!(error, "a read reported 65537 bytes into a buffer of 65536");
    }

    #[test]
    fn a_name_is_held_by_its_parent_and_a_bare_name_by_the_current_directory() {
        assert_eq!(holder(Path::new("a/b/state.json")), Path::new("a/b"));
        assert_eq!(holder(Path::new("/state.json")), Path::new("/"));
        assert_eq!(holder(Path::new("state.json")), Path::new("."));
        assert_eq!(holder(Path::new("./state.json")), Path::new("."));
        assert_eq!(holder(Path::new("")), Path::new("."));
    }

    #[test]
    fn cached_directories_are_made_and_nothing_is_synced() {
        let fs = Memory::new();
        let directory = Path::new("/state/a/b");
        create_directories(&fs, directory, Durability::Cached).unwrap();
        assert_eq!(fs.kind(directory).unwrap(), Some(Kind::Directory));
        assert!(fs.asked(Operation::SyncDirectory).is_empty());
        // What exists is taken as it is.
        create_directories(&fs, directory, Durability::Synced).unwrap();
        assert!(fs.asked(Operation::SyncDirectory).is_empty());
        // A name held by a file is refused, and so is a path through it.
        fs.put(Path::new("/file"), b"").unwrap();
        let error = create_directories(&fs, Path::new("/file"), Durability::Cached)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("create /file: "), "{error}");
        let error = create_directories(&fs, Path::new("/file/a"), Durability::Cached)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("read /file/a: "), "{error}");
    }

    #[test]
    fn synced_directories_are_each_synced_in_the_one_that_holds_it() {
        let fs = Memory::new();
        fs.put(Path::new("/state/x"), b"").unwrap();
        create_directories(&fs, Path::new("/state/a/b"), Durability::Synced).unwrap();
        assert_eq!(
            fs.asked(Operation::SyncDirectory),
            [Path::new("/state"), Path::new("/state/a")]
        );
    }

    #[test]
    fn a_directory_that_cannot_be_looked_at_is_refused_not_made() {
        let fs = Memory::new();
        fs.fail(Operation::Metadata, Fault::Refuse(Errno::ACCESS));
        let error = create_directories(&fs, Path::new("/state/a"), Durability::Synced)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("read /state/a: "), "{error}");
        assert!(fs.asked(Operation::CreateDir).is_empty());
    }

    #[test]
    fn a_name_another_made_is_looked_at_again_and_refused_unless_a_directory() {
        let fs = Memory::new();
        // `/a` and `/a/b` are missing and `/` is a directory: three looks,
        // then `/a` was made by another (`EEXIST`) and is looked at again.
        fs.fail(Operation::CreateDir, Fault::Refuse(Errno::EXIST));
        fs.fail_after(Operation::Metadata, 3, Fault::Refuse(Errno::ACCESS));
        let error = create_directories(&fs, Path::new("/a/b"), Durability::Cached)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("read /a: "), "{error}");
        // Seen to be none, it is refused with the creation's error.
        fs.heal();
        fs.fail(Operation::CreateDir, Fault::Refuse(Errno::EXIST));
        let error = create_directories(&fs, Path::new("/a/b"), Durability::Cached)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("create /a: "), "{error}");
    }
}
