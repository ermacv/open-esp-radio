//! The stand's clients reach its hardware only through the LAB service:
//! `cargo stand` builds against
//! its protocol and client (`oer-lab-client`), never against the service,
//! the board drivers (`oer-board-device` beneath them), the laptop's radio, the phone's ADB or the router's SSH, directly or through another crate.
//! `cargo fw`, `cargo hil` and a scenario of one board are anybody's who has a board. They reach one by the way to a
//! board alone (`oer-lab-access`), whose direct way opens the board's own port and nothing of a laboratory's.
//! The records they exchange (`oer-lab-records`) lie below every one
//! of their writers and readers. One package, named here, holds both the
//! service and the client commands: `cargo stand`'s executable
//! (`oer-lab-stand`), whose `serve` runs the service from the tree
//! the client is run from. No other package reaches the service.
use std::collections::{BTreeMap, BTreeSet};

/// The service's implementation and the drivers only it runs.
const IMPLEMENTATION: [&str; 7] = [
    "oer-board-device",
    "oer-lab-service",
    "oer-lab-board",
    "oer-lab-capture",
    "oer-lab-laptop",
    "oer-lab-phone",
    "oer-lab-router",
];
/// The one package that reaches both the service and a client: `cargo
/// stand`'s executable.
const ENTRY: &str = "oer-lab-stand";

/// The service's clients.
const CLIENTS: [&str; 2] = ["oer-lab-client", "oer-lab-cli"];
/// Those that work on anybody's board.
const ON_THE_WAY: [&str; 3] = ["oer-tools-fw", "oer-hil-host-harness", "oer-hil-host-cli"];
/// What opens one attached board, and those that name it: the service with its boards, and the way to a board.
const ONE_BOARD: &str = "oer-board-device";
const ON_ONE_BOARD: [&str; 3] = ["oer-lab-access", "oer-lab-board", "oer-lab-service"];

/// The records' writers and readers, none of which the records reach.
const RECORD_USERS: [&str; 9] = [
    "oer-lab-arbiter",
    "oer-lab-client",
    "oer-lab-phone",
    "oer-lab-router",
    "oer-lab-service",
    "oer-lab-cli",
    "oer-hil-host-harness",
    "oer-hil-host-cli",
    "oer-tools-fw",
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
            "{client} builds against {forbidden:?}: use oer-lab-client and a service operation"
        );
    }
    assert!(closure(&lock, "oer-lab-service").contains("oer-lab-board"));
}

#[test]
fn a_board_is_opened_by_the_service_and_by_the_way_to_a_board_alone() {
    let lock = lock();
    let naming = lock
        .iter()
        .filter(|(_, named)| named.iter().any(|name| name == ONE_BOARD))
        .map(|(package, _)| package.as_str())
        .collect::<Vec<_>>();
    assert_eq!(naming, ON_ONE_BOARD);
    for program in ON_THE_WAY {
        let reached = closure(&lock, program);
        let laboratory = IMPLEMENTATION
            .iter()
            .filter(|implementation| **implementation != ONE_BOARD)
            .filter(|implementation| reached.contains(**implementation))
            .collect::<Vec<_>>();
        assert!(
            reached.contains("oer-lab-access") && laboratory.is_empty(),
            "{program}: {laboratory:?}"
        );
    }
}

#[test]
fn only_the_named_entry_holds_the_service_beside_a_client() {
    let lock = lock();
    let entry = closure(&lock, ENTRY);
    assert!(entry.contains("oer-lab-service") && entry.contains("oer-lab-cli"));
    let reaching = lock
        .keys()
        .filter(|package| {
            !IMPLEMENTATION.contains(&package.as_str())
                && closure(&lock, package).contains("oer-lab-service")
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        reaching,
        [ENTRY],
        "only {ENTRY} may build against oer-lab-service"
    );
}

#[test]
fn the_records_lie_below_their_writers_and_readers() {
    let lock = lock();
    let records = closure(&lock, "oer-lab-records");
    for user in RECORD_USERS {
        assert!(lock.contains_key(user), "{user} is not in Cargo.lock");
        assert!(
            !records.contains(user),
            "oer-lab-records builds against {user}"
        );
    }
    // A command that only asks the service builds without its scheduler, and
    // the router's parse without the client it answers.
    for client in [
        "oer-lab-client",
        "oer-hil-host-harness",
        "oer-hil-host-cli",
        "oer-tools-fw",
    ] {
        assert!(
            !closure(&lock, client).contains("oer-lab-arbiter"),
            "{client} builds against oer-lab-arbiter: its records are oer-lab-records'"
        );
    }
    assert!(
        !closure(&lock, "oer-lab-router").contains("oer-lab-client"),
        "oer-lab-router builds against oer-lab-client: the station link is oer-lab-records'"
    );
}
