use super::*;
use crate::scheduler::Scheduler;
use oer_host_os_files::{Errno, Fault, Kind, Memory, Operation};
use std::sync::Arc;

fn now() -> crate::Now {
    crate::Now {
        run: oer_portable_time_values::Instant::EPOCH,
        wall: std::time::SystemTime::UNIX_EPOCH,
    }
}

const A: &str = "02:00:00:00:00:0A";
const B: &str = "02:00:00:00:00:0B";

fn previous(fs: &Memory, directory: &Path, holders: &str) {
    fs.put(
        &directory.join("state.json"),
        format!(
            r#"{{"schema": 3, "next_id": 9, "queue": [], "holders": [{holders}],
            "balances": {{"ann": {{"balance_ms": -2397, "last_active_unix_ms": 1}}}},
            "settled_unix_ms": 1}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    fs.put(
        &directory.join("maintenance.json"),
        format!(
            r#"{{"schema": 1, "boards": [
            {{"mac": "{A}", "owner": "bob", "reason": "rewiring", "since_unix": 5}},
            {{"mac": "{B}", "owner": "quarantine", "reason": "its ROM did not answer",
              "since_unix": 6, "kind": "quarantine", "trigger": "unreachable"}}]}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    fs.put(&directory.join("history.jsonl"), b"{}\n").unwrap();
}

#[test]
fn balances_maintenance_and_quarantine_carry_over() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/cache/arbiter");
    previous(&fs, old, "");
    let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
    let imported = super::previous(old, &arbiter).unwrap().unwrap();
    assert_eq!(
        imported,
        Imported {
            balances: 1,
            maintenance: 1,
            quarantined: 1,
            records: vec!["history.jsonl".to_owned()],
        }
    );
    assert_eq!(fs.kind(old).unwrap(), None);
    assert_eq!(
        fs.kind(&Path::new("/root/cache").join(IMPORTED)).unwrap(),
        Some(Kind::Directory)
    );
    assert_eq!(
        fs.read(&arbiter.directory().join("history.jsonl")).unwrap(),
        b"{}\n"
    );
    let (scheduler, _) = Scheduler::open(
        &*fs,
        &arbiter.state_path(),
        vec![format!("board:{A}"), format!("board:{B}")],
        now(),
    )
    .unwrap();
    assert_eq!(scheduler.maintenance()[0].reason, "rewiring");
    assert!(matches!(
        scheduler.readiness(&format!("board:{B}")),
        Some(Readiness::Unavailable { emission: Emission::Unknown, reason, .. })
            if reason.contains("its ROM did not answer")
    ));
    // Once imported, nothing is imported again.
    previous(&fs, old, "");
    assert_eq!(super::previous(old, &arbiter).unwrap(), None);
}

#[test]
fn a_queue_with_leases_held_is_not_imported() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/arbiter");
    previous(&fs, old, r#"{"held": true}"#);
    let arbiter = Arbiter::at(fs.clone(), "/root/state").unwrap();
    let refused = super::previous(old, &arbiter).unwrap_err().to_string();
    assert!(refused.contains("still holds 1 lease"), "{refused}");
    assert!(fs.kind(&old.join("state.json")).unwrap().is_some());
    assert_eq!(fs.kind(&arbiter.state_path()).unwrap(), None);
}

#[test]
fn an_import_that_cannot_write_its_state_leaves_the_previous_directory() {
    for fault in [
        (Operation::Create, Fault::Refuse(Errno::NOSPC)),
        (
            Operation::Write,
            Fault::Short {
                written: 3,
                error: Errno::NOSPC,
            },
        ),
    ] {
        let fs = Arc::new(Memory::new());
        let old = Path::new("/root/cache/arbiter");
        previous(&fs, old, "");
        let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
        fs.fail(fault.0, fault.1);
        assert!(super::previous(old, &arbiter).is_err());
        fs.heal();
        // Nothing of the state is left: the next start imports it.
        assert_eq!(fs.kind(old).unwrap(), Some(Kind::Directory));
        assert_eq!(fs.kind(&arbiter.state_path()).unwrap(), None);
        assert!(super::previous(old, &arbiter).unwrap().is_some());
    }
}

#[test]
fn an_import_killed_while_writing_its_state_is_imported_again_over_its_part() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/cache/arbiter");
    previous(&fs, old, "");
    let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
    // A kill between the state's creation and the end of its write.
    fs.put(&arbiter.state_path(), b"{\n  \"sche").unwrap();
    let imported = super::previous(old, &arbiter).unwrap().unwrap();
    assert_eq!(imported.balances, 1);
    assert_eq!(fs.kind(old).unwrap(), None);
    let (scheduler, _) = Scheduler::open(
        &*fs,
        &arbiter.state_path(),
        vec![format!("board:{A}")],
        now(),
    )
    .unwrap();
    assert_eq!(scheduler.maintenance()[0].reason, "rewiring");
}

#[test]
fn a_previous_directory_that_cannot_be_looked_at_is_refused_not_absent() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/cache/arbiter");
    previous(&fs, old, "");
    let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
    // The previous directory, then the service's state, which is read: the
    // refused look is the last one.
    for (operation, refused) in [
        (Operation::Metadata, old.to_owned()),
        (Operation::Read, arbiter.state_path()),
    ] {
        fs.fail_after(operation, 0, Fault::Refuse(Errno::ACCESS));
        let error = super::previous(old, &arbiter).unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
            Some(Errno::ACCESS.raw_os_error()),
            "{error}"
        );
        assert_eq!(fs.asked(operation).last(), Some(&refused));
        fs.heal();
    }
    // Nothing was written or moved.
    assert_eq!(fs.kind(&arbiter.state_path()).unwrap(), None);
    assert_eq!(fs.kind(old).unwrap(), Some(Kind::Directory));
}

#[test]
fn a_record_that_cannot_be_looked_at_is_refused_not_skipped() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/cache/arbiter");
    previous(&fs, old, "");
    let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
    // Past the guard's look at the previous directory, the first record,
    // then where it goes: the refused look is the last one.
    let to = arbiter.directory().join("history.jsonl");
    for (looked, refused) in [(1, old.join("history.jsonl")), (2, to)] {
        fs.fail_after(Operation::Metadata, looked, Fault::Refuse(Errno::ACCESS));
        let error = super::previous(old, &arbiter).unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
            Some(Errno::ACCESS.raw_os_error()),
            "{error}"
        );
        assert_eq!(fs.asked(Operation::Metadata).last(), Some(&refused));
        fs.heal();
    }
    assert!(fs.asked(Operation::Copy).is_empty());
    assert_eq!(fs.kind(&arbiter.state_path()).unwrap(), None);
    // The next start imports it, the record included.
    let imported = super::previous(old, &arbiter).unwrap().unwrap();
    assert_eq!(imported.records, ["history.jsonl"]);
}
