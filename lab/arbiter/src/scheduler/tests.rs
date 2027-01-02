use super::*;
use oer_lab_records::claims::{AIR, Claim};
use oer_lab_records::readiness::{Emission, OBSERVER, PHONE, ROUTER};

const A: &str = "board:02:00:00:00:00:0a";
const B: &str = "board:02:00:00:00:00:0b";
/// The moment every test starts at, and the same `later`.
fn after(later: Duration) -> Now {
    let start = Duration::from_secs(1_000);
    Now {
        run: Instant::EPOCH.saturating_add(run_time(start + later)),
        wall: SystemTime::UNIX_EPOCH + start + later,
    }
}

fn now() -> Now {
    after(Duration::ZERO)
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn stand() -> Vec<String> {
    vec![A.to_owned(), B.to_owned(), ROUTER.to_owned()]
}

fn queued(owner: &str, claims: Vec<Claim>) -> Queued {
    Queued {
        owner: owner.to_owned(),
        work: format!("work of {owner}"),
        scenarios: Vec::new(),
        run: None,
        claims,
        one_of: Vec::new(),
        priority: Priority::Ordinary,
        estimate: seconds(60),
        client: ProcessIdentity {
            pid: 1,
            start_ticks: 1,
        },
    }
}

fn grant(scheduler: &mut Scheduler) -> Vec<u64> {
    let mut next = 0;
    scheduler
        .grant(now(), &mut || {
            next += 1;
            format!("token-{next}")
        })
        .into_iter()
        .map(|granted| granted.lease)
        .collect()
}

/// A scheduler whose every resource was confirmed ready.
fn ready() -> Scheduler {
    let (mut scheduler, resumed) = Scheduler::resume(State::default(), stand(), now());
    for recovery in &resumed.recoveries {
        assert!(scheduler.confirm(recovery, Confirmation::Ready));
    }
    scheduler
}

fn recovering(scheduler: &Scheduler, resource: &str) -> Recovery {
    match scheduler.readiness(resource) {
        Some(Readiness::Recovering { generation, .. }) => Recovery {
            resource: resource.to_owned(),
            generation: *generation,
        },
        other => panic!("{resource} is not recovering: {other:?}"),
    }
}

#[test]
fn a_resource_never_confirmed_is_recovered_before_its_first_grant() {
    let (mut scheduler, resumed) = Scheduler::resume(State::default(), stand(), now());
    assert_eq!(resumed.recoveries.len(), 3);
    let id = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    assert!(grant(&mut scheduler).is_empty());
    let a = recovering(&scheduler, A);
    assert!(scheduler.confirm(&a, Confirmation::Ready));
    assert_eq!(grant(&mut scheduler), vec![id]);
    assert!(matches!(
        scheduler.readiness(A),
        Some(Readiness::InUse { lease, generation, .. }) if *lease == id && *generation > a.generation
    ));
}

#[test]
fn the_end_of_a_lease_leaves_its_board_unavailable_until_its_driver_confirms() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![first]);
    let ended = scheduler
        .end(first, LeaseOutcome::Abandoned, after(seconds(1)))
        .unwrap();
    assert_eq!(ended.record.outcome, LeaseOutcome::Abandoned);
    assert_eq!(ended.recoveries, vec![recovering(&scheduler, A)]);
    let second = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    assert!(grant(&mut scheduler).is_empty());
    assert!(scheduler.confirm(&ended.recoveries[0], Confirmation::Ready));
    assert_eq!(grant(&mut scheduler), vec![second]);
}

#[test]
fn a_confirmation_of_an_older_generation_changes_nothing() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    let old = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    assert!(scheduler.confirm(&old, Confirmation::Ready));
    let second = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![second]);
    // The first lease's recovery reports late, during the second lease.
    assert!(!scheduler.confirm(&old, Confirmation::Ready));
    assert!(
        matches!(scheduler.readiness(A), Some(Readiness::InUse { lease, .. }) if *lease == second)
    );
    let current = scheduler
        .end(second, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    assert!(!scheduler.confirm(&old, Confirmation::Ready));
    assert_eq!(recovering(&scheduler, A), current);
}

