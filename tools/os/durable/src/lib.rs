//! Durable host files shared by every repository tool: atomic replacement,
//! content digests, JSON Lines logs ([`jsonl`]), wall-clock timestamps and
//! the user's state directories ([`xdg`]).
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
    fs::{self, File, OpenOptions},
    io::{Read, Write as _},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use sha2::{Digest, Sha256};

pub mod inputs;
pub mod jsonl;
pub mod xdg;

/// The error type of every durable file operation.
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Distinguishes concurrent temporary files written by one process.
static UNIQUE_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What the crate's writes ask of the disk: the seam its tests replace to
/// make a write or a sync fail. [`System`] is the operating system's.
pub(crate) trait Disk {
    /// Write all of `bytes` to `file`.
    fn write(&self, file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
        file.write_all(bytes)
    }

    /// Make `file`'s data and size durable.
    fn sync_data(&self, file: &File) -> std::io::Result<()> {
        file.sync_data()
    }

    /// Make `file`'s data and metadata durable.
    fn sync_all(&self, file: &File) -> std::io::Result<()> {
        file.sync_all()
    }

    /// Make the names in `directory` durable.
    fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
        File::open(directory)?.sync_all()
    }
}

/// The operating system's disk.
pub(crate) struct System;

impl Disk for System {}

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

/// Create `directory` and every missing ancestor, and make each link the
/// call created durable: the directory that holds it is synced. A link
/// another process creates meanwhile is taken as it is.
pub fn create_directories(directory: &Path) -> Result<()> {
    create_directories_with(&System, directory)
}

pub(crate) fn create_directories_with(disk: &impl Disk, directory: &Path) -> Result<()> {
    // The missing ancestors, innermost first; the root and a relative
    // path's empty start always exist.
    let missing: Vec<&Path> = directory
        .ancestors()
        .take_while(|ancestor| !ancestor.as_os_str().is_empty() && !ancestor.is_dir())
        .collect();
    for created in missing.iter().rev() {
        match fs::create_dir(created) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && created.is_dir() => {
            }
            Err(error) => return Err(format!("create {}: {error}", created.display()).into()),
        }
    }
    for created in missing.iter().rev() {
        let parent = holder(created);
        disk.sync_directory(parent)
            .map_err(|error| format!("sync {}: {error}", parent.display()))?;
    }
    Ok(())
}

/// Why a replacement did not end in a durable new file. The acceptance
/// point is the rename: before it nothing changed, after it the new content
/// is in place.
#[derive(Debug)]
pub enum ReplaceError {
    /// The file at the path is as it was; no temporary of this call is
    /// left, or the error names the one that is.
    NotReplaced(Box<dyn std::error::Error + Send + Sync>),
    /// The new content is in place and visible; that it survives a crash is
    /// not known.
    NotKnownDurable(Box<dyn std::error::Error + Send + Sync>),
}

impl std::fmt::Display for ReplaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotReplaced(error) => write!(formatter, "{error}"),
            Self::NotKnownDurable(error) => write!(
                formatter,
                "replaced, but not known to survive a crash: {error}"
            ),
        }
    }
}

impl std::error::Error for ReplaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotReplaced(error) | Self::NotKnownDurable(error) => Some(error.as_ref()),
        }
    }
}

/// Replace `path` atomically with `value` as pretty JSON and a final newline.
pub fn atomic_json(path: &Path, value: &impl Serialize) -> std::result::Result<(), ReplaceError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| ReplaceError::NotReplaced(error.into()))?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

/// Replace `path` atomically with `bytes`: a reader sees the old or the new
/// content, never a part, and the new content survives a crash once this
/// returns `Ok`. Creates the parent directory and every missing ancestor,
/// each made durable. An error is [`ReplaceError::NotReplaced`] before the
/// rename and [`ReplaceError::NotKnownDurable`] after it.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::result::Result<(), ReplaceError> {
    atomic_write_with(&System, path, bytes)
}

pub(crate) fn atomic_write_with(
    disk: &impl Disk,
    path: &Path,
    bytes: &[u8],
) -> std::result::Result<(), ReplaceError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| {
            ReplaceError::NotReplaced(format!("path has no file name: {}", path.display()).into())
        })?
        .to_string_lossy();
    let parent = holder(path);
    create_directories_with(disk, parent).map_err(ReplaceError::NotReplaced)?;
    let counter = UNIQUE_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let staged = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        disk.write(&mut file, bytes)?;
        disk.sync_all(&file)?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    staged.map_err(|error| {
        ReplaceError::NotReplaced(after_cleanup(
            error,
            &temporary,
            fs::remove_file(&temporary),
        ))
    })?;
    disk.sync_directory(parent).map_err(|error| {
        ReplaceError::NotKnownDurable(format!("sync {}: {error}", parent.display()).into())
    })
}

