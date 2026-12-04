//! Completed leases, the input of duration estimates and the status report.

use std::{path::Path, time::SystemTime};

use oer_tools_lab_records::history::LeaseRecord;
use oer_tools_os_durable::{
    FileSystem,
    jsonl::{Durability, Repair},
};

/// A history larger than this keeps only its newest records.
const MAX_BYTES: u64 = 1 << 20;
const RETAINED_RECORDS: usize = 2000;

/// Append `record` to the history at `path` of `fs`, keeping it bounded,
/// and answer what a torn tail's cut kept, under `now`. The history is
/// telemetry: the append is not synced. Its one writer is the LAB service (its instance
/// lock, `service.lock`), which appends under its state's mutex; that also
/// serializes the rewrite that bounds the file.
pub fn append(
    fs: &dyn FileSystem,
    path: &Path,
    record: &LeaseRecord,
    now: SystemTime,
) -> crate::Result<Repair> {
    let appended = oer_tools_os_durable::jsonl::append(fs, path, record, Durability::Cached, now)?;
    if fs.metadata(path)?.len <= MAX_BYTES {
        return Ok(appended);
    }
    let trimmed =
        oer_tools_os_durable::jsonl::retain_newest::<LeaseRecord>(fs, path, RETAINED_RECORDS, now)?;
    Ok(crate::journal::first_cut(appended, trimmed))
}

/// Name `new` wherever the history at `path` of `fs` names `old`, and
/// answer what a torn tail's cut kept, under `now`. Lines this build cannot read are kept as they
/// are. Its writer is the history's one writer, under the state's mutex
/// (see [`append`]).
pub fn rename_owner(
    fs: &dyn FileSystem,
    path: &Path,
    old: &str,
    new: &str,
    now: SystemTime,
) -> crate::Result<Repair> {
    oer_tools_os_durable::jsonl::rewrite(
        fs,
        path,
        |mut record: LeaseRecord| {
            (record.owner == old).then(|| {
                new.clone_into(&mut record.owner);
                record
            })
        },
        now,
    )
}

/// The lease history, a telemetry view (estimates, status): lines another
/// version cannot parse are skipped.
/// The history at `path` of `fs`, unreadable lines skipped.
pub fn read(fs: &dyn FileSystem, path: &Path) -> crate::Result<Vec<LeaseRecord>> {
    oer_tools_os_durable::jsonl::read_lossy(fs, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_lab_records::history::LeaseOutcome;
    use oer_tools_os_durable::Memory;
    use std::sync::Arc;

    fn at() -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000)
    }

    fn record(owner: &str, outcome: LeaseOutcome) -> LeaseRecord {
        LeaseRecord {
            id: 1,
            owner: owner.into(),
            work: "run x".into(),
            granted_unix: 10,
            released_unix: 70,
            outcome,
            charged_ms: 60_000,
            balance_after_ms: -60_000,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        }
    }

    /// `bytes` added at the end of `path`, as another writer or a crash
    /// left them.
    fn add(fs: &Memory, path: &Path, bytes: &[u8]) {
        let mut all = fs.read(path).unwrap();
        all.extend_from_slice(bytes);
        fs.put(path, &all).unwrap();
    }

    #[test]
    fn history_skips_unreadable_lines_and_stays_bounded() {
        let fs = Memory::new();
        let path = Path::new("/arbiter/history.jsonl");
        assert!(read(&fs, path).unwrap().is_empty());
        let record = record("phy", LeaseOutcome::Released);
        append(&fs, path, &record, at()).unwrap();
        add(&fs, path, b"{\"future\":true}\n");
        append(&fs, path, &record, at()).unwrap();
        assert_eq!(read(&fs, path).unwrap(), [record.clone(), record.clone()]);
        // Past its size the history keeps its newest records.
        while fs.metadata(path).unwrap().len <= MAX_BYTES {
            oer_tools_os_durable::jsonl::append(&fs, path, &record, Durability::Cached, at())
                .unwrap();
        }
        assert!(read(&fs, path).unwrap().len() > RETAINED_RECORDS);
        append(&fs, path, &record, at()).unwrap();
        assert_eq!(read(&fs, path).unwrap().len(), RETAINED_RECORDS);
    }

    #[test]
    fn the_service_appends_to_a_history_with_a_torn_tail_without_loss() {
        let fs = Arc::new(Memory::new());
        let path = crate::Arbiter::at(fs.clone(), "/arbiter")
            .unwrap()
            .history_path();
        let record = record("phy", LeaseOutcome::Abandoned);
        assert_eq!(append(&*fs, &path, &record, at()).unwrap(), Repair::Clean);
        add(&fs, &path, b"{\"id\":2,\"own");
        assert_eq!(read(&*fs, &path).unwrap(), std::slice::from_ref(&record));
        let Repair::Cut(kept) = append(&*fs, &path, &record, at()).unwrap() else {
            panic!("the torn tail was not cut");
        };
        assert_eq!(fs.read(&kept.path).unwrap(), b"{\"id\":2,\"own");
        assert_eq!(read(&*fs, &path).unwrap(), [record.clone(), record]);
    }

    #[test]
    fn a_history_that_cannot_be_appended_to_is_refused() {
        let fs = Memory::new();
        let path = Path::new("/arbiter/history.jsonl");
        fs.fail(
            oer_tools_os_durable::Operation::OpenAppend,
            oer_tools_os_durable::Fault::Refuse(oer_tools_os_durable::Errno::ACCESS),
        );
        let error = append(&fs, path, &record("phy", LeaseOutcome::Released), at())
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("open /arbiter/history.jsonl: Permission denied"),
            "{error}"
        );
    }

    #[test]
    fn a_rename_renames_the_records_keeps_an_unreadable_line_and_cuts_a_torn_tail() {
        let record = |owner: &str| record(owner, LeaseOutcome::Released);
        let unreadable = b"\xff{\"owner\":\"phy\"}\n";
        for tail in [&b"{\"id\":2,\"own"[..], b"{\"owner\":\"ph\xc3"] {
            let fs = Memory::new();
            let path = Path::new("/arbiter/history.jsonl");
            assert_eq!(
                append(&fs, path, &record("phy"), at()).unwrap(),
                Repair::Clean
            );
            add(&fs, path, unreadable);
            assert_eq!(
                append(&fs, path, &record("mac"), at()).unwrap(),
                Repair::Clean
            );
            add(&fs, path, tail);
            let Repair::Cut(kept) = rename_owner(&fs, path, "phy", "radio", at()).unwrap() else {
                panic!("the torn tail was not cut");
            };
            assert_eq!(fs.read(&kept.path).unwrap(), tail);
            assert_eq!(read(&fs, path).unwrap(), [record("radio"), record("mac")]);
            let bytes = fs.read(path).unwrap();
            assert!(
                bytes
                    .windows(unreadable.len())
                    .any(|line| line == unreadable),
                "the unreadable line is not kept byte for byte"
            );
            assert!(bytes.ends_with(b"\n"));
            assert!(!bytes.windows(tail.len()).any(|part| part == tail));
        }
    }
}
