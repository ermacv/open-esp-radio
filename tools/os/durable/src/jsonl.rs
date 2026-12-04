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
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use crate::{Creation, File, FileSystem};

/// Whether an append is durable before it answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Durability {
    /// The record's data are synced before `append` answers, and a log
    /// the call creates is synced as a name with every directory it
    /// created. A failed sync is the append's failure and is not retried.
    Synced,
    /// The record is in the page cache when `append` answers: a killed
    /// process loses nothing, a crash of the host may lose the newest
    /// records (telemetry). Nothing is synced, a directory made included.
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
/// call, `now`: a wall clock that names no time refuses the append, the
/// log untouched ([`crate::ClockError`]).
pub fn append(
    fs: &dyn FileSystem,
    path: &Path,
    value: &impl Serialize,
    durability: Durability,
    now: SystemTime,
) -> crate::Result<Repair> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    let parent = crate::holder(path);
    crate::create_directories(fs, parent, durability)?;
    let (mut file, created) = match fs.open_append(path, Creation::New) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            (fs.open_append(path, Creation::Existing)?, false)
        }
        Err(error) => return Err(format!("open {}: {error}", path.display()).into()),
    };
    let repair = repair(fs, path, file.as_mut(), durability, now)?;
    file.write_all(&line)
        .map_err(|error| format!("append to {}: {error}", path.display()))?;
    if durability == Durability::Synced {
        let unknown = |error: std::io::Error| {
            format!(
                "append to {}: the record was written but its sync failed, so it may or may not \
                 be on the disk: {error}",
                path.display()
            )
        };
        file.sync_data().map_err(unknown)?;
        if created {
            fs.sync_directory(parent).map_err(unknown)?;
        }
    }
    Ok(repair)
}

/// Cut `file` (the log at `path`) back to its last newline, keeping what
/// follows beside it; nothing when it ends in a newline or is empty.
fn repair(
    fs: &dyn FileSystem,
    path: &Path,
    file: &mut dyn File,
    durability: Durability,
    now: SystemTime,
) -> crate::Result<Repair> {
    let length = file.size()?;
    let Some(last_offset) = length.checked_sub(1) else {
        return Ok(Repair::Clean);
    };
    let mut last = [0_u8];
    file.read_exact_at(&mut last, last_offset)?;
    if last == *b"\n" {
        return Ok(Repair::Clean);
    }
    let mut bytes = vec![0_u8; usize::try_from(length)?];
    file.read_exact_at(&mut bytes, 0)?;
    let (committed, tail) = split(&bytes)?;
    let kept = keep(fs, path, committed.len(), tail, durability, now)?;
    // DEFECT: no input reaches the conversion's refusal: the length was
    // read from a file whose size is a `u64`; `usize` does not name that.
    file.set_len(u64::try_from(committed.len())?)?;
    Ok(Repair::Cut(kept))
}

