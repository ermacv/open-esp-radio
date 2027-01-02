//! Our station of each mode against our access point of each: by which way they meet, if they do, and that
//! both are told the same.

use core::num::NonZeroU16;

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, End};
use oer_protocols_ieee80211_testing_radios::network::Network;
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Pace, Plan, PowerSave, STEADY, Shown, Told, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::security::LinkSecurity;
use oer_protocols_ieee80211_wire::security::rsn::Akm;

static POLICY: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(1).unwrap()));

/// What each side showed of its links.
fn meeting(station: Network, access_point: Network) -> (Shown, Shown) {
    let joins = [Do::Connect, Do::Waits(20_000), Do::Disconnect];
    meeting_by(&joins, station, access_point)
}

/// The same, the station's application being `joins`.
fn meeting_by(joins: &[Do], station: Network, access_point: Network) -> (Shown, Shown) {
    let plan = |script, network, ether: End| Plan {
        by: By::Engine,
        script,
        policy: &POLICY,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        talks: 0,
        power_save: PowerSave::Awake,
    };
    let serves: &[Do] = &[Do::Start, Do::Waits(25_000)];
    let (station, own, _) = ether::meet(
        None,
        async |end| {
            let plan = plan(joins, station, end);
            both::lives_with(&plan, Talks::of(0), Owner::Lives).await
        },
        async |end| {
            let plan = plan(serves, access_point, end);
            own::lives_with(&plan, Talks::of(0), (Owner::Lives, both::GROUP_RENEWAL)).await
        },
    );
    (station, own)
}

#[test]
fn a_station_of_each_mode_meets_an_access_point_of_each() {
    use FrameProtection::{Protected, Unprotected};
    use Network::{Overridden, Wpa2, Wpa2AndWpa3, Wpa3};
    let sae = Some((Akm::Sae, Protected));
    for (station, access_point, by) in [
        (Wpa2, Wpa2, Some((Akm::Psk, Protected))),
        (Wpa2, Wpa2AndWpa3, Some((Akm::PskSha256, Protected))),
        // Its RSN element is that of a network of old.
        (Wpa2, Overridden, Some((Akm::Psk, Unprotected))),
        (Wpa2, Wpa3, None),
        (Wpa2AndWpa3, Wpa2, Some((Akm::Psk, Protected))),
        (Wpa2AndWpa3, Wpa2AndWpa3, sae),
        (Wpa2AndWpa3, Overridden, sae),
        (Wpa2AndWpa3, Wpa3, sae),
        (Wpa3, Wpa2, None),
        (Wpa3, Wpa2AndWpa3, sae),
        (Wpa3, Overridden, sae),
        (Wpa3, Wpa3, sae),
    ] {
        let (joins, serves) = meeting(station, access_point);
        let link = by.map(|(akm, management)| LinkSecurity::Rsn { akm, management });
        let why = format!(
            "{station:?} {access_point:?} {:?} {:?}",
            joins.told, serves.told
        );
        assert_eq!(joins.links, Vec::from_iter(link), "{why}");
        assert_eq!(serves.links, joins.links, "{why}");
    }
}

/// An access point of ours says it, a station of ours hears it, and its application is told behind the link.
#[test]
fn the_end_of_the_transition_goes_from_one_application_to_the_other() {
    for (network, told) in [
        (
            Network::TransitionOver,
            &[Told::Linked, Told::TransitionOver, Told::Disconnected][..],
        ),
        (Network::Wpa2AndWpa3, &[Told::Linked, Told::Disconnected]),
    ] {
        let (joins, _) = meeting(Network::Wpa2AndWpa3, network);
        assert_eq!(joins.told, told);
    }
}

/// What was told of a network's transition stands for a Connect to the same one, and the link behind that says nothing of it
/// again. With one to another network the application is told that nothing is said of that.
#[test]
fn what_was_told_of_a_transition_is_of_its_network() {
    let joins = [
        Do::Connect,
        Do::Waits(5_000),
        Do::Disconnect,
        Do::Connect,
        Do::Waits(5_000),
        Do::Disconnect,
        Do::Names(false),
        Do::Connect,
        Do::Waits(5_000),
    ];
    let (joins, _) = meeting_by(&joins, Network::Wpa2AndWpa3, Network::TransitionOver);
    let [went @ .., Told::GivenUp(_)] = &joins.told[..] else {
        panic!("{:?}", joins.told);
    };
    assert_eq!(
        went,
        [
            Told::Linked,
            Told::TransitionOver,
            Told::Disconnected,
            Told::Linked,
            Told::Disconnected,
            Told::TransitionUnsaid,
        ]
    );
}
