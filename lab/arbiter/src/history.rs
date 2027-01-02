//! Completed leases, the input of duration estimates and the status report.
//!
//! The history is telemetry, written plainly: a line cut short is glued to
//! the next record, and the readers skip the one line that does not parse.
//! Its one writer is the LAB service (its instance lock, `service.lock`),
//! which writes under its state's mutex.

use std::path::Path;

use oer_host_os_files::{Creation, FileSystem};
use oer_lab_records::history::LeaseRecord;

/// A history larger than this keeps only its newest records.
const MAX_BYTES: u64 = 1 << 20;
const RETAINED_RECORDS: usize = 2000;

/// Append `record` as one line of the history at `path` of `fs`, in a
/// directory that exists, keeping it bounded: past [`MAX_BYTES`] the
/// history is written again with its newest [`RETAINED_RECORDS`] readable
/// records.
pub fn append(fs: &dyn FileSystem, path: &Path, record: &LeaseRecord) -> crate::Result<()> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    let opened = match fs.open_append(path, Creation::New) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            fs.open_append(path, Creation::Existing)
        }
        opened => opened,
    };
    opened
        .map_err(|error| format!("open {}: {error}", path.display()))?
        .write_all(&line)
        .map_err(|error| format!("append to {}: {error}", path.display()))?;
    if fs.metadata(path)?.len <= MAX_BYTES {
        return Ok(());
    }
    let records = read(fs, path)?;
    // Fewer records than retained are all kept: nothing is older than them.
    let older = records.len().saturating_sub(RETAINED_RECORDS);
    let mut text = Vec::new();
    for record in records.iter().skip(older) {
        text.extend(serde_json::to_vec(record)?);
        text.push(b'\n');
    }
    write(fs, path, &text)
}

/// Name `new` wherever the history at `path` of `fs` names `old`; a
/// history that does not exist is not made. A line this build cannot read
/// stays byte for byte, and blank lines, which are no records, are
/// dropped. Its writer is the history's one writer, under the state's
/// mutex (see [`append`]).
pub fn rename_owner(fs: &dyn FileSystem, path: &Path, old: &str, new: &str) -> crate::Result<()> {
    let bytes = match fs.read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut text = Vec::with_capacity(bytes.len());
    for line in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
    {
        match serde_json::from_slice::<LeaseRecord>(line) {
            Ok(mut record) if record.owner == old => {
                new.clone_into(&mut record.owner);
                text.extend(serde_json::to_vec(&record)?);
            }
            Ok(_) | Err(_) => text.extend_from_slice(line),
        }
        text.push(b'\n');
    }
    write(fs, path, &text)
}

/// Write the history at `path` of `fs` again as `text`, plainly.
fn write(fs: &dyn FileSystem, path: &Path, text: &[u8]) -> crate::Result<()> {
    oer_host_os_files::write(fs, path, text, oer_host_os_files::NEW_FILE_MODE)
        .map_err(|error| format!("write {}: {error}", path.display()).into())
}

