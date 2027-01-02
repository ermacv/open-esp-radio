//! Our access point changes its group's key under our station, over one air that has trouble with one of the frames.

use core::num::NonZeroU16;

use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_roles_ap::policy::GroupRenewal;
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, End, Trouble, Went};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Own, Pace, Plan, PowerSave, STEADY, Shown, Told, ms, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};

/// The station leaves while the network goes on.
const JOINS: &[Do] = &[Do::Connect, Do::Waits(14_000), Do::Disconnect];
const SERVES: &[Do] = &[Do::Start, Do::Waits(20_000)];

static ONCE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::MIN));

const RENEWAL: GroupRenewal = GroupRenewal {
    behind_a_leave: NonZeroDuration::constant::<500_000>(),
    every: NonZeroDuration::constant::<3_000_000>(),
};

/// What each showed, and the frames that went.
fn meeting(network: Network, trouble: Option<(usize, Trouble)>) -> (Shown, Shown, Vec<Went>) {
    let plan = |script: &'static [Do], ether: End| Plan {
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
        power_save: PowerSave::Awake,
    };
    ether::meet(
        trouble,
        async |end| both::lives(&plan(JOINS, end), Talks::of(0)).await,
        async |end| {
            own::lives_with(&plan(SERVES, end), Talks::of(0), (Owner::Lives, RENEWAL)).await
        },
    )
}

/// Of the frames that went, the messages of the group's key: nothing else of data goes under the pairwise key here.
fn messages(went: &[Went]) -> Vec<usize> {
    let of_a_key = |went: &Went| went.frame[0] & 0x0c == 0x08 && went.frame[1] & 0x40 != 0;
    let went = went.iter().enumerate();
    went.filter(|(_, went)| of_a_key(went))
        .map(|(which, _)| which)
        .collect()
}

/// The key changes as often as the time says, with a message and its answer each: one begins only behind the end of the last,
/// so our station took each and the engine changed to it. Whichever of these frames the air loses, tells twice or late, the
/// station stays and the next changes come.
#[test]
fn a_frame_in_trouble_keeps_no_group_from_its_next_key() {
    for network in [Network::Wpa2, Network::Wpa3] {
        let (_, _, went) = meeting(network, None);
        let undisturbed = messages(&went);
        let changes = undisturbed.len() / 2;
        assert!(changes >= 4, "{network:?} {changes}");
        assert_eq!(undisturbed.len() % 2, 0, "each is answered");
        let none = [None];
        // Of two changes: each identifier once.
        let troubles = undisturbed.iter().take(4).flat_map(|which| {
            [Trouble::Lost, Trouble::Twice, Trouble::Late(ms(30))]
                .map(|trouble| Some((*which, trouble)))
        });
        for trouble in none.into_iter().chain(troubles) {
            let (station, own, went) = meeting(network, trouble);
            let why = format!("{network:?} {trouble:?} {station:?} {own:?}");
            assert_eq!(station.told, [Told::Linked, Told::Disconnected], "{why}");
            let expected = [Own::Serves(NETWORK_ON), Own::Joined(1), Own::Left(1)];
            assert_eq!(own.told, expected.map(Told::Own), "{why}");
            assert!(messages(&went).len() / 2 >= changes - 1, "{why}");
        }
    }
}
