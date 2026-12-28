//! The curve engine's owner is let go under an operation: neither the station's machine nor the access
//! point's waits for it for good.

use core::num::NonZeroU16;

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_controller::station::StationFailure;
use oer_protocols_ieee80211_core_roles_sta::join::sae::StaSaeFailure;
use oer_protocols_ieee80211_core_roles_sta::machine::StaDisconnectReason;
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, End};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Own, Pace, Plan, STEADY, Shown, Told, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use oer_protocols_ieee80211_wire::status::StatusCode;

static POLICY: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(4).unwrap()));
const JOINS: &[Do] = &[Do::Connect, Do::Waits(20_000), Do::Disconnect];
const SERVES: &[Do] = &[Do::Start, Do::Waits(25_000)];

/// A station of ours and an access point of ours over one air, by WPA3, and what becomes of the owners
/// of their curve engines.
fn meeting(station: Owner, access_point: Owner) -> (Shown, Shown) {
    let plan = |script, ether: End| Plan {
        by: By::Engine,
        script,
        policy: &POLICY,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Wpa3,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        talks: 0,
    };
    let (station, own, _) = ether::meet(
        None,
        async |end| both::lives_with(&plan(JOINS, end), Talks::of(0), station).await,
        async |end| own::lives_with(&plan(SERVES, end), Talks::of(0), access_point).await,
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
    let stopped = StationFailure::Station(StaDisconnectReason::Sae(StaSaeFailure::EngineStopped));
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