#[test]
fn conflicting_requests_wait_and_independent_ones_run_at_once() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    let conflicting = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    let independent = scheduler.enqueue(queued("cat", vec![Claim::board(&B[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![first, independent]);
    assert!(grant(&mut scheduler).is_empty());
    let a = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    scheduler.confirm(&a, Confirmation::Ready);
    assert_eq!(grant(&mut scheduler), vec![conflicting]);
}

#[test]
fn a_board_left_unconfirmed_closes_the_air_to_another_board() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(
        queued("ann", vec![Claim::board(&A[6..]), Claim::shared(AIR)]),
        now().wall,
    );
    grant(&mut scheduler);
    let a = scheduler
        .end(first, LeaseOutcome::Abandoned, now())
        .unwrap()
        .recoveries
        .remove(0);
    let radio = scheduler.enqueue(
        queued("bob", vec![Claim::board(&B[6..]), Claim::shared(AIR)]),
        now().wall,
    );
    assert!(
        grant(&mut scheduler).is_empty(),
        "board A may still radiate"
    );
    assert!(scheduler.confirm(
        &a,
        Confirmation::Unavailable {
            reason: "neither its image nor its ROM answered".to_owned(),
            emission: Emission::Unknown,
        }
    ));
    assert!(
        grant(&mut scheduler).is_empty(),
        "a quarantine is not quiet"
    );
    let again = scheduler.release(A).unwrap();
    assert!(scheduler.confirm(
        &again,
        Confirmation::Unavailable {
            reason: "its hub port is off".to_owned(),
            emission: Emission::Quiet,
        }
    ));
    assert_eq!(grant(&mut scheduler), vec![radio]);
}

#[test]
fn work_without_the_air_runs_beside_a_board_in_recovery() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    scheduler.end(first, LeaseOutcome::Released, now()).unwrap();
    let quiet = scheduler.enqueue(queued("bob", vec![Claim::board(&B[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![quiet]);
}

#[test]
fn a_failed_recovery_holds_the_resource_until_a_person_returns_it() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    let a = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    let reason = "neither its image nor its ROM answered".to_owned();
    scheduler.confirm(
        &a,
        Confirmation::Unavailable {
            reason: reason.clone(),
            emission: Emission::Unknown,
        },
    );
    let waiting = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    assert!(grant(&mut scheduler).is_empty());
    assert!(matches!(
        scheduler.readiness(A),
        Some(Readiness::Unavailable { reason: held, .. }) if *held == reason
    ));
    assert!(
        scheduler.release(B).is_none(),
        "a ready board is not returned"
    );
    let again = scheduler.release(A).unwrap();
    assert!(again.generation > a.generation);
    assert!(grant(&mut scheduler).is_empty());
    scheduler.confirm(&again, Confirmation::Ready);
    assert_eq!(grant(&mut scheduler), vec![waiting]);
}

#[test]
fn the_whole_stand_waits_for_every_resource() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    let a = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    let whole = scheduler.enqueue(queued("bob", Vec::new()), now().wall);
    assert!(grant(&mut scheduler).is_empty());
    scheduler.confirm(&a, Confirmation::Ready);
    let granted = scheduler.grant(now(), &mut || "token".to_owned());
    assert_eq!(granted.len(), 1);
    assert_eq!(granted[0].lease, whole);
    assert_eq!(granted[0].resources.len(), 3, "boards and router");
}

#[test]
fn a_restart_ends_held_leases_and_recovers_their_resources_first() {
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    let mut scheduler = ready();
    let held = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    scheduler.enqueue(queued("bob", vec![Claim::board(&B[6..])]), now().wall);
    scheduler.save(&fs, path).unwrap();

    let (mut scheduler, resumed) = Scheduler::open(&fs, path, stand(), after(seconds(5))).unwrap();
    assert_eq!(resumed.abandoned.len(), 1);
    assert_eq!(resumed.abandoned[0].id, held);
    assert_eq!(resumed.abandoned[0].outcome, LeaseOutcome::Abandoned);
    assert!(resumed.recoveries.contains(&recovering(&scheduler, A)));
    assert!(
        scheduler.state.queue.is_empty(),
        "waiters left with their clients"
    );
    let next = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    assert!(next > held, "lease identities are never reused");
    assert!(grant(&mut scheduler).is_empty());
    for recovery in &resumed.recoveries {
        scheduler.confirm(recovery, Confirmation::Ready);
    }
    assert_eq!(grant(&mut scheduler), vec![next]);
}

#[test]
fn a_restart_runs_an_unfinished_recovery_again_under_a_new_generation() {
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    let before = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    scheduler.save(&fs, path).unwrap();

    let (mut scheduler, resumed) = Scheduler::open(&fs, path, stand(), now()).unwrap();
    assert!(resumed.abandoned.is_empty());
    let after = resumed
        .recoveries
        .iter()
        .find(|recovery| recovery.resource == A)
        .unwrap()
        .clone();
    assert_eq!(after.resource, A);
    assert!(after.generation > before.generation);
    assert!(!scheduler.confirm(&before, Confirmation::Ready));
    assert!(scheduler.confirm(&after, Confirmation::Ready));
}

#[test]
fn a_state_of_another_schema_is_refused() {
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    fs.put(path, br#"{"schema": 1}"#).unwrap();
    let error = Scheduler::open(&fs, path, stand(), now()).unwrap_err();
    assert!(error.to_string().contains("schema 1"), "{error}");
}

#[test]
fn a_state_that_cannot_be_read_or_saved_is_an_error_never_a_new_one() {
    use oer_host_os_files::{Errno, Fault, Operation};
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    let (scheduler, _) = Scheduler::open(&fs, path, stand(), now()).unwrap();
    scheduler.save(&fs, path).unwrap();
    // A state that cannot be read is never taken for a new one.
    fs.fail(Operation::Read, Fault::Refuse(Errno::ACCESS));
    let error = Scheduler::open(&fs, path, stand(), now()).unwrap_err();
    let error = error.downcast_ref::<std::io::Error>().unwrap();
    assert_eq!(error.raw_os_error(), Some(Errno::ACCESS.raw_os_error()));
    fs.heal();
    // A save that cannot open the file is an error.
    let (mut changed, _) = Scheduler::open(&fs, path, stand(), now()).unwrap();
    changed.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    fs.fail(Operation::Create, Fault::Refuse(Errno::ACCESS));
    let error = changed.save(&fs, path).unwrap_err().to_string();
    assert!(
        error.starts_with("write /arbiter/state.json: Permission denied"),
        "{error}"
    );
    fs.heal();
    // A save cut short, or cut before its first byte, leaves a part that
    // the next start refuses, never reads as a new state.
    for written in [0, 9] {
        fs.fail(
            Operation::Write,
            Fault::Short {
                written,
                error: Errno::NOSPC,
            },
        );
        assert!(changed.save(&fs, path).is_err());
        fs.heal();
        assert_eq!(fs.read(path).unwrap().len(), written);
        let refused = Scheduler::open(&fs, path, stand(), now())
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with("/arbiter/state.json does not parse")
                && refused.ends_with(
                    "remove it and the service starts with no holders, balances, maintenance \
                     or readiness"
                ),
            "{refused}"
        );
    }
    // The next save writes it whole.
    changed.save(&fs, path).unwrap();
    assert_eq!(
        fs.read(path).unwrap(),
        serde_json::to_vec_pretty(&changed.state).unwrap()
    );
    assert!(Scheduler::open(&fs, path, stand(), now()).is_ok());
}

#[test]
fn a_board_under_maintenance_waits_for_every_other_owner() {
    let mut scheduler = ready();
    scheduler.set_maintenance(oer_lab_records::maintenance::Maintenance {
        mac: A[6..].to_owned(),
        owner: "ann".to_owned(),
        reason: "rework".to_owned(),
        since: SystemTime::UNIX_EPOCH,
        unknown: Default::default(),
    });
    let other = scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    let maintainer = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![maintainer]);
    let a = scheduler
        .end(maintainer, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    scheduler.confirm(&a, Confirmation::Ready);
    assert!(grant(&mut scheduler).is_empty());
    assert!(scheduler.clear_maintenance(&A[6..]));
    assert_eq!(grant(&mut scheduler), vec![other]);
}

#[test]
fn a_merged_owner_keeps_one_balance() {
    let mut scheduler = ready();
    let held = scheduler.enqueue(queued("old", vec![Claim::board(&A[6..])]), now().wall);
    grant(&mut scheduler);
    scheduler.end(held, LeaseOutcome::Released, after(seconds(60)));
    scheduler.merge_owner("old", "new");
    assert!(!scheduler.forget_owner("old"));
    assert!(scheduler.forget_owner("new"));
}

#[test]
fn a_restart_confirms_ready_resources_again_and_leaves_unavailable_ones() {
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    let mut scheduler = ready();
    let b = scheduler.release(B);
    assert!(b.is_none());
    let first = scheduler.enqueue(queued("ann", vec![Claim::board(&B[6..])]), now().wall);
    grant(&mut scheduler);
    let b = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    scheduler.confirm(
        &b,
        Confirmation::Unavailable {
            reason: "silent".to_owned(),
            emission: Emission::Unknown,
        },
    );
    scheduler.save(&fs, path).unwrap();
    let (scheduler, resumed) = Scheduler::open(&fs, path, stand(), now()).unwrap();
    let resources = resumed
        .recoveries
        .iter()
        .map(|recovery| recovery.resource.as_str())
        .collect::<Vec<_>>();
    assert!(resources.contains(&A), "a ready board is parked again");
    assert!(
        !resources.contains(&B),
        "an unavailable board waits for a person"
    );
    assert!(matches!(
        scheduler.readiness(B),
        Some(Readiness::Unavailable { .. })
    ));
}

/// Two trees share the state, and one of them knows no phone: it neither recovers the phone nor
/// keeps a word of it, and the other one meets it anew.
#[test]
fn a_service_that_knows_no_phone_leaves_no_word_of_it() {
    let with_a_phone = || [stand(), vec![PHONE.to_owned()]].concat();
    let (scheduler, _) = Scheduler::resume(State::default(), with_a_phone(), now());
    let (without, resumed) = Scheduler::resume(scheduler.state, stand(), now());
    let of_the_phone = |resumed: &Resumed| {
        let mut recoveries = resumed.recoveries.iter();
        recoveries.any(|recovery| recovery.resource == PHONE)
    };
    assert!(!of_the_phone(&resumed));
    assert_eq!(without.readiness(PHONE), None);
    assert!(!resumed.recoveries.is_empty(), "the others are recovered");
    let (_, resumed) = Scheduler::resume(without.state, with_a_phone(), now());
    assert!(of_the_phone(&resumed));
}

/// An older tree left it unavailable, for it had no driver, or its owner took it along: a new start
/// asks it again, and until a person looks at the stand nobody waits for the air.
#[test]
fn an_unavailable_phone_or_observer_is_asked_again_at_a_start() {
    for resource in [PHONE, OBSERVER] {
        asked_again(resource);
    }
}

fn asked_again(resource: &str) {
    let stand = || [stand(), vec![resource.to_owned()]].concat();
    let (mut scheduler, resumed) = Scheduler::resume(State::default(), stand(), now());
    for recovery in &resumed.recoveries {
        let confirmation = if recovery.resource == resource {
            Confirmation::Unavailable {
                reason: "nobody answers".to_owned(),
                emission: Emission::Unknown,
            }
        } else {
            Confirmation::Ready
        };
        scheduler.confirm(recovery, confirmation);
    }
    let on_the_air = || queued("ann", vec![Claim::board(&A[6..]), Claim::shared(AIR)]);
    scheduler.enqueue(on_the_air(), now().wall);
    assert!(grant(&mut scheduler).is_empty(), "the air is closed");
    let (mut scheduler, resumed) = Scheduler::resume(scheduler.state, stand(), now());
    for recovery in &resumed.recoveries {
        scheduler.confirm(recovery, Confirmation::Ready);
    }
    let asks = scheduler.enqueue(on_the_air(), now().wall);
    assert_eq!(grant(&mut scheduler), vec![asks]);
}

#[test]
fn a_router_of_unknown_emission_closes_the_air_but_not_work_without_it() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("ann", vec![Claim::exclusive(ROUTER)]), now().wall);
    grant(&mut scheduler);
    let router = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    assert!(scheduler.confirm(
        &router,
        Confirmation::Unavailable {
            reason: "it does not answer over SSH".to_owned(),
            emission: Emission::Unknown,
        }
    ));
    let radio = scheduler.enqueue(
        queued("bob", vec![Claim::board(&A[6..]), Claim::shared(AIR)]),
        now().wall,
    );
    let wired = scheduler.enqueue(queued("cat", vec![Claim::board(&B[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![wired]);
    let again = scheduler.release(ROUTER).unwrap();
    assert!(scheduler.confirm(&again, Confirmation::Ready));
    assert_eq!(grant(&mut scheduler), vec![radio]);
}

#[test]
fn a_waiting_request_names_the_unavailable_resource_it_waits_for() {
    let mut scheduler = ready();
    let first = scheduler.enqueue(queued("amy", vec![Claim::exclusive(ROUTER)]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![first]);
    let router = scheduler
        .end(first, LeaseOutcome::Released, now())
        .unwrap()
        .recoveries
        .remove(0);
    assert!(scheduler.confirm(
        &router,
        Confirmation::Unavailable {
            reason: "its radio keeps mon0".to_owned(),
            emission: Emission::Unknown,
        }
    ));
    let claims_it = scheduler.enqueue(queued("bob", vec![Claim::exclusive(ROUTER)]), now().wall);
    let on_air = scheduler.enqueue(queued("cat", vec![Claim::shared(AIR)]), now().wall);
    let wired = scheduler.enqueue(queued("dan", vec![Claim::board(&B[6..])]), now().wall);
    let named = vec!["router (its radio keeps mon0)".to_owned()];
    assert_eq!(scheduler.blocked_by(claims_it), named);
    assert_eq!(scheduler.blocked_by(on_air), named);
    assert!(scheduler.blocked_by(wired).is_empty());
    assert!(scheduler.blocked_by(999).is_empty());
}

/// Ann holds board A from the start on.
fn held_by_ann() -> (Scheduler, u64) {
    let mut scheduler = ready();
    let lease = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    assert_eq!(grant(&mut scheduler), vec![lease]);
    (scheduler, lease)
}

#[test]
fn a_lease_is_charged_the_time_it_held_and_no_second_around_it() {
    let mut scheduler = ready();
    let lease = scheduler.enqueue(queued("ann", vec![Claim::board(&A[6..])]), now().wall);
    let from = after(Duration::from_millis(1_999));
    assert_eq!(scheduler.grant(from, &mut || "token".to_owned()).len(), 1);
    // Settled between, at parts of a millisecond: none is lost, none is added.
    for micros in [1_999_400, 1_999_900, 2_000_700] {
        scheduler.settle(after(Duration::from_micros(micros)));
    }
    let ended = scheduler
        .end(
            lease,
            LeaseOutcome::Released,
            after(Duration::from_millis(2_002)),
        )
        .unwrap();
    assert_eq!(ended.record.charged, Duration::from_millis(3));
    assert_eq!(ended.record.held(), Duration::from_millis(3));
}

#[test]
fn a_step_of_the_wall_clock_ends_no_lease_and_charges_nobody() {
    let (slice, limit) = (seconds(600), seconds(3600));
    for step in [seconds(7200), Duration::ZERO] {
        let (mut scheduler, lease) = held_by_ann();
        scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
        // A minute later the wall clock names two hours later, or the epoch.
        let mut stepped = after(seconds(60));
        stepped.wall = SystemTime::UNIX_EPOCH + step;
        assert!(scheduler.due(stepped, slice, limit).is_empty());
        let ended = scheduler
            .end(lease, LeaseOutcome::Released, stepped)
            .unwrap();
        assert_eq!(ended.record.charged, seconds(60));
        assert_eq!(ended.record.balance_after.to_string(), "-1m");
    }
}

#[test]
fn a_lease_yields_after_its_slice_and_ends_at_its_limit() {
    let (slice, limit) = (seconds(600), seconds(3600));
    let (mut scheduler, lease) = held_by_ann();
    scheduler.enqueue(queued("bob", vec![Claim::board(&A[6..])]), now().wall);
    let early = |time: Duration| after(time - Duration::from_millis(1));
    assert!(scheduler.due(early(slice), slice, limit).is_empty());
    let [(yielding, Due::Yield { waiter, balance })] =
        &scheduler.due(after(slice), slice, limit)[..]
    else {
        panic!("the lease does not yield");
    };
    assert_eq!((*yielding, waiter.as_str()), (lease, "bob"));
    assert_eq!(balance.to_string(), "+10m");
    let before = scheduler.due(early(limit), slice, limit);
    assert!(matches!(before[..], [(_, Due::Yield { .. })]));
    assert_eq!(
        scheduler.due(after(limit), slice, limit),
        [(lease, Due::HardLimit)]
    );
}

#[test]
fn a_preempted_lease_is_charged_up_to_its_preemption() {
    let (mut scheduler, lease) = held_by_ann();
    scheduler
        .preempt(lease, "bob", "urgent", after(seconds(5)))
        .unwrap();
    let ended = scheduler
        .end(lease, LeaseOutcome::Released, after(seconds(9)))
        .unwrap();
    assert_eq!(ended.record.charged, seconds(5));
    assert_eq!(ended.record.held(), seconds(9));
}

#[test]
fn a_lease_that_a_restart_ends_is_charged_what_it_held_and_the_wall_clock_s_gap() {
    let fs = oer_host_os_files::Memory::new();
    let path = std::path::Path::new("/arbiter/state.json");
    fs.create_dir(std::path::Path::new("/arbiter")).unwrap();
    let (mut scheduler, _) = held_by_ann();
    scheduler.settle(after(Duration::from_millis(4_250)));
    scheduler.save(&fs, path).unwrap();
    // The next service's own clock starts anew.
    let restart = Now {
        run: Instant::EPOCH,
        wall: after(seconds(6)).wall,
    };
    let (_, resumed) = Scheduler::open(&fs, path, stand(), restart).unwrap();
    assert_eq!(resumed.abandoned[0].charged, seconds(6));
}

/// Whoever waits is told who has what it asked for and for which command: the holder with its time, who is served
/// before it, and the laboratory itself, which has a board between two leases.
#[test]
fn a_waiting_request_is_told_who_has_its_board_and_for_what() {
    let mut scheduler = ready();
    let claims = || vec![Claim::board(&A[6..])];
    let name = |resource: &str| format!("<{resource}>");
    let told = |scheduler: &Scheduler, id| {
        let waiting = scheduler.waits_for(id, &name).unwrap_or_default();
        waiting.told(Duration::ZERO, Duration::ZERO)
    };
    let ann = scheduler.enqueue(queued("ann", claims()), now().wall);
    assert_eq!(grant(&mut scheduler), [ann]);
    let bob = scheduler.enqueue(queued("bob", claims()), now().wall);
    let eve = scheduler.enqueue(queued("eve", claims()), now().wall);
    let other = scheduler.enqueue(queued("other", vec![Claim::board(&B[6..])]), now().wall);
    scheduler.settle(after(seconds(5)));
    let held = format!("ann uses <{A}> for `work of ann`, 5s of about 1m");
    assert_eq!(told(&scheduler, bob), format!("waiting 0s: {held}"));
    assert_eq!(
        told(&scheduler, eve),
        format!("waiting 0s, 1 before you: {held}; bob is served first, for `work of bob`")
    );
    assert_eq!(told(&scheduler, other), "waiting 0s: ");
    assert!(scheduler.waits_for(ann, &name).is_none());
    let ended = scheduler.end(ann, LeaseOutcome::Released, after(seconds(6)));
    assert_eq!(ended.unwrap().recoveries.len(), 1);
    assert_eq!(
        told(&scheduler, bob),
        format!("waiting 0s: the laboratory brings <{A}> back after its last use")
    );
}

fn any_board(owner: &str, claims: Vec<Claim>) -> Queued {
    Queued {
        one_of: vec![Claim::board(&A[6..]), Claim::board(&B[6..])],
        ..queued(owner, claims)
    }
}

/// The boards that lease `id` holds, as everybody else sees them.
fn held(scheduler: &Scheduler, id: u64) -> Vec<String> {
    let (_, _, claims) = scheduler.holder(id).expect("it is held");
    claims.iter().map(|claim| claim.resource.clone()).collect()
}

/// The board is chosen as the lease is granted, in the queue's order: a request that looked before would lose it.
#[test]
fn of_a_choice_the_first_board_that_comes_free_is_granted_in_the_order_of_the_queue() {
    let mut scheduler = ready();
    let of = |board: &str| vec![Claim::board(&board[6..])];
    let ann = scheduler.enqueue(queued("ann", of(A)), now().wall);
    let first = scheduler.enqueue(any_board("bob", Vec::new()), now().wall);
    // Not the whole stand, which a request without a claim is otherwise.
    assert_eq!(grant(&mut scheduler), [ann, first]);
    assert_eq!(held(&scheduler, first), [B]);
    let second = scheduler.enqueue(any_board("eve", Vec::new()), now().wall);
    let named = scheduler.enqueue(queued("late", of(A)), now().wall);
    assert!(grant(&mut scheduler).is_empty());
    let waiting = scheduler.waits_for(second, &str::to_owned).unwrap();
    assert_eq!(waiting.waits.len(), 2, "each holder: {waiting:?}");
    let ended = scheduler.end(ann, LeaseOutcome::Released, now()).unwrap();
    // The board comes back to its end state first.
    assert!(grant(&mut scheduler).is_empty());
    assert!(scheduler.confirm(&ended.recoveries[0], Confirmation::Ready));
    assert_eq!(grant(&mut scheduler), [second]);
    assert_eq!(held(&scheduler, second), [A]);
    assert!(scheduler.waits_for(named, &str::to_owned).is_some());
}

/// One that waits for the air as well leaves the boards to others but for the last, so it never waits without an end.
#[test]
fn a_waiting_choice_keeps_the_last_free_board_and_no_other() {
    let mut scheduler = ready();
    let of = |board: &str| vec![Claim::board(&board[6..])];
    let air = scheduler.enqueue(queued("ann", vec![Claim::exclusive(AIR)]), now().wall);
    assert_eq!(grant(&mut scheduler), [air]);
    let waits = scheduler.enqueue(any_board("bob", vec![Claim::exclusive(AIR)]), now().wall);
    let one = scheduler.enqueue(queued("eve", of(A)), now().wall);
    let last = scheduler.enqueue(queued("late", of(B)), now().wall);
    assert_eq!(grant(&mut scheduler), [one]);
    let ended = scheduler.end(air, LeaseOutcome::Released, now()).unwrap();
    assert!(ended.recoveries.is_empty());
    assert_eq!(grant(&mut scheduler), [waits]);
    assert_eq!(held(&scheduler, waits), [AIR, B]);
    assert!(scheduler.waits_for(last, &str::to_owned).is_some());
}