/// The lease history, a telemetry view (estimates, status): lines another
/// version cannot parse are skipped.
/// The history at `path` of `fs`, unreadable lines skipped.
pub fn read(fs: &dyn FileSystem, path: &Path) -> crate::Result<Vec<LeaseRecord>> {
    oer_host_os_files::jsonl::read_lossy(fs, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_host_os_files::Memory;
    use oer_lab_records::history::LeaseOutcome;

    const HISTORY: &str = "/arbiter/history.jsonl";

    /// A file system with the arbiter's directory, and the history's path.
    fn arbiter() -> (Memory, &'static Path) {
        let fs = Memory::new();
        fs.create_dir(Path::new("/arbiter")).unwrap();
        (fs, Path::new(HISTORY))
    }

    fn record(owner: &str, outcome: LeaseOutcome) -> LeaseRecord {
        LeaseRecord {
            id: 1,
            owner: owner.into(),
            work: "run x".into(),
            granted: std::time::UNIX_EPOCH,
            released: std::time::UNIX_EPOCH + std::time::Duration::from_secs(60),
            outcome,
            charged: std::time::Duration::from_secs(60),
            balance_after: oer_lab_records::standing::Standing::ZERO,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        }
    }

    /// `bytes` added at the end of `path`, as another writer or a write
    /// cut short left them.
    fn add(fs: &Memory, path: &Path, bytes: &[u8]) {
        let mut all = fs.read(path).unwrap();
        all.extend_from_slice(bytes);
        fs.put(path, &all).unwrap();
    }

    #[test]
    fn history_skips_unreadable_lines_and_stays_bounded() {
        let (fs, path) = arbiter();
        assert!(read(&fs, path).unwrap().is_empty());
        let record = record("phy", LeaseOutcome::Released);
        append(&fs, path, &record).unwrap();
        add(&fs, path, b"{\"future\":true}\n");
        append(&fs, path, &record).unwrap();
        assert_eq!(read(&fs, path).unwrap(), [record.clone(), record.clone()]);
        // Past its size the history keeps its newest records.
        let mut line = serde_json::to_vec(&record).unwrap();
        line.push(b'\n');
        while fs.metadata(path).unwrap().len <= MAX_BYTES {
            add(&fs, path, &line);
        }
        assert!(read(&fs, path).unwrap().len() > RETAINED_RECORDS);
        append(&fs, path, &record).unwrap();
        assert_eq!(read(&fs, path).unwrap().len(), RETAINED_RECORDS);
    }

    #[test]
    fn a_line_cut_short_costs_the_record_glued_to_it_alone() {
        let (fs, path) = arbiter();
        let first = record("phy", LeaseOutcome::Abandoned);
        let glued = record("mac", LeaseOutcome::Released);
        let last = record("radio", LeaseOutcome::Released);
        append(&fs, path, &first).unwrap();
        add(&fs, path, b"{\"id\":2,\"own");
        append(&fs, path, &glued).unwrap();
        append(&fs, path, &last).unwrap();
        assert_eq!(read(&fs, path).unwrap(), [first, last]);
    }

    #[test]
    fn a_history_that_cannot_be_appended_to_is_refused() {
        let (fs, path) = arbiter();
        fs.fail(
            oer_host_os_files::Operation::OpenAppend,
            oer_host_os_files::Fault::Refuse(oer_host_os_files::Errno::ACCESS),
        );
        let error = append(&fs, path, &record("phy", LeaseOutcome::Released))
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("open /arbiter/history.jsonl: Permission denied"),
            "{error}"
        );
    }

    #[test]
    fn a_rename_renames_the_records_and_keeps_an_unreadable_or_cut_line() {
        let record = |owner: &str| record(owner, LeaseOutcome::Released);
        let unreadable = b"\xff{\"owner\":\"phy\"}\n";
        for tail in [&b"{\"id\":2,\"own"[..], b"{\"owner\":\"ph\xc3"] {
            let (fs, path) = arbiter();
            append(&fs, path, &record("phy")).unwrap();
            add(&fs, path, unreadable);
            append(&fs, path, &record("mac")).unwrap();
            add(&fs, path, tail);
            rename_owner(&fs, path, "phy", "radio").unwrap();
            assert_eq!(read(&fs, path).unwrap(), [record("radio"), record("mac")]);
            let bytes = fs.read(path).unwrap();
            assert!(
                bytes
                    .windows(unreadable.len())
                    .any(|line| line == unreadable),
                "the unreadable line is not kept byte for byte"
            );
            // The cut line stays, a line of its own now.
            let mut kept = tail.to_vec();
            kept.push(b'\n');
            assert!(bytes.ends_with(&kept));
        }
    }

    #[test]
    fn a_rename_of_no_history_makes_none() {
        let (fs, path) = arbiter();
        rename_owner(&fs, path, "phy", "radio").unwrap();
        assert_eq!(fs.kind(path).unwrap(), None);
    }
}