/// The refusal of a replacement whose temporary was then removed: `error`
/// itself when nothing is left behind (the temporary is gone, or was never
/// made), else `error` with the temporary that stays and why.
fn after_cleanup(
    error: Box<dyn std::error::Error + Send + Sync>,
    temporary: &Path,
    cleanup: std::io::Result<()>,
) -> Box<dyn std::error::Error + Send + Sync> {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) if cleanup.kind() == std::io::ErrorKind::NotFound => error,
        Err(cleanup) => format!(
            "{error}; its temporary {} was not removed: {cleanup}",
            temporary.display()
        )
        .into(),
    }
}

/// The SHA-256 of the file at `path`, as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    sha256_reader(&mut File::open(path)?)
}

/// The SHA-256 of everything `reader` gives, as lowercase hex.
fn sha256_reader(reader: &mut impl Read) -> Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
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

    #[test]
    fn atomic_json_replaces_the_file_and_leaves_no_temporary() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/state.json");
        atomic_json(&path, &serde_json::json!({"a": 1})).unwrap();
        atomic_json(&path, &serde_json::json!({"a": 2})).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\n  \"a\": 2\n}\n");
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["state.json"]);
    }

    #[test]
    fn file_and_byte_digests_agree() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file");
        fs::write(&path, b"abc").unwrap();
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_bytes(b"abc"), expected);
        assert_eq!(sha256_file(&path).unwrap(), expected);
    }

    #[test]
    fn a_read_that_reports_more_than_it_was_lent_is_refused() {
        struct Overreport;
        impl Read for Overreport {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                Ok(buffer.len() + 1)
            }
        }
        let error = sha256_reader(&mut Overreport).unwrap_err().to_string();
        assert_eq!(error, "a read reported 65537 bytes into a buffer of 65536");
    }

    #[test]
    fn a_failed_replacement_names_the_temporary_it_could_not_remove() {
        // The file's own name fits a directory entry and its temporary's does
        // not, so the temporary is neither made nor removable.
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("n".repeat(255));
        let error = atomic_write(&path, b"bytes").unwrap_err().to_string();
        let temporary = format!(".{}.tmp-{}-", "n".repeat(255), std::process::id());
        assert!(
            error.contains("; its temporary ")
                && error.contains(&temporary)
                && error.contains(" was not removed: "),
            "{error}"
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_replacement_that_leaves_nothing_reports_its_own_failure_alone() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        let ReplaceError::NotReplaced(error) = atomic_write(&blocked, b"bytes").unwrap_err() else {
            panic!("a refused rename is not \"not replaced\"");
        };
        assert!(error.downcast_ref::<std::io::Error>().is_some(), "{error}");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    /// A disk whose file writes or whose directory syncs fail, recording
    /// every directory it is asked to sync.
    #[derive(Default)]
    struct Failing {
        write_fails: bool,
        directory_sync_fails: bool,
        directories: std::cell::RefCell<Vec<std::path::PathBuf>>,
    }

    impl Disk for Failing {
        fn write(&self, file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
            if self.write_fails {
                return Err(std::io::Error::other("no space left"));
            }
            file.write_all(bytes)
        }

        fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
            self.directories.borrow_mut().push(directory.to_owned());
            if self.directory_sync_fails {
                return Err(std::io::Error::other("input/output error"));
            }
            Ok(())
        }
    }

    #[test]
    fn a_failure_before_the_rename_leaves_the_old_file_and_one_after_it_the_new() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.json");
        atomic_write(&path, b"old").unwrap();
        let before = Failing {
            write_fails: true,
            ..Failing::default()
        };
        assert!(matches!(
            atomic_write_with(&before, &path, b"new"),
            Err(ReplaceError::NotReplaced(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let after = Failing {
            directory_sync_fails: true,
            ..Failing::default()
        };
        let error = atomic_write_with(&after, &path, b"new").unwrap_err();
        assert!(matches!(error, ReplaceError::NotKnownDurable(_)), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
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
    fn a_path_without_a_parent_or_a_name_is_not_replaced() {
        for path in ["", ".."] {
            assert!(
                matches!(
                    atomic_write(Path::new(path), b"new"),
                    Err(ReplaceError::NotReplaced(_))
                ),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_replacement_syncs_each_directory_it_created_and_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a/b/state.json");
        let disk = Failing::default();
        atomic_write_with(&disk, &path, b"new").unwrap();
        assert_eq!(
            *disk.directories.borrow(),
            [
                directory.path().to_owned(),
                directory.path().join("a"),
                directory.path().join("a/b"),
            ]
        );
    }
}
