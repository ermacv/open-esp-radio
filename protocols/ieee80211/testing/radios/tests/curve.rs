//! The curve engine's owner is let go under an operation: neither the station's machine nor the access
//! point's waits for it for good.

use core::num::NonZeroU16;

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_controller::station::StationFailure;
use oer_protocols_ieee80211_core_roles_sta::join::sae::StaSaeFailure;
use oer_protocols_ieee80211_core_roles_sta::machine::StaDisconnectReason;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::StoppedEngine;
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, End};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Own, Pace, Plan, PowerSave, STEADY, Shown, Told, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use oer_protocols_ieee80211_wire::status::StatusCode;

static POLICY: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(4).unwrap()));
/// Of a test in which no attempt may fail.
static ONCE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::MIN));
const JOINS: &[Do] = &[Do::Connect, Do::Waits(20_000), Do::Disconnect];
const SERVES: &[Do] = &[Do::Start, Do::Waits(25_000)];

/// A station of ours and an access point of ours over one air, by WPA3, and what becomes of the owners
/// of their curve engines.
fn meeting(station: Owner, access_point: Owner) -> (Shown, Shown) {
    playing(&POLICY, (JOINS, station), (SERVES, access_point))
}

/// The same, each by its script, the attempts by `policy`.
fn playing(
    policy: &'static RetryPolicy,
    (joins, station): (&[Do], Owner),
    (serves, access_point): (&[Do], Owner),
) -> (Shown, Shown) {
    fn plan<'p>(script: &'p [Do], policy: &'static RetryPolicy, ether: End) -> Plan<'p> {
        Plan {
            by: By::Engine,
            script,
            policy,
            radio: &STEADY,
            cuts: &[],
            pace: Pace::Whole,
            network: Network::Wpa3,
            spacing: Duration::ZERO,
            late: Duration::ZERO,
            ether: Some(ether),
            silence: FOREVER,
            talks: 0,
            power_save: PowerSave::Awake,
        }
    }
    let (station, own, _) = ether::meet(
        None,
        async |end| both::lives_with(&plan(joins, policy, end), Talks::of(0), station).await,
        async |end| {
            own::lives_with(
                &plan(serves, policy, end),
                Talks::of(0),
                (access_point, both::GROUP_RENEWAL),
            )
            .await
        },
    );
    (station, own)
}
/// The operations of one exchange, on either side.
const OPERATIONS: usize = 6;

/// An owner that is let go with any operation of the exchange costs one attempt: the asker hears it as
/// the engine's stop, and the station is linked by the next one, whose operations the owner's new run
/// answers. No timer of the exchange ends in between: the wait for a Commit alone is four seconds.
#[test]
fn an_owner_let_go_with_an_operation_costs_one_attempt() {
    let (undisturbed, _) = meeting(Owner::Lives, Owner::Lives);
    for which in 0..OPERATIONS {
        let let_go = Owner::LetGoWith(which);
        for (station, access_point) in [(let_go, Owner::Lives), (Owner::Lives, let_go)] {
            let (joins, serves) = meeting(station, access_point);
            let why = format!("{station:?} {access_point:?} {joins:?} {serves:?}");
            assert_eq!(joins.told, [Told::Linked, Told::Disconnected], "{why}");
            assert!(undisturbed.at[0].is_shorter_than(joins.at[0]), "{why}");
            assert!(
                joins.at[0].is_shorter_than(Duration::from_millis(500)),
                "{why}"
            );
            let expected = [Own::Serves(NETWORK_ON), Own::Joined(1), Own::Left(1)];
            assert_eq!(serves.told, expected.map(Told::Own), "{why}");
        }
    }
    // There is no seventh.
    let behind = Owner::LetGoWith(OPERATIONS);
    let (joins, _) = meeting(behind, behind);
    assert_eq!(joins.at, undisturbed.at);
}

/// An owner that is gone leaves no exchange to wait either: each attempt ends, and with the last the
/// application is told why.
#[test]
fn an_owner_that_is_gone_is_told_and_not_waited_for() {
    let (joins, serves) = meeting(Owner::GoneFrom(0), Owner::Lives);
    let stopped = StationFailure::Station(StaDisconnectReason::Sae(StaSaeFailure::EngineStopped(
        StoppedEngine::Curve,
    )));
    assert_eq!(joins.told, [Told::GivenUp(stopped), Told::Disconnected]);
    assert_eq!(serves.told, [Told::Own(Own::Serves(NETWORK_ON))]);

    let (joins, serves) = meeting(Owner::Lives, Owner::GoneFrom(0));
    let refused = StationFailure::Station(StaDisconnectReason::Sae(StaSaeFailure::Rejected {
        status_code: StatusCode::UNSPECIFIED_FAILURE,
    }));
    assert_eq!(joins.told, [Told::GivenUp(refused), Told::Disconnected]);
    assert_eq!(serves.told, [Told::Own(Own::Serves(NETWORK_ON))]);
    assert!(
        joins.at[0].is_shorter_than(Duration::from_secs(1)),
        "{joins:?}"
    );
}

