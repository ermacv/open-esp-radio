//! Append-only JSON Lines logs: one record per line, and a log trimmed to
//! its newest records once it grows past a size.
//!
//! A record is committed by its newline: the bytes after the last newline
//! of a file are no record, whatever they are (a write cut short by a full
//! disk, a killed writer or a lost power). The writer repairs before it
//! appends: it cuts such a tail off and keeps it in a file beside the log
//! ([`Repair`]), so a record is never glued to the remains of another.
//!
//! Two readers with distinct promises: [`read_strict`] for records that
//! decide something (what a board carries, who owns what), which fails on
//! a committed line it cannot parse, because skipping a damaged committed
//! record would return an older "known" state; and [`read_lossy`] for
//! telemetry and history views, which skips such lines (a newer writer's
//! records). Both leave a torn tail out: a record whose newline was never
//! written was never acknowledged, so the older state the strict reader
//! then returns is the acknowledged one, not a regression. [`read_strict`]
//! says that a tail was there ([`Tail`]).

use std::{
    fs::{self, File},
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use crate::{Disk, System};

/// Whether an append is durable before it answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Durability {
    /// The record's data are synced before `append` answers, and a log
    /// the call creates is synced as a name with every directory it
    /// created. A failed sync is the append's failure and is not retried.
    Synced,
    /// The record is in the page cache when `append` answers: a killed
    /// process loses nothing, a crash of the host may lose the newest
    /// records (telemetry).
    Cached,
}

/// What a writer found after the last newline of a log.
#[derive(Debug, Eq, PartialEq)]
pub enum Repair {
    /// The log ended in a newline, or was empty or new.
    Clean,
    /// A torn tail was cut off before the write and kept beside the log.
    Cut(Kept),
}

/// A torn tail cut off a log: the file beside the log that holds its
/// bytes, and how many they were.
#[derive(Debug, Eq, PartialEq)]
pub struct Kept {
    pub path: PathBuf,
    pub bytes: usize,
}

/// What a reader found after the last newline of a log.
#[derive(Debug, Eq, PartialEq)]
pub enum Tail {
    /// The log ends in a newline, or is empty or missing.
    Clean,
    /// This many bytes follow the last newline: a record never committed.
    Torn { bytes: usize },
}

/// The committed records of a log, and what follows them.
#[derive(Debug, Eq, PartialEq)]
pub struct Committed<T> {
    pub records: Vec<T>,
    pub tail: Tail,
}

/// Append `value` as one line of `path`, creating the log and its missing
/// directories. A torn tail is cut off and kept first ([`Repair::Cut`]).
/// The caller excludes a second writer of `path` (a lock, or being the one
/// writer) for the whole call. A torn tail is kept under the time of the
/// call: a wall clock that names no time refuses the append, the log
/// untouched ([`crate::ClockError`]).
pub fn append(
    path: &Path,
    value: &impl Serialize,
    durability: Durability,
) -> crate::Result<Repair> {
    append_with(&System, path, value, durability, SystemTime::now())
}

pub(crate) fn append_with(
    disk: &impl Disk,
    path: &Path,
    value: &impl Serialize,
    durability: Durability,
    now: SystemTime,
) -> crate::Result<Repair> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    let parent = crate::holder(path);
    match durability {
        Durability::Synced => crate::create_directories_with(disk, parent)?,
        Durability::Cached => fs::create_dir_all(parent)?,
    }
    let (mut file, created) = match fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
            fs::OpenOptions::new().read(true).append(true).open(path)?,
            false,
        ),
        Err(error) => return Err(format!("open {}: {error}", path.display()).into()),
    };
    let repair = repair(disk, path, &mut file, durability, now)?;
    disk.write(&mut file, &line)
        .map_err(|error| format!("append to {}: {error}", path.display()))?;
    if durability == Durability::Synced {
        let unknown = |error: std::io::Error| {
            format!(
                "append to {}: the record was written but its sync failed, so it may or may not \
                 be on the disk: {error}",
                path.display()
            )
        };
        disk.sync_data(&file).map_err(unknown)?;
        if created {
            disk.sync_directory(parent).map_err(unknown)?;
        }
    }
    Ok(repair)
}

