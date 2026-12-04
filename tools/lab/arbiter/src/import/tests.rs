use super::*;
use crate::scheduler::Scheduler;
use oer_tools_os_durable::{Errno, Fault, Memory, Operation};
use std::sync::Arc;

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
    assert!(!fs.exists(old) && fs.is_dir(&Path::new("/root/cache").join(IMPORTED)));
    assert_eq!(
        fs.read(&arbiter.directory().join("history.jsonl")).unwrap(),
        b"{}\n"
    );
    let (scheduler, _) = Scheduler::open(
        &*fs,
        &arbiter.state_path(),
        vec![format!("board:{A}"), format!("board:{B}")],
        1,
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
    assert!(fs.exists(&old.join("state.json")) && !fs.exists(&arbiter.state_path()));
}

#[test]
fn an_import_that_cannot_write_its_state_leaves_the_previous_directory() {
    let fs = Arc::new(Memory::new());
    let old = Path::new("/root/cache/arbiter");
    previous(&fs, old, "");
    let arbiter = Arbiter::at(fs.clone(), "/root/state/arbiter").unwrap();
    fs.fail(Operation::CreateNew, Fault::Refuse(Errno::NOSPC));
    assert!(super::previous(old, &arbiter).is_err());
    fs.heal();
    assert!(fs.is_dir(old) && !fs.exists(&arbiter.state_path()));
    // The next start imports it.
    assert!(super::previous(old, &arbiter).unwrap().is_some());
}