/// How long each step of a script lasts but for a wait, whatever comes of it.
const STEP: u32 = 1_500;
/// The operation of [`Owner::AnswersLate`] is in work by then behind the first step.
const IN_WORK: u32 = 300;

/// When each `of` was told.
fn when(shown: &Shown, of: Told) -> Vec<Duration> {
    let told = shown.told.iter().zip(&shown.at);
    told.filter(|(told, _)| **told == of)
        .map(|(_, at)| *at)
        .collect()
}

/// An installation that is stopped with an operation in work ends behind its answer, and behind the end of the
/// engine's owner: it gives the right to ask back, which either brings. The application's Connect ends at once.
#[test]
fn a_stop_with_an_operation_in_work_ends_with_its_answer_or_with_its_owner() {
    let stopped: &[Do] = &[Do::Connect, Do::Waits(IN_WORK), Do::ShutDown, Do::Answers];
    let served: &[Do] = &[Do::Start, Do::Waits(IN_WORK), Do::ShutDown, Do::Answers];
    let behind = Duration::from_millis(STEP + IN_WORK + STEP);
    for which in 0..OPERATIONS {
        for late in [Owner::AnswersLate(which), Owner::GoesLate(which)] {
            let (joins, _) = playing(&ONCE, (stopped, late), (SERVES, Owner::Lives));
            let why = format!("{late:?} {joins:?}");
            assert_eq!(joins.told, [Told::Replaced, Told::Retired], "{why}");
            assert!(joins.at[0].is_shorter_than(behind), "{why}");
            assert!(!joins.at[1].is_shorter_than(behind), "{why}");

            let (_, serves) = playing(&ONCE, (JOINS, Owner::Lives), (served, late));
            let why = format!("{late:?} {serves:?}");
            let [retired] = when(&serves, Told::Retired)[..] else {
                panic!("{why}");
            };
            assert!(!retired.is_shorter_than(behind), "{why}");
        }
    }
    // With nothing in work it does not wait.
    let (joins, _) = playing(
        &ONCE,
        (stopped, Owner::GoesLate(OPERATIONS)),
        (SERVES, Owner::Lives),
    );
    assert!(when(&joins, Told::Retired)[0].is_shorter_than(behind));
}

/// The run is over already as the installation is stopped, and the station's operation is in work yet: the access
/// point beside it, which never ran, ends without a run, and the station's permits are not lost by that.
#[test]
fn a_stop_behind_the_last_run_ends_with_the_answer_too() {
    let script: &[Do] = &[
        Do::Connect,
        Do::Waits(IN_WORK),
        Do::Stops,
        Do::ShutDown,
        Do::Answers,
    ];
    let behind = Duration::from_millis(STEP + IN_WORK + STEP + STEP);
    let (joins, _) = playing(
        &ONCE,
        (script, Owner::AnswersLate(0)),
        (SERVES, Owner::Lives),
    );
    let [.., last] = joins.told[..] else {
        panic!("{joins:?}");
    };
    assert_eq!((joins.told.len(), last), (2, Told::Retired), "{joins:?}");
    assert!(!joins.at[1].is_shorter_than(behind), "{joins:?}");
}

/// A Connect behind a Disconnect that came with an operation in work: it links once the old answer has come,
/// which changes nothing of it, and with an owner that is gone it is told so by its own operation.
#[test]
fn a_connect_behind_a_disconnect_links_whatever_the_old_answer_says() {
    let script: &[Do] = &[
        Do::Connect,
        Do::Waits(IN_WORK),
        Do::Disconnect,
        Do::Connect,
        Do::Answers,
        Do::Waits(20_000),
        Do::Disconnect,
    ];
    let behind = Duration::from_millis(STEP + IN_WORK + STEP + STEP);
    for which in 0..OPERATIONS {
        let late = Owner::AnswersLate(which);
        let (joins, _) = playing(&ONCE, (script, late), (SERVES, Owner::Lives));
        let why = format!("{late:?} {joins:?}");
        let expected = [
            Told::Replaced,
            Told::Disconnected,
            Told::Linked,
            Told::Disconnected,
        ];
        assert_eq!(joins.told, expected, "{why}");
        assert!(joins.at[1].is_shorter_than(behind), "{why}");
        assert!(!joins.at[2].is_shorter_than(behind), "{why}");
        // It has one attempt, which an answer read by the wrong exchange would cost.
        assert!(
            joins.at[2].is_shorter_than(behind.saturating_add(Duration::from_millis(500))),
            "{why}"
        );
    }
}