/// Cut `file` (the log at `path`) back to its last newline, keeping what
/// follows beside it; nothing when it ends in a newline or is empty.
fn repair(
    disk: &impl Disk,
    path: &Path,
    file: &mut File,
    durability: Durability,
    now: SystemTime,
) -> crate::Result<Repair> {
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(Repair::Clean);
    }
    let mut last = [0_u8];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    if last == *b"\n" {
        return Ok(Repair::Clean);
    }
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_end(&mut bytes)?;
    let (committed, tail) = split(&bytes)?;
    let kept = keep(disk, path, committed.len(), tail, durability, now)?;
    // DEFECT: no input reaches the conversion's refusal: the length was
    // read from a file whose size is a `u64`; `usize` does not name that.
    file.set_len(u64::try_from(committed.len())?)?;
    Ok(Repair::Cut(kept))
}

/// Write `tail`, cut at byte `offset` of the log at `path`, to a new file
/// beside it named for what it is and when: `<log>.torn-at-<offset>-<unix
/// milliseconds>` of `now`.
fn keep(
    disk: &impl Disk,
    path: &Path,
    offset: usize,
    tail: &[u8],
    durability: Durability,
    now: SystemTime,
) -> crate::Result<Kept> {
    // The time goes first: every caller cuts the log only after the tail is
    // kept, so a clock that names no time refuses with the log untouched
    // and nothing kept.
    let unix_millis = crate::unix_millis_at(now)?;
    // DEFECT: no input reaches this refusal: the log was opened as a file
    // before, so its path ends in a name; `Path` does not type that.
    let name = path
        .file_name()
        .ok_or_else(|| format!("path has no file name: {}", path.display()))?
        .to_string_lossy();
    let kept = path.with_file_name(format!("{name}.torn-at-{offset}-{unix_millis}"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&kept)
        .map_err(|error| {
            format!(
                "keep the torn tail of {} in {}: {error}",
                path.display(),
                kept.display()
            )
        })?;
    disk.write(&mut file, tail).map_err(|error| {
        format!(
            "keep the torn tail of {} in {}: {error}",
            path.display(),
            kept.display()
        )
    })?;
    if durability == Durability::Synced {
        disk.sync_data(&file)?;
        disk.sync_directory(crate::holder(path))?;
    }
    Ok(Kept {
        path: kept,
        bytes: tail.len(),
    })
}

/// `bytes` split after their last newline: the committed lines, and the
/// tail that follows them.
fn split(bytes: &[u8]) -> crate::Result<(&[u8], &[u8])> {
    let committed = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |newline| newline.saturating_add(1));
    // DEFECT: no input reaches this refusal: a newline's position lies
    // below the length, so the cut after it lies at most at the length; a
    // slice's type does not carry that bound.
    bytes.split_at_checked(committed).ok_or_else(|| {
        format!(
            "the cut after the last newline, {committed}, lies beyond the {} bytes (a defect)",
            bytes.len()
        )
        .into()
    })
}

/// The committed lines of `bytes` that are not blank, each with its
/// number counted from one, and the tail.
fn lines(bytes: &[u8]) -> crate::Result<(impl Iterator<Item = (usize, &[u8])>, Tail)> {
    let (committed, tail) = split(bytes)?;
    let tail = if tail.is_empty() {
        Tail::Clean
    } else {
        Tail::Torn { bytes: tail.len() }
    };
    let lines = (1_usize..)
        .zip(committed.split(|byte| *byte == b'\n'))
        .filter(|(_, line)| !line.iter().all(u8::is_ascii_whitespace));
    Ok((lines, tail))
}

/// Every committed record of `path`, for a decision, and its tail; none
/// when it does not exist. A committed line that does not parse is an
/// error naming it.
pub fn read_strict<T: for<'a> Deserialize<'a>>(path: &Path) -> crate::Result<Committed<T>> {
    let bytes = bytes(path)?;
    let (lines, tail) = lines(&bytes)?;
    let records = lines
        .map(|(number, line)| {
            serde_json::from_slice(line).map_err(|error| {
                format!("{}:{number}: unreadable record: {error}", path.display()).into()
            })
        })
        .collect::<crate::Result<Vec<T>>>()?;
    Ok(Committed { records, tail })
}

/// Every readable committed record of `path`, for a telemetry or history
/// view; none when it does not exist. Lines that do not parse are skipped.
/// Never use it for a record that decides something: see [`read_strict`].
pub fn read_lossy<T: for<'a> Deserialize<'a>>(path: &Path) -> crate::Result<Vec<T>> {
    let bytes = bytes(path)?;
    let (lines, _) = lines(&bytes)?;
    Ok(lines
        .filter_map(|(_, line)| serde_json::from_slice(line).ok())
        .collect())
}

