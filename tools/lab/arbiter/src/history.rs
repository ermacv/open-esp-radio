//! Completed leases, the input of duration estimates and the status report.

use std::{fs, path::Path};

use oer_tools_os_durable::jsonl::{Durability, Repair};
use serde::{Deserialize, Serialize};

/// A history larger than this keeps only its newest records.
const MAX_BYTES: u64 = 1 << 20;
const RETAINED_RECORDS: usize = 2000;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeaseOutcome {
    Released,
    /// The holder exited without releasing; another process reaped it.
    Abandoned,
    /// Released at a boundary to a waiter with a higher balance, to queue
    /// its remaining work.
    YieldedToBalance,
    /// Terminated at the hard limit every lease has.
    HardLimit,
    /// Stopped by `cargo stand preempt`; the record names who and why.
    PreemptedOnRequest,
}

/// Why a lease was granted: its owner's balance against the other owners
/// whose conflicting requests waited.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct GrantReason {
    pub balance_ms: i64,
    pub over: Vec<OwnerBalance>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OwnerBalance {
    pub owner: String,
    pub balance_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeaseRecord {
    pub id: u64,
    pub owner: String,
    pub work: String,
    pub granted_unix: u64,
    pub released_unix: u64,
    pub outcome: LeaseOutcome,
    /// The held time charged to the owner.
    #[serde(default)]
    pub charged_ms: u64,
    /// The owner's balance at release.
    #[serde(default)]
    pub balance_after_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<GrantReason>,
    /// Who stopped the lease with `cargo stand preempt`, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preempted: Option<crate::preempt::Preemption>,
    /// HIL scenarios the lease executed, when its holder named them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios: Vec<String>,
    /// The HIL run the lease executed, when a runner requested it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub unknown: crate::Unknown,
}

impl LeaseRecord {
    pub fn duration_secs(&self) -> u64 {
        self.released_unix.saturating_sub(self.granted_unix)
    }
}

/// Append `record` to the history at `path`, keeping it bounded, and
/// answer what a torn tail's cut kept. The history is telemetry: the
/// append is not synced. Its one writer is the LAB service (its instance
/// lock, `service.lock`), which appends under its state's mutex; that also
/// serializes the rewrite that bounds the file.
pub fn append(path: &Path, record: &LeaseRecord) -> crate::Result<Repair> {
    let appended = oer_tools_os_durable::jsonl::append(path, record, Durability::Cached)?;
    if fs::metadata(path)?.len() <= MAX_BYTES {
        return Ok(appended);
    }
    let trimmed =
        oer_tools_os_durable::jsonl::retain_newest::<LeaseRecord>(path, RETAINED_RECORDS)?;
    Ok(crate::journal::first_cut(appended, trimmed))
}

/// Name `new` wherever the history at `path` names `old`, and answer what
/// a torn tail's cut kept. Lines this build cannot read are kept as they
/// are. Its writer is the history's one writer, under the state's mutex
/// (see [`append`]).
pub fn rename_owner(path: &Path, old: &str, new: &str) -> crate::Result<Repair> {
    oer_tools_os_durable::jsonl::rewrite(path, |mut record: LeaseRecord| {
        (record.owner == old).then(|| {
            new.clone_into(&mut record.owner);
            record
        })
    })
}

/// The lease history, a telemetry view (estimates, status): lines another
/// version cannot parse are skipped.
/// The history at `path`, unreadable lines skipped.
pub fn read(path: &Path) -> crate::Result<Vec<LeaseRecord>> {
    oer_tools_os_durable::jsonl::read_lossy(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn history_skips_unreadable_lines_and_stays_bounded() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.jsonl");
        assert!(read(&path).unwrap().is_empty());
        let record = LeaseRecord {
            id: 1,
            owner: "phy".into(),
            work: "run x".into(),
            granted_unix: 10,
            released_unix: 70,
            outcome: LeaseOutcome::Released,
            charged_ms: 60_000,
            balance_after_ms: -60_000,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        };
        append(&path, &record).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"future\":true}\n")
            .unwrap();
        append(&path, &record).unwrap();
        assert_eq!(read(&path).unwrap(), [record.clone(), record.clone()]);
        for _ in 0..RETAINED_RECORDS + 10 {
            oer_tools_os_durable::jsonl::append(&path, &record, Durability::Cached).unwrap();
        }
        oer_tools_os_durable::jsonl::retain_newest::<LeaseRecord>(&path, RETAINED_RECORDS).unwrap();
        assert_eq!(read(&path).unwrap().len(), RETAINED_RECORDS);
    }

    #[test]
    fn the_service_appends_to_a_history_with_a_torn_tail_without_loss() {
        let directory = tempfile::tempdir().unwrap();
        let path = crate::Arbiter::at(directory.path()).unwrap().history_path();
        let record = LeaseRecord {
            id: 1,
            owner: "phy".into(),
            work: "run x".into(),
            granted_unix: 10,
            released_unix: 70,
            outcome: LeaseOutcome::Abandoned,
            charged_ms: 60_000,
            balance_after_ms: -60_000,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        };
        assert_eq!(append(&path, &record).unwrap(), Repair::Clean);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"id\":2,\"own")
            .unwrap();
        assert_eq!(read(&path).unwrap(), std::slice::from_ref(&record));
        let Repair::Cut(kept) = append(&path, &record).unwrap() else {
            panic!("the torn tail was not cut");
        };
        assert_eq!(fs::read(&kept.path).unwrap(), b"{\"id\":2,\"own");
        assert_eq!(read(&path).unwrap(), [record.clone(), record]);
    }

    #[test]
    fn a_rename_renames_the_records_keeps_an_unreadable_line_and_cuts_a_torn_tail() {
        let record = |owner: &str| LeaseRecord {
            id: 1,
            owner: owner.into(),
            work: "run x".into(),
            granted_unix: 10,
            released_unix: 70,
            outcome: LeaseOutcome::Released,
            charged_ms: 60_000,
            balance_after_ms: -60_000,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        };
        let unreadable = b"\xff{\"owner\":\"phy\"}\n";
        for tail in [&b"{\"id\":2,\"own"[..], b"{\"owner\":\"ph\xc3"] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("history.jsonl");
            assert_eq!(append(&path, &record("phy")).unwrap(), Repair::Clean);
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(unreadable).unwrap();
            drop(file);
            assert_eq!(append(&path, &record("mac")).unwrap(), Repair::Clean);
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(tail)
                .unwrap();
            let Repair::Cut(kept) = rename_owner(&path, "phy", "radio").unwrap() else {
                panic!("the torn tail was not cut");
            };
            assert_eq!(fs::read(&kept.path).unwrap(), tail);
            assert_eq!(read(&path).unwrap(), [record("radio"), record("mac")]);
            let bytes = fs::read(&path).unwrap();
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
