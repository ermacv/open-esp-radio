//! Our station sleeps between the beacons of our access point, over one air that loses, repeats or delays one frame after
//! the other, and beacons. A radio that sleeps hears nothing.

use core::num::NonZeroU16;

use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_roles_ap::policy::GroupRenewal;
use oer_protocols_ieee80211_core_roles_sta::request::{SleepTimes, Sleeps, Wakes};
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, End, Trouble, Troubles, Went};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Own, Pace, Plan, PowerSave, STEADY, Shown, Told, ms, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};

const JOINS: &[Do] = &[Do::Connect, Do::Waits(4_000), Do::Disconnect];
const SERVES: &[Do] = &[Do::Start, Do::Waits(6_000)];

static ONCE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::MIN));

const RENEWAL: GroupRenewal = GroupRenewal {
    behind_a_leave: NonZeroDuration::constant::<500_000>(),
    every: NonZeroDuration::constant::<1_000_000>(),
};

const SLEEPY: PowerSave = PowerSave::Sleeps(Sleeps {
    wakes: Wakes::EachDtim,
    ahead: Duration::from_micros(4_500),
    times: SleepTimes::DEFAULT,
});

/// How many bursts of data either side has for the other, 330 ms apart: far more than the station is awake for.
#[derive(Clone, Copy, Default)]
struct Data {
    of_the_station: u8,
    of_the_network: u8,
}

const APART: Duration = Duration::from_millis(330);
const NO_DATA: Data = Data {
    of_the_station: 0,
    of_the_network: 0,
};

/// What each showed, and the frames that went.
fn meeting(
    network: Network,
    (script, data): (&'static [Do], Data),
    troubles: impl Into<Troubles>,
) -> (Shown, Shown, Vec<Went>) {
    let plan = |script: &'static [Do], power_save: PowerSave, ether: End| Plan {
        by: By::Engine,
        script,
        policy: &ONCE,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        talks: 0,
        power_save,
    };
    ether::meet(
        troubles,
        async |end| {
            let talks = Talks::each(data.of_the_station, APART);
            both::lives(&plan(script, SLEEPY, end), talks).await
        },
        async |end| {
            // Its client sleeps.
            let serves = plan(SERVES, SLEEPY, end);
            let talks = Talks::each(data.of_the_network, APART);
            own::lives_with(&serves, talks, (Owner::Lives, RENEWAL)).await
        },
    )
}

/// The station's Nulls: whether each says that it sleeps.
fn words(went: &[Went]) -> Vec<bool> {
    let nulls = went.iter().filter(|went| went.from == 0);
    nulls
        .filter(|went| matches!(went.frame[0], 0x48 | 0xc8))
        .map(|went| went.frame[1] & 0x10 != 0)
        .collect()
}

/// The messages of the group's key and their answers.
fn messages(went: &[Went]) -> usize {
    let of_a_key = |went: &&Went| went.frame[0] & 0x0c == 0x08 && went.frame[1] & 0x40 != 0;
    went.iter().filter(of_a_key).count()
}

fn whole(station: &Shown, own: &Shown, why: &str) {
    assert_eq!(station.told, [Told::Linked, Told::Disconnected], "{why}");
    let expected = [Own::Serves(NETWORK_ON), Own::Joined(1), Own::Left(1)];
    assert_eq!(own.told, expected.map(Told::Own), "{why}");
}

/// The station sleeps for nearly each beacon, and is told of what waits for it: each change of the group's key reaches it in
/// its sleep. It says that it is home for those alone. Whichever frame the air loses, tells twice or late, the link stands,
/// the keys go on changing and the station goes on sleeping.
#[test]
fn a_station_sleeps_through_any_frame_s_trouble() {
    for network in [Network::Open, Network::Wpa2] {
        let (station, own, went) = meeting(network, (JOINS, NO_DATA), None);
        let undisturbed = format!("{network:?} {station:?} {own:?}");
        whole(&station, &own, &undisturbed);
        let slept = station.seen.slept;
        assert!(slept >= 25, "{undisturbed}");
        let changes = messages(&went);
        let homes = words(&went).iter().filter(|away| !**away).count();
        assert!(homes <= changes / 2, "{homes} of {changes}: {undisturbed}");
        // What the join needs is another test's.
        let joined = went.iter().enumerate();
        let joined = joined.filter(|(_, went)| went.at.as_micros() > 1_000_000);
        for (which, frame) in joined {
            // A farewell that nobody heard leaves the client in the network.
            if frame.frame[0] == 0xc0 {
                continue;
            }
            for trouble in [Trouble::Lost, Trouble::Twice, Trouble::Late(ms(30))] {
                let (station, own, heard) =
                    meeting(network, (JOINS, NO_DATA), Some((which, trouble)));
                let why = format!("{which} {trouble:?} {frame:x?} {station:?} {own:?}");
                whole(&station, &own, &why);
                assert!(station.seen.slept >= slept - 5, "{why}");
                // The word that it sleeps was acknowledged and not read: the access point takes the station for awake and
                // keeps nothing for it, until its next word. No station knows that.
                let unread = trouble == Trouble::Lost
                    && matches!(frame.frame[..2], [0x48 | 0xc8, fields] if fields & 0x10 != 0);
                assert!(unread || messages(&heard) + 2 >= changes, "{why}");
            }
        }
    }
}