/// The bytes of `path`; none when it does not exist.
fn bytes(path: &Path) -> crate::Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// Keep only the newest `retained` readable committed records of `path`,
/// through [`crate::atomic_write`]; trimming drops lines this build cannot
/// read. A torn tail is no record: it is cut and kept beside the log, as
/// [`append`] does. The caller excludes a second writer, as for
/// [`append`].
pub fn retain_newest<T: for<'a> Deserialize<'a> + Serialize>(
    path: &Path,
    retained: usize,
) -> crate::Result<Repair> {
    retain_newest_with::<T>(&System, path, retained, SystemTime::now())
}

fn retain_newest_with<T: for<'a> Deserialize<'a> + Serialize>(
    disk: &impl Disk,
    path: &Path,
    retained: usize,
    now: SystemTime,
) -> crate::Result<Repair> {
    let bytes = bytes(path)?;
    let (committed, repair) = cut_beside(disk, path, &bytes, now)?;
    let (lines, _) = lines(committed)?;
    let records: Vec<T> = lines
        .filter_map(|(_, line)| serde_json::from_slice(line).ok())
        .collect();
    // Fewer records than `retained` are all kept: nothing is older than them.
    let older = records.len().saturating_sub(retained);
    let mut text = Vec::new();
    for record in records.iter().skip(older) {
        text.extend(serde_json::to_vec(record)?);
        text.push(b'\n');
    }
    replace(disk, path, &text)?;
    Ok(repair)
}

/// Replace each committed record of `path` that `edit` answers a record
/// for, through [`crate::atomic_write`]; a line this build cannot read, and
/// a record `edit` answers none for, stays byte for byte, and blank lines,
/// which are no records, are dropped. A torn tail is no record: it is cut
/// and kept beside the log, as [`append`] does. A log that does not exist
/// is not made. The caller excludes a second writer, as for [`append`].
pub fn rewrite<T: for<'a> Deserialize<'a> + Serialize>(
    path: &Path,
    edit: impl FnMut(T) -> Option<T>,
) -> crate::Result<Repair> {
    rewrite_with(&System, path, edit, SystemTime::now())
}

fn rewrite_with<T: for<'a> Deserialize<'a> + Serialize>(
    disk: &impl Disk,
    path: &Path,
    mut edit: impl FnMut(T) -> Option<T>,
    now: SystemTime,
) -> crate::Result<Repair> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Repair::Clean),
        Err(error) => return Err(error.into()),
    };
    let (committed, repair) = cut_beside(disk, path, &bytes, now)?;
    let (lines, _) = lines(committed)?;
    let mut text = Vec::with_capacity(committed.len());
    for (_, line) in lines {
        match serde_json::from_slice::<T>(line).ok().and_then(&mut edit) {
            Some(record) => text.extend(serde_json::to_vec(&record)?),
            None => text.extend_from_slice(line),
        }
        text.push(b'\n');
    }
    replace(disk, path, &text)?;
    Ok(repair)
}

/// `bytes`, the content of the log at `path`, split after their last
/// newline: the committed lines, and the cut of the tail that follows them,
/// kept beside the log and synced before the log is rewritten without it.
fn cut_beside<'a>(
    disk: &impl Disk,
    path: &Path,
    bytes: &'a [u8],
    now: SystemTime,
) -> crate::Result<(&'a [u8], Repair)> {
    let (committed, tail) = split(bytes)?;
    if tail.is_empty() {
        return Ok((committed, Repair::Clean));
    }
    let kept = keep(disk, path, committed.len(), tail, Durability::Synced, now)?;
    Ok((committed, Repair::Cut(kept)))
}

