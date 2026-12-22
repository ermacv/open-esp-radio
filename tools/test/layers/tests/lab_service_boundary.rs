#![allow(clippy::expect_used, reason = "test code: a test may panic")]
//! The stand's clients reach its hardware only through the LAB service:
//! `cargo fw`, `cargo hil`, `cargo stand`, the HIL harness and the HIL
//! scenarios that read the service's answers build against
//! its protocol and client (`oer-tools-lab-client`), never against the service,
//! the board drivers (`oer-board-device` beneath them) or the router's SSH, directly or through another crate.
//! The records they exchange (`oer-tools-lab-records`) lie below every one
//! of their writers and readers. One package, named here, holds both the
//! service and the client commands: `cargo stand`'s executable
//! (`oer-tools-lab-stand`), whose `serve` runs the service from the tree
//! the client is run from. No other package reaches the service.
use std::collections::{BTreeMap, BTreeSet};

/// The service's implementation and the drivers only it runs.
const IMPLEMENTATION: [&str; 4] = [
    "oer-board-device",
    "oer-tools-lab-service",
    "oer-tools-lab-board",
    "oer-tools-lab-router",
];
/// The one package that reaches both the service and a client: `cargo
/// stand`'s executable.
const ENTRY: &str = "oer-tools-lab-stand";

/// The service's clients.
const CLIENTS: [&str; 5] = [
    "oer-tools-lab-client",
    "oer-tools-hil-harness",
    "oer-tools-hil-cli",
    "oer-tools-image-cli",
    "oer-tools-lab-cli",
];

/// The records' writers and readers, none of which the records reach.
const RECORD_USERS: [&str; 8] = [
    "oer-tools-lab-arbiter",
    "oer-tools-lab-client",
    "oer-tools-lab-router",
    "oer-tools-lab-service",
    "oer-tools-lab-cli",
    "oer-tools-hil-harness",
    "oer-tools-hil-cli",
    "oer-tools-image-cli",
];

/// Every package of `Cargo.lock` with the names of its dependencies.
fn lock() -> BTreeMap<String, Vec<String>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let text = std::fs::read_to_string(root.join("Cargo.lock")).expect("Cargo.lock is readable");
    let lock: toml::Value = toml::from_str(&text).expect("Cargo.lock is TOML");
    lock.get("package")
        .and_then(toml::Value::as_array)
        .expect("Cargo.lock lists packages")
        .iter()
        .map(|package| {
            let name = package["name"].as_str().expect("a package has a name");
            let dependencies = package
                .get("dependencies")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
                // `name version` when two versions are locked.
                .map(|dependency| {
                    dependency
                        .split(' ')
                        .next()
                        .unwrap_or(dependency)
                        .to_owned()
                })
                .collect();
            (name.to_owned(), dependencies)
        })
        .collect()
}

/// `package` and every package it reaches.
fn closure(lock: &BTreeMap<String, Vec<String>>, package: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::from([package.to_owned()]);
    let mut pending = vec![package.to_owned()];
    while let Some(next) = pending.pop() {
        for dependency in lock.get(&next).into_iter().flatten() {
            if seen.insert(dependency.clone()) {
                pending.push(dependency.clone());
            }
        }
    }
    seen
}

#[test]
fn clients_reach_the_hardware_only_through_the_lab_service() {
    let lock = lock();
    for client in CLIENTS {
        assert!(lock.contains_key(client), "{client} is not in Cargo.lock");
        let reached = closure(&lock, client);
        let forbidden = IMPLEMENTATION
            .iter()
            .filter(|implementation| reached.contains(**implementation))
            .collect::<Vec<_>>();
        assert!(
            forbidden.is_empty(),
            "{client} builds against {forbidden:?}: use oer-tools-lab-client and a service operation"
        );
    }
    assert!(closure(&lock, "oer-tools-lab-service").contains("oer-tools-lab-board"));
}

#[test]
fn only_the_named_entry_holds_the_service_beside_a_client() {
    let lock = lock();
    let entry = closure(&lock, ENTRY);
    assert!(entry.contains("oer-tools-lab-service") && entry.contains("oer-tools-lab-cli"));
    let reaching = lock
        .keys()
        .filter(|package| {
            !IMPLEMENTATION.contains(&package.as_str())
                && closure(&lock, package).contains("oer-tools-lab-service")
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        reaching,
        [ENTRY],
        "only {ENTRY} may build against oer-tools-lab-service"
    );
}

#[test]
fn the_records_lie_below_their_writers_and_readers() {
    let lock = lock();
    let records = closure(&lock, "oer-tools-lab-records");
    for user in RECORD_USERS {
        assert!(lock.contains_key(user), "{user} is not in Cargo.lock");
        assert!(
            !records.contains(user),
            "oer-tools-lab-records builds against {user}"
        );
    }
    // A command that only asks the service builds without its scheduler, and
    // the router's parse without the client it answers.
    for client in [
        "oer-tools-lab-client",
        "oer-tools-hil-harness",
        "oer-tools-hil-cli",
        "oer-tools-image-cli",
    ] {
        assert!(
            !closure(&lock, client).contains("oer-tools-lab-arbiter"),
            "{client} builds against oer-tools-lab-arbiter: its records are oer-tools-lab-records'"
        );
    }
    assert!(
        !closure(&lock, "oer-tools-lab-router").contains("oer-tools-lab-client"),
        "oer-tools-lab-router builds against oer-tools-lab-client: the station link is oer-tools-lab-records'"
    );
}