/// Beacons that are lost, one alone, two in a row, and many: the station is awake behind the first until one is read.
#[test]
fn a_station_that_misses_beacons_is_awake_until_one_is_read() {
    const LOST: [&[usize]; 3] = [&[20], &[20, 21], &[12, 13, 14, 15, 16, 17, 18, 19, 20, 21]];
    for beacons in LOST {
        let troubles = Troubles {
            frame: None,
            beacons,
        };
        let (station, own, went) = meeting(Network::Wpa2, (JOINS, NO_DATA), troubles);
        let why = format!("{beacons:?} {station:?} {own:?}");
        whole(&station, &own, &why);
        assert!(station.seen.slept >= 15, "{why}");
        assert!(words(&went).contains(&false), "{why}");
    }
}

/// Data for a sleeping station waits at its access point for the next beacon and its word that it is home; its own ends the
/// sleep at once. Each frame goes once, and between two bursts it sleeps.
#[test]
fn data_of_either_side_ends_the_sleep() {
    for (of_the_station, of_the_network) in [(8, 0), (0, 8), (8, 8)] {
        let data = Data {
            of_the_station,
            of_the_network,
        };
        let (station, own, went) = meeting(Network::Open, (JOINS, data), None);
        let why = format!("{of_the_station} {of_the_network} {station:?} {own:?}");
        whole(&station, &own, &why);
        assert!(station.seen.slept >= 16, "{why}");
        for (from, bursts) in [(0, of_the_station), (1, of_the_network)] {
            let of_it = went.iter().filter(|went| went.from == from);
            let msdus = of_it
                .filter(|went| matches!(went.frame[0], 0x08 | 0x88))
                .count();
            assert_eq!(msdus, usize::from(bursts) * 4, "{from} {why}");
        }
        // Nothing of the network's goes to it while it believes it asleep, and of the station's nothing but its words.
        let mut asleep = false;
        for went in went.iter().filter(|went| went.frame[0] & 0x0c == 0x08) {
            match (went.from, went.frame[0]) {
                (0, 0x48 | 0xc8) => asleep = went.frame[1] & 0x10 != 0,
                _ => assert!(!asleep, "{went:x?} {why}"),
            }
        }
    }
}

/// A scan and a farewell of the station's own end the sleep.
#[test]
fn what_either_side_has_to_say_ends_the_sleep() {
    const SCANS: &[Do] = &[
        Do::Connect,
        Do::Waits(1_500),
        Do::Scan,
        Do::Waits(1_500),
        Do::Disconnect,
    ];
    for network in [Network::Open, Network::Wpa2] {
        let (station, own, _) = meeting(network, (SCANS, NO_DATA), None);
        let why = format!("{network:?} {station:?} {own:?}");
        let expected = [
            Told::Linked,
            Told::Scanned { whole: true },
            Told::Disconnected,
        ];
        assert_eq!(station.told, expected, "{why}");
        assert!(station.seen.slept >= 15, "{why}");
    }
}

/// While a network of ours runs beside the station its radio does not sleep, and it says nothing of it: no Null goes for
/// nothing. Once that network is stopped the station sleeps again.
#[test]
fn beside_a_network_of_ours_the_station_says_nothing_of_a_sleep() {
    const BESIDE: &[Do] = &[
        Do::Connect,
        Do::Waits(1_500),
        Do::Start,
        Do::Waits(2_000),
        Do::Stop,
        Do::Waits(1_500),
        Do::Disconnect,
    ];
    let (station, own, went) = meeting(Network::Open, (BESIDE, NO_DATA), None);
    let why = format!("{station:?} {own:?}");
    let at = |told: fn(&Told) -> bool| {
        let which = station.told.iter().position(told).expect(&why);
        station.at[which].as_micros()
    };
    let serves = at(|told| matches!(told, Told::Own(Own::Serves(_))));
    let stopped = at(|told| matches!(told, Told::Own(Own::Stopped)));
    assert!(stopped - serves > 1_900_000, "{why}");
    let nulls = |from: u64, until: u64| {
        let went = went.iter().filter(|went| went.from == 0);
        went.filter(|went| matches!(went.frame[0], 0x48 | 0xc8))
            .filter(|went| (from..until).contains(&went.at.as_micros()))
            .count()
    };
    // It came in the middle of a sleep, whose end is the word that the station is home.
    assert!(nulls(serves, serves + 10_000) <= 1, "{why}");
    assert_eq!(nulls(serves + 10_000, stopped), 0, "{why}");
    assert!(nulls(0, serves) >= 1, "it slept before: {why}");
    assert!(nulls(stopped, u64::MAX) >= 1, "it sleeps again: {why}");
    assert!(station.seen.slept >= 20, "{why}");
}