/// Replace the log at `path` with `text`.
fn replace(disk: &impl Disk, path: &Path, text: &[u8]) -> crate::Result<()> {
    crate::atomic_write_with(disk, path, text).map_err(|error| match error {
        // Not replaced, or replaced and not known to be durable: either
        // fails the rewrite, as it fails every caller of a replacement.
        error @ (crate::ReplaceError::NotReplaced(_) | crate::ReplaceError::NotKnownDurable(_)) => {
            Box::<dyn std::error::Error + Send + Sync>::from(error)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The time a test's append runs at.
    fn at() -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000)
    }

    /// A disk whose writes stop after `written` bytes and whose syncs fail
    /// as told, recording every directory it is asked to sync.
    #[derive(Default)]
    struct Failing {
        written: Option<usize>,
        sync_fails: bool,
        directory_sync_fails: bool,
        directories: RefCell<Vec<PathBuf>>,
    }

    impl Disk for Failing {
        fn write(&self, file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
            use std::io::Write as _;
            match self.written {
                Some(written) => {
                    file.write_all(&bytes[..written.min(bytes.len())])?;
                    Err(std::io::Error::other("no space left"))
                }
                None => file.write_all(bytes),
            }
        }

        fn sync_data(&self, file: &File) -> std::io::Result<()> {
            if self.sync_fails {
                return Err(std::io::Error::other("input/output error"));
            }
            file.sync_data()
        }

        fn sync_all(&self, file: &File) -> std::io::Result<()> {
            self.sync_data(file)
        }

        fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
            self.directories.borrow_mut().push(directory.to_owned());
            if self.directory_sync_fails {
                return Err(std::io::Error::other("input/output error"));
            }
            Ok(())
        }
    }

    /// The files beside `path` that keep its cut tails.
    fn kept_beside(path: &Path) -> Vec<PathBuf> {
        let prefix = format!("{}.torn-at-", path.file_name().unwrap().to_string_lossy());
        let mut kept: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| {
                entry
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&prefix)
            })
            .collect();
        kept.sort();
        kept
    }

    #[test]
    fn a_damaged_record_is_named_by_its_line_counted_from_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, "1\n\n2\nthree\n").unwrap();
        let error = read_strict::<u32>(&path).unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("{}:4: unreadable record: ", path.display())),
            "{error}"
        );
    }

    #[test]
    fn appended_records_are_read_back_in_order_by_both_readers() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        assert!(read_strict::<u32>(&path).unwrap().records.is_empty());
        assert!(read_lossy::<u32>(&path).unwrap().is_empty());
        for value in 1..=3_u32 {
            append(&path, &value, Durability::Cached).unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), b"1\n2\n3\n");
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [1, 2, 3]);
        assert_eq!(read_lossy::<u32>(&path).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn an_append_keeps_the_records_already_there() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, "{\"a\":1}\n{\"a\":2}\n").unwrap();
        append(&path, &serde_json::json!({"a": 3}), Durability::Cached).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n"
        );
    }

    #[test]
    fn blank_lines_are_no_records_and_the_lossy_reader_skips_a_foreign_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, "1\n\n  \n2\n").unwrap();
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [1, 2]);
        fs::write(&path, "1\n{\"future\":true}\n2\n").unwrap();
        assert_eq!(read_lossy::<u32>(&path).unwrap(), [1, 2]);
        assert!(read_strict::<u32>(&path).is_err());
    }

    #[test]
    fn trimming_drops_the_lines_this_build_cannot_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, "1\n{\"future\":true}\n2\n3\n").unwrap();
        assert_eq!(retain_newest::<u32>(&path, 5).unwrap(), Repair::Clean);
        assert_eq!(fs::read_to_string(&path).unwrap(), "1\n2\n3\n");
    }

    #[test]
    fn trimming_keeps_the_newest_records_and_all_of_a_shorter_log() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        for value in 1..=5_u32 {
            append(&path, &value, Durability::Cached).unwrap();
        }
        retain_newest::<u32>(&path, 2).unwrap();
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [4, 5]);
        retain_newest::<u32>(&path, 3).unwrap();
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [4, 5]);
    }

    #[test]
    fn every_prefix_of_a_record_is_cut_off_kept_and_no_record_is_glued() {
        // Plain ASCII, and a two-byte character the cut can split.
        for record in ["{\"a\":1}\n", "{\"a\":\"\u{e9}\"}\n"] {
            let record = record.as_bytes();
            for torn in 1..record.len() {
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("log.jsonl");
                let prefix = &record[..torn];
                let mut bytes = b"{\"a\":0}\n".to_vec();
                bytes.extend_from_slice(prefix);
                fs::write(&path, &bytes).unwrap();
                let repair =
                    append(&path, &serde_json::json!({"a": 2}), Durability::Synced).unwrap();
                let kept = kept_beside(&path);
                assert_eq!(kept.len(), 1, "cut after {torn} bytes");
                assert_eq!(
                    repair,
                    Repair::Cut(Kept {
                        path: kept[0].clone(),
                        bytes: torn,
                    })
                );
                assert_eq!(
                    fs::read(&kept[0]).unwrap(),
                    prefix,
                    "cut after {torn} bytes"
                );
                let read = read_strict::<serde_json::Value>(&path).unwrap();
                assert_eq!(read.tail, Tail::Clean);
                assert_eq!(
                    read.records,
                    [serde_json::json!({"a": 0}), serde_json::json!({"a": 2})],
                    "cut after {torn} bytes"
                );
            }
        }
    }

    #[test]
    fn a_log_without_a_newline_is_cut_to_empty_and_an_empty_or_missing_one_is_clean() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        assert_eq!(
            append(&path, &1_u32, Durability::Cached).unwrap(),
            Repair::Clean
        );
        fs::write(&path, "").unwrap();
        assert_eq!(
            append(&path, &2_u32, Durability::Cached).unwrap(),
            Repair::Clean
        );
        fs::write(&path, "{\"a\"").unwrap();
        let Repair::Cut(kept) = append(&path, &3_u32, Durability::Cached).unwrap() else {
            panic!("the tail is not cut");
        };
        assert_eq!(kept.bytes, 4);
        assert_eq!(fs::read(&kept.path).unwrap(), b"{\"a\"");
        assert_eq!(fs::read(&path).unwrap(), b"3\n");
    }

    #[test]
    fn the_strict_reader_reports_a_torn_tail_and_returns_the_committed_records() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, b"1\n2\n{\"a\xff").unwrap();
        let read = read_strict::<u32>(&path).unwrap();
        assert_eq!(read.records, [1, 2]);
        assert_eq!(read.tail, Tail::Torn { bytes: 4 });
        assert_eq!(read_lossy::<u32>(&path).unwrap(), [1, 2]);
        fs::write(&path, b"1\n2\n").unwrap();
        assert_eq!(read_strict::<u32>(&path).unwrap().tail, Tail::Clean);
        // A committed line that is not UTF-8 is damaged: named by the strict
        // reader, skipped by the lossy one.
        fs::write(&path, b"1\n\xff\n2\n").unwrap();
        let error = read_strict::<u32>(&path).unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("{}:2: ", path.display())),
            "{error}"
        );
        assert_eq!(read_lossy::<u32>(&path).unwrap(), [1, 2]);
    }

    #[test]
    fn a_failed_sync_fails_the_append_and_is_not_retried() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        append(&path, &1_u32, Durability::Synced).unwrap();
        let disk = Failing {
            sync_fails: true,
            ..Failing::default()
        };
        let error = append_with(&disk, &path, &2_u32, Durability::Synced, at())
            .unwrap_err()
            .to_string();
        assert!(error.contains("may or may not be on the disk"), "{error}");
        // A cached append asks no sync, so the same disk does not fail it.
        assert_eq!(
            append_with(&disk, &path, &3_u32, Durability::Cached, at()).unwrap(),
            Repair::Clean
        );
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [1, 2, 3]);
    }

    #[test]
    fn a_new_log_whose_name_is_not_synced_fails_the_append_with_the_record_written() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        let disk = Failing {
            directory_sync_fails: true,
            ..Failing::default()
        };
        let error = append_with(&disk, &path, &1_u32, Durability::Synced, at())
            .unwrap_err()
            .to_string();
        assert!(error.contains("may or may not be on the disk"), "{error}");
        assert_eq!(*disk.directories.borrow(), [directory.path().to_owned()]);
        assert_eq!(read_strict::<u32>(&path).unwrap().records, [1]);
    }

    #[test]
    fn a_clock_that_names_no_time_refuses_a_cut_with_the_log_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        let before = b"1\n2\n{\"a\"";
        fs::write(&path, before).unwrap();
        let unnamed = std::time::UNIX_EPOCH - std::time::Duration::from_millis(5);
        let refusal = |error: crate::Result<Repair>| {
            *error.unwrap_err().downcast::<crate::ClockError>().unwrap()
        };
        let expected = crate::ClockError::BeforeEpoch(std::time::Duration::from_millis(5));
        assert_eq!(
            refusal(append_with(
                &System,
                &path,
                &3_u32,
                Durability::Synced,
                unnamed
            )),
            expected
        );
        assert_eq!(
            refusal(retain_newest_with::<u32>(&System, &path, 1, unnamed)),
            expected
        );
        assert_eq!(
            refusal(rewrite_with::<u32>(&System, &path, Some, unnamed)),
            expected
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(kept_beside(&path).is_empty());
        // A log without a tail cuts nothing and needs no time.
        let clean = directory.path().join("clean.jsonl");
        append_with(&System, &clean, &1_u32, Durability::Synced, unnamed).unwrap();
        assert_eq!(read_strict::<u32>(&clean).unwrap().records, [1]);
    }

    #[test]
    fn a_write_cut_short_leaves_a_tail_the_next_append_cuts_off() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        append(&path, &serde_json::json!({"a": 1}), Durability::Synced).unwrap();
        let disk = Failing {
            written: Some(4),
            ..Failing::default()
        };
        assert!(
            append_with(
                &disk,
                &path,
                &serde_json::json!({"a": 2}),
                Durability::Synced,
                at()
            )
            .is_err()
        );
        assert_eq!(
            read_strict::<serde_json::Value>(&path).unwrap().tail,
            Tail::Torn { bytes: 4 }
        );
        let Repair::Cut(kept) =
            append(&path, &serde_json::json!({"a": 3}), Durability::Synced).unwrap()
        else {
            panic!("the tail is not cut");
        };
        assert_eq!(fs::read(&kept.path).unwrap(), b"{\"a\"");
        assert_eq!(
            read_strict::<serde_json::Value>(&path).unwrap().records,
            [serde_json::json!({"a": 1}), serde_json::json!({"a": 3})]
        );
    }

    #[test]
    fn a_durable_append_that_creates_a_log_syncs_its_name_and_each_directory_it_made() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a/b/log.jsonl");
        let disk = Failing::default();
        append_with(&disk, &path, &1_u32, Durability::Synced, at()).unwrap();
        assert_eq!(
            *disk.directories.borrow(),
            [
                directory.path().to_owned(),
                directory.path().join("a"),
                directory.path().join("a/b"),
            ]
        );
        // The log exists now: its name needs no second sync.
        append_with(&disk, &path, &2_u32, Durability::Synced, at()).unwrap();
        assert_eq!(disk.directories.borrow().len(), 3);
        // A cached append syncs nothing.
        let cached = Failing::default();
        append_with(
            &cached,
            &directory.path().join("c/log.jsonl"),
            &1_u32,
            Durability::Cached,
            at(),
        )
        .unwrap();
        assert!(cached.directories.borrow().is_empty());
    }

    #[test]
    fn trimming_cuts_off_a_torn_tail_and_keeps_it_beside() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        fs::write(&path, "1\n2\n3\n4").unwrap();
        let Repair::Cut(kept) = retain_newest::<u32>(&path, 2).unwrap() else {
            panic!("the tail is not cut");
        };
        assert_eq!(fs::read(&kept.path).unwrap(), b"4");
        assert_eq!(fs::read_to_string(&path).unwrap(), "2\n3\n");
    }

    #[test]
    fn a_rewrite_replaces_what_its_edit_answers_keeps_the_rest_and_cuts_a_torn_tail() {
        for tail in [&b"{\"a\":"[..], b"{\"a\":\"\xc3"] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("log.jsonl");
            let mut bytes = b"{\"a\":1}\n\xff{\"a\":1}\n{\"a\":2}\n\n{\"a\":1, \"b\":0}\n".to_vec();
            bytes.extend_from_slice(tail);
            fs::write(&path, &bytes).unwrap();
            let repair = rewrite(&path, |record: serde_json::Value| {
                (record["a"] == 1).then(|| serde_json::json!({"a": 3}))
            })
            .unwrap();
            let Repair::Cut(kept) = repair else {
                panic!("the tail is not cut");
            };
            assert_eq!(fs::read(&kept.path).unwrap(), tail);
            assert_eq!(
                fs::read(&path).unwrap(),
                b"{\"a\":3}\n\xff{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n"
            );
        }
        // A log that does not exist is not made.
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        assert_eq!(
            rewrite(&path, |record: u32| Some(record)).unwrap(),
            Repair::Clean
        );
        assert!(!path.exists());
    }

    #[test]
    fn a_value_that_does_not_serialize_is_refused_before_the_log_is_made() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log.jsonl");
        let value = std::collections::BTreeMap::from([((1_u8, 2_u8), 3_u8)]);
        assert!(append(&path, &value, Durability::Synced).is_err());
        assert!(!path.exists());
    }
}