/// Write `tail`, cut at byte `offset` of the log at `path`, to a new file
/// beside it named for what it is and when: `<log>.torn-at-<offset>-<unix
/// milliseconds>` of `now`.
fn keep(
    fs: &dyn FileSystem,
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
    let mut file = fs
        .create_new(&kept, crate::NEW_FILE_MODE)
        .map_err(|error| {
            format!(
                "keep the torn tail of {} in {}: {error}",
                path.display(),
                kept.display()
            )
        })?;
    file.write_all(tail).map_err(|error| {
        format!(
            "keep the torn tail of {} in {}: {error}",
            path.display(),
            kept.display()
        )
    })?;
    if durability == Durability::Synced {
        file.sync_data()?;
        fs.sync_directory(crate::holder(path))?;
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
pub fn read_strict<T: for<'a> Deserialize<'a>>(
    fs: &dyn FileSystem,
    path: &Path,
) -> crate::Result<Committed<T>> {
    let bytes = bytes(fs, path)?;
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
pub fn read_lossy<T: for<'a> Deserialize<'a>>(
    fs: &dyn FileSystem,
    path: &Path,
) -> crate::Result<Vec<T>> {
    let bytes = bytes(fs, path)?;
    let (lines, _) = lines(&bytes)?;
    Ok(lines
        .filter_map(|(_, line)| serde_json::from_slice(line).ok())
        .collect())
}

/// The bytes of `path`; none when it does not exist.
fn bytes(fs: &dyn FileSystem, path: &Path) -> crate::Result<Vec<u8>> {
    match fs.read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// Keep only the newest `retained` readable committed records of `path`,
/// through [`crate::atomic_write`]; trimming drops lines this build cannot
/// read. A torn tail is no record: it is cut and kept beside the log, as
/// [`append`] does, under `now`. The caller excludes a second writer, as
/// for [`append`].
pub fn retain_newest<T: for<'a> Deserialize<'a> + Serialize>(
    fs: &dyn FileSystem,
    path: &Path,
    retained: usize,
    now: SystemTime,
) -> crate::Result<Repair> {
    let bytes = bytes(fs, path)?;
    let (committed, repair) = cut_beside(fs, path, &bytes, now)?;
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
    replace(fs, path, &text)?;
    Ok(repair)
}

/// Replace each committed record of `path` that `edit` answers a record
/// for, through [`crate::atomic_write`]; a line this build cannot read, and
/// a record `edit` answers none for, stays byte for byte, and blank lines,
/// which are no records, are dropped. A torn tail is no record: it is cut
/// and kept beside the log, as [`append`] does, under `now`. A log that
/// does not exist is not made. The caller excludes a second writer, as for
/// [`append`].
pub fn rewrite<T: for<'a> Deserialize<'a> + Serialize>(
    fs: &dyn FileSystem,
    path: &Path,
    mut edit: impl FnMut(T) -> Option<T>,
    now: SystemTime,
) -> crate::Result<Repair> {
    let bytes = match fs.read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Repair::Clean),
        Err(error) => return Err(error.into()),
    };
    let (committed, repair) = cut_beside(fs, path, &bytes, now)?;
    let (lines, _) = lines(committed)?;
    let mut text = Vec::with_capacity(committed.len());
    for (_, line) in lines {
        match serde_json::from_slice::<T>(line).ok().and_then(&mut edit) {
            Some(record) => text.extend(serde_json::to_vec(&record)?),
            None => text.extend_from_slice(line),
        }
        text.push(b'\n');
    }
    replace(fs, path, &text)?;
    Ok(repair)
}

/// `bytes`, the content of the log at `path`, split after their last
/// newline: the committed lines, and the cut of the tail that follows them,
/// kept beside the log and synced before the log is rewritten without it.
fn cut_beside<'a>(
    fs: &dyn FileSystem,
    path: &Path,
    bytes: &'a [u8],
    now: SystemTime,
) -> crate::Result<(&'a [u8], Repair)> {
    let (committed, tail) = split(bytes)?;
    if tail.is_empty() {
        return Ok((committed, Repair::Clean));
    }
    let kept = keep(fs, path, committed.len(), tail, Durability::Synced, now)?;
    Ok((committed, Repair::Cut(kept)))
}

/// Replace the log at `path` with `text`.
fn replace(fs: &dyn FileSystem, path: &Path, text: &[u8]) -> crate::Result<()> {
    crate::atomic_write(fs, path, text, crate::NEW_FILE_MODE).map_err(|error| match error {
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
    use crate::{Errno, Fault, Memory, Operation};

    /// The time a test's append runs at.
    fn at() -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000)
    }

    const LOG: &str = "/state/log.jsonl";

    fn log() -> &'static Path {
        Path::new(LOG)
    }

    /// The files beside `path` that keep its cut tails.
    fn kept_beside(fs: &Memory, path: &Path) -> Vec<PathBuf> {
        let prefix = format!("{}.torn-at-", path.file_name().unwrap().to_string_lossy());
        let parent = path.parent().unwrap();
        fs.names(parent)
            .unwrap()
            .into_iter()
            .filter(|name| name.to_string_lossy().starts_with(&prefix))
            .map(|name| parent.join(name))
            .collect()
    }

    #[test]
    fn a_damaged_record_is_named_by_its_line_counted_from_one() {
        let fs = Memory::new();
        fs.put(log(), b"1\n\n2\nthree\n").unwrap();
        let error = read_strict::<u32>(&fs, log()).unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("{LOG}:4: unreadable record: ")),
            "{error}"
        );
    }

    #[test]
    fn appended_records_are_read_back_in_order_by_both_readers() {
        let fs = Memory::new();
        assert!(read_strict::<u32>(&fs, log()).unwrap().records.is_empty());
        assert!(read_lossy::<u32>(&fs, log()).unwrap().is_empty());
        for value in 1..=3_u32 {
            append(&fs, log(), &value, Durability::Cached, at()).unwrap();
        }
        assert_eq!(fs.read(log()).unwrap(), b"1\n2\n3\n");
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [1, 2, 3]);
        assert_eq!(read_lossy::<u32>(&fs, log()).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn an_append_keeps_the_records_already_there() {
        let fs = Memory::new();
        fs.put(log(), b"{\"a\":1}\n{\"a\":2}\n").unwrap();
        append(
            &fs,
            log(),
            &serde_json::json!({"a": 3}),
            Durability::Cached,
            at(),
        )
        .unwrap();
        assert_eq!(
            fs.read(log()).unwrap(),
            b"{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n"
        );
    }

    #[test]
    fn a_log_that_cannot_be_read_is_refused_and_a_missing_one_is_empty() {
        let fs = Memory::new();
        assert!(read_lossy::<u32>(&fs, log()).unwrap().is_empty());
        fs.put(log(), b"1\n").unwrap();
        fs.fail(Operation::Read, Fault::Refuse(Errno::ACCESS));
        for error in [
            read_strict::<u32>(&fs, log()).map(drop).unwrap_err(),
            read_lossy::<u32>(&fs, log()).map(drop).unwrap_err(),
            retain_newest::<u32>(&fs, log(), 1, at())
                .map(drop)
                .unwrap_err(),
            rewrite::<u32>(&fs, log(), Some, at())
                .map(drop)
                .unwrap_err(),
        ] {
            let error = error.downcast_ref::<std::io::Error>().unwrap();
            assert_eq!(error.raw_os_error(), Some(Errno::ACCESS.raw_os_error()));
        }
    }

    #[test]
    fn blank_lines_are_no_records_and_the_lossy_reader_skips_a_foreign_one() {
        let fs = Memory::new();
        fs.put(log(), b"1\n\n  \n2\n").unwrap();
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [1, 2]);
        fs.put(log(), b"1\n{\"future\":true}\n2\n").unwrap();
        assert_eq!(read_lossy::<u32>(&fs, log()).unwrap(), [1, 2]);
        assert!(read_strict::<u32>(&fs, log()).is_err());
    }

    #[test]
    fn trimming_drops_the_lines_this_build_cannot_read() {
        let fs = Memory::new();
        fs.put(log(), b"1\n{\"future\":true}\n2\n3\n").unwrap();
        assert_eq!(
            retain_newest::<u32>(&fs, log(), 5, at()).unwrap(),
            Repair::Clean
        );
        assert_eq!(fs.read(log()).unwrap(), b"1\n2\n3\n");
    }

    #[test]
    fn trimming_keeps_the_newest_records_and_all_of_a_shorter_log() {
        let fs = Memory::new();
        for value in 1..=5_u32 {
            append(&fs, log(), &value, Durability::Cached, at()).unwrap();
        }
        retain_newest::<u32>(&fs, log(), 2, at()).unwrap();
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [4, 5]);
        retain_newest::<u32>(&fs, log(), 3, at()).unwrap();
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [4, 5]);
    }

    #[test]
    fn every_prefix_of_a_record_is_cut_off_kept_and_no_record_is_glued() {
        // Plain ASCII, and a two-byte character the cut can split.
        for record in ["{\"a\":1}\n", "{\"a\":\"\u{e9}\"}\n"] {
            let record = record.as_bytes();
            for torn in 1..record.len() {
                let fs = Memory::new();
                let prefix = &record[..torn];
                let mut bytes = b"{\"a\":0}\n".to_vec();
                bytes.extend_from_slice(prefix);
                fs.put(log(), &bytes).unwrap();
                let repair = append(
                    &fs,
                    log(),
                    &serde_json::json!({"a": 2}),
                    Durability::Synced,
                    at(),
                )
                .unwrap();
                let kept = kept_beside(&fs, log());
                assert_eq!(
                    kept,
                    [PathBuf::from(format!("{LOG}.torn-at-8-1700000000000"))],
                    "cut after {torn} bytes"
                );
                assert_eq!(
                    repair,
                    Repair::Cut(Kept {
                        path: kept[0].clone(),
                        bytes: torn,
                    })
                );
                assert_eq!(fs.read(&kept[0]).unwrap(), prefix, "cut after {torn} bytes");
                let read = read_strict::<serde_json::Value>(&fs, log()).unwrap();
                assert_eq!(read.tail, Tail::Clean);
                assert_eq!(
                    read.records,
                    [serde_json::json!({"a": 0}), serde_json::json!({"a": 2})],
                    "cut after {torn} bytes"
                );
                // The kept tail and the cut are durable before the record.
                fs.crash();
                assert_eq!(fs.read(&kept[0]).unwrap(), prefix);
                assert_eq!(
                    read_strict::<serde_json::Value>(&fs, log())
                        .unwrap()
                        .records,
                    [serde_json::json!({"a": 0}), serde_json::json!({"a": 2})],
                );
            }
        }
    }

    #[test]
    fn a_log_without_a_newline_is_cut_to_empty_and_an_empty_or_missing_one_is_clean() {
        let fs = Memory::new();
        assert_eq!(
            append(&fs, log(), &1_u32, Durability::Cached, at()).unwrap(),
            Repair::Clean
        );
        fs.put(log(), b"").unwrap();
        assert_eq!(
            append(&fs, log(), &2_u32, Durability::Cached, at()).unwrap(),
            Repair::Clean
        );
        fs.put(log(), b"{\"a\"").unwrap();
        let Repair::Cut(kept) = append(&fs, log(), &3_u32, Durability::Cached, at()).unwrap()
        else {
            panic!("the tail is not cut");
        };
        assert_eq!(kept.bytes, 4);
        assert_eq!(fs.read(&kept.path).unwrap(), b"{\"a\"");
        assert_eq!(fs.read(log()).unwrap(), b"3\n");
    }

    #[test]
    fn the_strict_reader_reports_a_torn_tail_and_returns_the_committed_records() {
        let fs = Memory::new();
        fs.put(log(), b"1\n2\n{\"a\xff").unwrap();
        let read = read_strict::<u32>(&fs, log()).unwrap();
        assert_eq!(read.records, [1, 2]);
        assert_eq!(read.tail, Tail::Torn { bytes: 4 });
        assert_eq!(read_lossy::<u32>(&fs, log()).unwrap(), [1, 2]);
        fs.put(log(), b"1\n2\n").unwrap();
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().tail, Tail::Clean);
        // A committed line that is not UTF-8 is damaged: named by the strict
        // reader, skipped by the lossy one.
        fs.put(log(), b"1\n\xff\n2\n").unwrap();
        let error = read_strict::<u32>(&fs, log()).unwrap_err().to_string();
        assert!(error.starts_with(&format!("{LOG}:2: ")), "{error}");
        assert_eq!(read_lossy::<u32>(&fs, log()).unwrap(), [1, 2]);
    }

    #[test]
    fn a_failed_sync_fails_the_append_and_is_not_retried() {
        let fs = Memory::new();
        append(&fs, log(), &1_u32, Durability::Synced, at()).unwrap();
        fs.fail(Operation::SyncData, Fault::Refuse(Errno::IO));
        let error = append(&fs, log(), &2_u32, Durability::Synced, at())
            .unwrap_err()
            .to_string();
        assert!(error.contains("may or may not be on the disk"), "{error}");
        assert_eq!(fs.asked(Operation::SyncData).len(), 2);
        // A cached append asks no sync, so the same disk does not fail it.
        assert_eq!(
            append(&fs, log(), &3_u32, Durability::Cached, at()).unwrap(),
            Repair::Clean
        );
        assert_eq!(fs.asked(Operation::SyncData).len(), 2);
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [1, 2, 3]);
    }

    #[test]
    fn a_new_log_whose_name_is_not_synced_fails_the_append_with_the_record_written() {
        let fs = Memory::new();
        fs.put(Path::new("/state/other"), b"").unwrap();
        fs.fail(Operation::SyncDirectory, Fault::Refuse(Errno::IO));
        let error = append(&fs, log(), &1_u32, Durability::Synced, at())
            .unwrap_err()
            .to_string();
        assert!(error.contains("may or may not be on the disk"), "{error}");
        assert_eq!(fs.asked(Operation::SyncDirectory), [Path::new("/state")]);
        assert_eq!(read_strict::<u32>(&fs, log()).unwrap().records, [1]);
        // Its name was never durable: a crash loses the log.
        fs.crash();
        assert_eq!(fs.kind(log()).unwrap(), None);
    }

    #[test]
    fn a_clock_that_names_no_time_refuses_a_cut_with_the_log_untouched() {
        let fs = Memory::new();
        let before = b"1\n2\n{\"a\"";
        fs.put(log(), before).unwrap();
        let unnamed = std::time::UNIX_EPOCH - std::time::Duration::from_millis(5);
        let refusal = |error: crate::Result<Repair>| {
            *error.unwrap_err().downcast::<crate::ClockError>().unwrap()
        };
        let expected = crate::ClockError::BeforeEpoch(std::time::Duration::from_millis(5));
        assert_eq!(
            refusal(append(&fs, log(), &3_u32, Durability::Synced, unnamed)),
            expected
        );
        assert_eq!(
            refusal(retain_newest::<u32>(&fs, log(), 1, unnamed)),
            expected
        );
        assert_eq!(refusal(rewrite::<u32>(&fs, log(), Some, unnamed)), expected);
        assert_eq!(fs.read(log()).unwrap(), before);
        assert!(kept_beside(&fs, log()).is_empty());
        // A log without a tail cuts nothing and needs no time.
        let clean = Path::new("/state/clean.jsonl");
        append(&fs, clean, &1_u32, Durability::Synced, unnamed).unwrap();
        assert_eq!(read_strict::<u32>(&fs, clean).unwrap().records, [1]);
    }

    #[test]
    fn a_write_cut_short_leaves_a_tail_the_next_append_cuts_off() {
        let fs = Memory::new();
        append(
            &fs,
            log(),
            &serde_json::json!({"a": 1}),
            Durability::Synced,
            at(),
        )
        .unwrap();
        fs.fail(
            Operation::Write,
            Fault::Short {
                written: 4,
                error: Errno::NOSPC,
            },
        );
        let error = append(
            &fs,
            log(),
            &serde_json::json!({"a": 2}),
            Durability::Synced,
            at(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.starts_with(&format!("append to {LOG}: ")), "{error}");
        fs.heal();
        assert_eq!(
            read_strict::<serde_json::Value>(&fs, log()).unwrap().tail,
            Tail::Torn { bytes: 4 }
        );
        let Repair::Cut(kept) = append(
            &fs,
            log(),
            &serde_json::json!({"a": 3}),
            Durability::Synced,
            at(),
        )
        .unwrap() else {
            panic!("the tail is not cut");
        };
        assert_eq!(fs.read(&kept.path).unwrap(), b"{\"a\"");
        assert_eq!(
            read_strict::<serde_json::Value>(&fs, log())
                .unwrap()
                .records,
            [serde_json::json!({"a": 1}), serde_json::json!({"a": 3})]
        );
    }

    #[test]
    fn a_tail_that_cannot_be_kept_refuses_the_append_with_the_log_untouched() {
        let fs = Memory::new();
        let before = b"1\n{\"a\"";
        fs.put(log(), before).unwrap();
        fs.fail(Operation::CreateNew, Fault::Refuse(Errno::NOSPC));
        let error = append(&fs, log(), &2_u32, Durability::Synced, at())
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with(&format!("keep the torn tail of {LOG} in {LOG}.torn-at-2-")),
            "{error}"
        );
        assert_eq!(fs.read(log()).unwrap(), before);
    }

    #[test]
    fn a_durable_append_that_creates_a_log_syncs_its_name_and_each_directory_it_made() {
        let fs = Memory::new();
        fs.put(Path::new("/state/other"), b"").unwrap();
        let path = Path::new("/state/a/b/log.jsonl");
        append(&fs, path, &1_u32, Durability::Synced, at()).unwrap();
        assert_eq!(
            fs.asked(Operation::SyncDirectory),
            [
                Path::new("/state"),
                Path::new("/state/a"),
                Path::new("/state/a/b"),
            ]
        );
        // The log exists now: its name needs no second sync.
        append(&fs, path, &2_u32, Durability::Synced, at()).unwrap();
        assert_eq!(fs.asked(Operation::SyncDirectory).len(), 3);
        fs.crash();
        assert_eq!(read_strict::<u32>(&fs, path).unwrap().records, [1, 2]);
        // A cached append syncs nothing.
        let cached = Memory::new();
        append(
            &cached,
            Path::new("/c/log.jsonl"),
            &1_u32,
            Durability::Cached,
            at(),
        )
        .unwrap();
        assert!(cached.asked(Operation::SyncDirectory).is_empty());
        assert!(cached.asked(Operation::SyncData).is_empty());
    }

    #[test]
    fn trimming_cuts_off_a_torn_tail_and_keeps_it_beside() {
        let fs = Memory::new();
        fs.put(log(), b"1\n2\n3\n4").unwrap();
        let Repair::Cut(kept) = retain_newest::<u32>(&fs, log(), 2, at()).unwrap() else {
            panic!("the tail is not cut");
        };
        assert_eq!(fs.read(&kept.path).unwrap(), b"4");
        assert_eq!(fs.read(log()).unwrap(), b"2\n3\n");
    }

    #[test]
    fn a_rewrite_replaces_what_its_edit_answers_keeps_the_rest_and_cuts_a_torn_tail() {
        for tail in [&b"{\"a\":"[..], b"{\"a\":\"\xc3"] {
            let fs = Memory::new();
            let mut bytes = b"{\"a\":1}\n\xff{\"a\":1}\n{\"a\":2}\n\n{\"a\":1, \"b\":0}\n".to_vec();
            bytes.extend_from_slice(tail);
            fs.put(log(), &bytes).unwrap();
            let repair = rewrite(
                &fs,
                log(),
                |record: serde_json::Value| (record["a"] == 1).then(|| serde_json::json!({"a": 3})),
                at(),
            )
            .unwrap();
            let Repair::Cut(kept) = repair else {
                panic!("the tail is not cut");
            };
            assert_eq!(fs.read(&kept.path).unwrap(), tail);
            assert_eq!(
                fs.read(log()).unwrap(),
                b"{\"a\":3}\n\xff{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n"
            );
        }
        // A log that does not exist is not made.
        let fs = Memory::new();
        assert_eq!(
            rewrite(&fs, log(), |record: u32| Some(record), at()).unwrap(),
            Repair::Clean
        );
        assert_eq!(fs.kind(log()).unwrap(), None);
    }

    #[test]
    fn a_value_that_does_not_serialize_is_refused_before_the_log_is_made() {
        let fs = Memory::new();
        let value = std::collections::BTreeMap::from([((1_u8, 2_u8), 3_u8)]);
        assert!(append(&fs, log(), &value, Durability::Synced, at()).is_err());
        assert_eq!(fs.kind(log()).unwrap(), None);
    }
}
