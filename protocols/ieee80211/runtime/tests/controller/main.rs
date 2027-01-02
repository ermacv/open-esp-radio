//! The radio's controller over the real lanes, with a level at their other end that takes one command,
//! or stops by itself, between any two reads of a turn.
//!
//! The radio is `oer-protocols-ieee80211-testing-radios`. The level is one of two (`Radio`): the test's own (`scripted`), which does one thing at a time, or the data
//! engine with the installation's machine over the model of a port (`engine`), a pass at a time. The network is
//! the test's: an access point on one channel, open or with WPA2. What is real in both is the order in which a
//! turn reads, the lanes and all that the controller is made of.

use core::num::{NonZeroU8, NonZeroU16};

use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointFailure, AccessPointRefusal,
};
use oer_protocols_ieee80211_core_controller::failing::{RadioFailure, RadioPolicy};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy, RetryPolicyValues};
use oer_protocols_ieee80211_core_controller::station::{StationFailure, StationRefusal};
use oer_protocols_ieee80211_core_roles_sta::machine::StaDisconnectReason;

use oer_protocols_ieee80211_testing_radios::both::{self, OWN_ON};
use oer_protocols_ieee80211_testing_radios::engine::Talks;
use oer_protocols_ieee80211_testing_radios::ether::{self, Trouble};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network, REPEATS};
use oer_protocols_ieee80211_testing_radios::own;
use oer_protocols_ieee80211_testing_radios::rules::Seen;
use oer_protocols_ieee80211_testing_radios::stand::{
    Act, BEHIND_A_LINK, By, Do, FOREVER, Own, Pace, Plan, PowerSave, STEADY, Shown, Told, failing,
    ms, retry, shows,
};

static ENDLESS: RetryPolicy = retry(Attempts::Endless);
/// More than the failures that a search makes: each spends one attempt.
static ENOUGH: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(4).unwrap()));
static ONCE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::MIN));
static TWICE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(2).unwrap()));
/// The same with a pause in which a test may do something.
static SLOWLY: RetryPolicy = match RetryPolicy::new(RetryPolicyValues {
    attempts: Attempts::AtMost(NonZeroU16::new(2).unwrap()),
    first: NonZeroDuration::constant::<10_000_000>(),
    longest: Duration::from_secs(10),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};
/// What `script` shows by `policy`, the level doing all of its work behind each turn: over both levels the
/// same.
fn runs(policy: &'static RetryPolicy, script: &[Do]) -> Shown {
    runs_on(&STEADY, policy, script)
}

/// The same of a radio that is tried again by `radio`.
fn runs_on(radio: &'static RadioPolicy, policy: &'static RetryPolicy, script: &[Do]) -> Shown {
    let shows = |by| {
        shows(&Plan {
            by,
            script,
            policy,
            radio,
            cuts: &[],
            pace: Pace::Whole,
            network: Network::Open,
            spacing: Duration::ZERO,
            late: Duration::ZERO,
            ether: None,
            silence: FOREVER,
            talks: 0,
            power_save: PowerSave::Awake,
        })
    };
    let is = |shown: &Shown| {
        (
            shown.linked,
            shown.on,
            shown.runs.clone(),
            shown.told.clone(),
        )
    };
    let [scripted, engine] = [By::Script, By::Engine].map(shows);
    assert_eq!(is(&scripted), is(&engine), "{script:?}");
    engine
}

/// The first attempt that comes to a link ends the Connect, and a shutdown ends everything: the link,
/// the run and the installation, each once.
#[test]
fn a_connect_ends_with_its_link_and_a_shutdown_with_the_installation() {
    let shown = runs(&TWICE, &[Do::Connect]);
    assert_eq!(shown.told, [Told::Linked]);
    assert!(shown.linked && shown.on);
    let shown = runs(&TWICE, &[Do::Connect, Do::ShutDown]);
    assert_eq!(shown.told, [Told::Linked, Told::Retired]);
    assert!(!shown.linked && !shown.on);
    // One that never ran is released too, and takes no command any more.
    let shown = runs(&TWICE, &[Do::ShutDown, Do::Connect]);
    let refused = Told::Refused(StationRefusal::ShutsDown);
    assert_eq!(shown.told, [Told::Retired, refused]);
}

/// A network that is not there is given up behind the policy's attempts, with the last one's cause, and
/// the radio stops then: nobody needs it.
#[test]
fn a_connect_is_given_up_behind_the_policys_attempts() {
    let shown = runs(&TWICE, &[Do::Network(false), Do::Connect]);
    let [Told::GivenUp(StationFailure::Station(StaDisconnectReason::NotFound { .. }))] =
        shown.told[..]
    else {
        panic!("{:?}", shown.told);
    };
    assert!(!shown.on);
    // The next one has every attempt again.
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Network(true),
        Do::Connect,
    ];
    assert_eq!(runs(&TWICE, &script).told[1..], [Told::Linked]);
}

/// Without a last attempt a station finds its network again however long that was gone.
#[test]
fn an_endless_policy_comes_back_to_a_network_that_was_long_gone() {
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Waits(20_000),
        Do::Network(true),
        Do::Waits(1_000),
    ];
    let shown = runs(&ENDLESS, &script);
    assert_eq!(shown.told, [Told::Linked]);
}

/// A link that its access point ended comes back by the policy, behind that link's own pause, with no
/// command of the application's; one that is not found again is down behind the attempts.
#[test]
fn a_lost_link_comes_back_by_the_policy() {
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    let shown = runs(&TWICE, &[Do::Connect, Do::Farewell]);
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::LinkedAgain]);
    let script = [Do::Connect, Do::Network(false), Do::Farewell];
    let shown = runs(&TWICE, &script);
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::Down]);
    assert!(!shown.on);
}

/// A run that ended by itself is one failure of its station's: the radio runs again, on the channel of
/// the last link, and the station is linked again to the same network.
#[test]
fn a_run_that_ended_by_itself_is_one_failure() {
    let shown = runs(&TWICE, &[Do::Connect, Do::Stops]);
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::LinkedAgain]);
    assert_eq!(shown.runs, [1, NETWORK_ON]);
}

/// What comes of a failure in its pause is no second one: a run that ends by itself then takes no attempt
/// from a station that waits for its next.
#[test]
fn a_run_that_ends_in_a_pause_spends_nothing() {
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Stops,
        Do::Network(true),
        Do::Waits(11_000),
    ];
    assert_eq!(runs(&SLOWLY, &script).told, [Told::Linked]);
}

/// A start that fails spends an attempt too.
#[test]
fn a_start_that_fails_spends_an_attempt() {
    let shown = runs(&TWICE, &[Do::StartsFail(1), Do::Connect]);
    assert_eq!(shown.told, [Told::Linked]);
    let shown = runs(&TWICE, &[Do::StartsFail(2), Do::Connect]);
    let [Told::GivenUp(StationFailure::Radio(_))] = shown.told[..] else {
        panic!("{:?}", shown.told);
    };
    assert_eq!(shown.runs.len(), 2);
}

/// Off behind the third failure in a row, half a second apart, and taken down from the second on.
static THRICE: RadioPolicy = failing(
    NonZeroU8::new(3).unwrap(),
    ms(500),
    NonZeroU8::new(2).unwrap(),
);

/// A radio that never starts is off behind its own last failure, though its station's attempts have no end. The
/// cause is told once, all under the port is taken down, and nothing is tried any more. The next Connect makes the
/// whole start.
#[test]
fn a_radio_that_keeps_failing_is_off_until_the_next_connect() {
    let script = [
        Do::StartsFail(3),
        Do::Connect,
        Do::Waits(20_000),
        Do::Connect,
    ];
    let shown = runs_on(&THRICE, &ENDLESS, &script);
    let [Told::TakesDown, off, down, Told::Linked] = shown.told[..] else {
        panic!("{:?}", shown.told);
    };
    let mut ends = [off, down];
    ends.sort_by_key(|end| *end == Told::TakesDown);
    let [
        Told::GivenUp(StationFailure::RadioOff(RadioFailure::Start(_))),
        Told::TakesDown,
    ] = ends
    else {
        panic!("{ends:?}");
    };
    assert_eq!(shown.at[..3], [ms(500), ms(1_000), ms(1_000)]);
    assert_eq!(shown.runs.len(), 4);
}

/// A run that ends by itself is such a failure, and a halt that was asked for is none: it ends the row. A station
/// waits for the radio's pause where that is the longer one.
#[test]
fn a_run_that_was_halted_is_no_failure_of_the_radio() {
    let interrupted = Told::Interrupted { after: ms(500) };
    let script = [Do::Connect, Do::Stops];
    let shown = runs_on(&THRICE, &ENDLESS, &script);
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::LinkedAgain]);
    let fails = [Do::StartsFail(2), Do::Connect];
    let whole = [Told::TakesDown, Told::Linked];
    assert_eq!(runs_on(&THRICE, &ENDLESS, &fails).told, whole);
    // The third in a row but for the halt between them.
    let script = [&fails[..], &[Do::Disconnect], &fails[..]].concat();
    let shown = runs_on(&THRICE, &ENDLESS, &script);
    assert_eq!(
        shown.told,
        [&whole[..], &[Told::Disconnected], &whole[..]].concat()
    );
}

/// The radio's pause holds a new Connect too, though that one has every attempt of its station's again.
#[test]
fn a_new_connect_waits_for_the_radios_pause() {
    static SLOW: RadioPolicy = failing(NonZeroU8::MAX, ms(3_000), NonZeroU8::MAX);
    let script = [
        Do::StartsFail(1),
        Do::Connect,
        Do::Disconnect,
        Do::Connect,
        Do::Waits(5_000),
    ];
    let shown = runs_on(&SLOW, &ENDLESS, &script);
    let told = [Told::Replaced, Told::Disconnected, Told::Linked];
    assert_eq!(shown.told, told);
    assert!(shown.at[1].is_shorter_than(ms(3_000)));
    assert!(!shown.at[2].is_shorter_than(ms(3_000)), "{:?}", shown.at);
}

/// Both roles are given up with the radio, and each says so by its own end: one that ran, one that waited, and one that
/// never came to be tried. The next command of each brings it up.
#[test]
fn a_radio_that_is_off_gives_up_both_roles() {
    let script = [Do::StartsFail(3), Do::Both, Do::Both];
    let shown = both_show_on(&THRICE, &ENDLESS, &script);
    let Some(why) = shown.told.iter().find_map(|told| match told {
        Told::GivenUp(StationFailure::RadioOff(why)) => Some(*why),
        _ => None,
    }) else {
        panic!("{:?}", shown.told);
    };
    let ends = [
        Told::GivenUp(StationFailure::RadioOff(why)),
        Told::Own(Own::GivenUp(AccessPointFailure::RadioOff(why))),
    ];
    let down = |told: &&Told| **told == Told::TakesDown;
    assert_eq!(shown.told.iter().filter(down).count(), 2);
    let told: Vec<_> = shown.told.iter().filter(|told| !down(told)).collect();
    let up = [Told::Linked, Told::Own(Own::Serves(NETWORK_ON))];
    assert_eq!(told, ends.iter().chain(&up).collect::<Vec<_>>());
    // Of two that ran.
    static ONCE: RadioPolicy = failing(NonZeroU8::MIN, Duration::ZERO, NonZeroU8::MIN);
    let shown = both_show_on(&ONCE, &ENDLESS, &[Do::Both, Do::Stops]);
    assert_eq!(shown.told[2..].len(), 3, "{:?}", shown.told);
    for told in [Told::TakesDown, Told::Down, Told::Own(Own::Down)] {
        assert!(shown.told.contains(&told), "{told:?}: {:?}", shown.told);
    }
    assert!(!shown.on && !shown.linked && !shown.serves);
}

/// A shutdown comes to its end in every place of a radio that fails, its taking down among them.
#[test]
fn a_radio_that_fails_is_shut_down() {
    for fails in 1..=3 {
        for waits in [0, 499, 501, 1_100] {
            let script = [
                Do::StartsFail(fails),
                Do::Waits(0),
                Do::Connect,
                Do::Waits(waits),
                Do::ShutDown,
            ];
            let shown = runs_on(&THRICE, &ENDLESS, &script);
            assert_eq!(shown.told.last(), Some(&Told::Retired), "{fails} {waits}");
            assert!(!shown.on);
        }
    }
}

/// A disconnect ends the attempts, in a pause between two of them as well as under one, and the link
/// that it finds. The Connect that it took the place of ends as replaced.
#[test]
fn a_disconnect_ends_the_attempts_and_the_link() {
    let shown = runs(&ENDLESS, &[Do::Connect, Do::Disconnect]);
    assert_eq!(shown.told, [Told::Linked, Told::Disconnected]);
    assert!(!shown.on, "nobody needs the radio");
    for waits in [0, 5, 60, 130, 300] {
        let script = [
            Do::Network(false),
            Do::Connect,
            Do::Waits(waits),
            Do::Disconnect,
            Do::Waits(5_000),
        ];
        let shown = runs(&ENDLESS, &script);
        assert_eq!(shown.told, [Told::Replaced, Told::Disconnected], "{waits}");
        assert!(!shown.on);
    }
    // With nothing to end it ends at once.
    let shown = runs(&ENDLESS, &[Do::Disconnect]);
    assert_eq!(shown.told, [Told::Disconnected]);
    assert!(shown.runs.is_empty());
}

/// The application's Connect has the policy's attempts whatever the policy was at: it counts from one
/// again, and a link that the application asked to go is no failure.
#[test]
fn a_connect_begins_the_attempts_anew() {
    let script = [
        Do::Connect,
        Do::Disconnect,
        Do::Connect,
        Do::Network(false),
        Do::Farewell,
    ];
    let told = runs(&TWICE, &script).told;
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    assert_eq!(
        told,
        [
            Told::Linked,
            Told::Disconnected,
            Told::Linked,
            interrupted,
            Told::Down
        ]
    );
    // A linked one is not connected again.
    let refused = Told::Refused(StationRefusal::Linked);
    let shown = runs(&TWICE, &[Do::Connect, Do::Connect]);
    assert_eq!(shown.told, [Told::Linked, refused]);
}

/// A Connect to a network that is nowhere ends by a Disconnect alone, and the next one is to another: the attempts behind it
/// are for that, and a run that ended keeps it.
#[test]
fn the_attempts_are_for_the_network_of_the_last_connect() {
    let script = [
        Do::Names(false),
        Do::Connect,
        Do::Disconnect,
        Do::Names(true),
        Do::Connect,
        Do::Waits(1_000),
        Do::Stops,
    ];
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    let told = runs(&ENDLESS, &script).told;
    let behind = [Told::Linked, interrupted, Told::LinkedAgain];
    let [replaced, disconnected, linked @ ..] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(
        (replaced, disconnected),
        (&Told::Replaced, &Told::Disconnected)
    );
    assert_eq!(linked, behind);
}

/// Right behind the end of a Disconnect, and behind a station that was given up, a Connect is taken, to another network too:
/// what the machine has left to do of the last one is waited for, and is no failure.
#[test]
fn a_connect_behind_an_end_is_taken_to_another_network() {
    let given_up = [Do::Names(false), Do::Connect, Do::Names(true), Do::Connect];
    let shown = runs(&ONCE, &given_up);
    assert!(
        matches!(shown.told[..], [Told::GivenUp(_), Told::Linked]),
        "{:?}",
        shown.told
    );
    let left = [
        Do::Connect,
        Do::Disconnect,
        Do::Names(false),
        Do::Connect,
        Do::Names(true),
        Do::Connect,
    ];
    let shown = runs(&ONCE, &left);
    let told = &shown.told[..];
    assert!(
        matches!(
            told,
            [
                Told::Linked,
                Told::Disconnected,
                Told::GivenUp(_),
                Told::Linked
            ]
        ),
        "{told:?}"
    );
    assert_eq!(shown.failed, [], "the next network is not tried twice");
}

/// A scan is of a linked station, and the link stays.
#[test]
fn a_scan_is_beside_a_link() {
    let refused = Told::Refused(StationRefusal::NotLinked);
    assert_eq!(runs(&TWICE, &[Do::Scan]).told, [refused]);
    let shown = runs(&TWICE, &[Do::Connect, Do::Scan]);
    assert_eq!(shown.told, [Told::Linked, Told::Scanned { whole: true }]);
    assert!(shown.linked);
}

/// An access point that refuses a station is one failure an attempt, and one that takes it again ends
/// them.
#[test]
fn a_refused_join_is_tried_again() {
    let script = [Do::Admits(false), Do::Connect];
    let shown = runs(&TWICE, &script);
    let failed = StationFailure::Station(StaDisconnectReason::AuthenticationFailed);
    assert_eq!(shown.told, [Told::GivenUp(failed)]);
    // The one before it is told as it fails.
    assert_eq!(shown.failed, [failed]);
    let script = [
        Do::Admits(false),
        Do::Connect,
        Do::Waits(3_000),
        Do::Admits(true),
        Do::Waits(3_000),
    ];
    assert_eq!(runs(&ENDLESS, &script).told, [Told::Linked]);
}

/// What the searches begin from. In each the network is there at last.
const SCRIPTS: [&[Do]; 7] = [
    &[Do::Connect],
    &[Do::Connect, Do::Farewell],
    &[Do::Connect, Do::Disconnect],
    &[Do::Connect, Do::ShutDown],
    &[Do::Connect, Do::Farewell, Do::Disconnect, Do::Connect],
    &[Do::Connect, Do::Scan, Do::ShutDown],
    &[
        Do::Network(false),
        Do::Connect,
        Do::Network(true),
        Do::ShutDown,
    ],
];

/// What holds of every order: the controller and the level agree at rest, each command ended once (the
/// application's own checks), what the application wants is so, and no failure spent two attempts. The
/// level's checks hold a run, a halt and a release to their conditions.
fn holds(script: &[Do], (by, network, pace): (By, Network, Pace), cuts: &[(usize, Act)]) -> usize {
    let gone = script.contains(&Do::Network(false));
    let shown = shows(&Plan {
        by,
        script,
        policy: if gone { &ENDLESS } else { &ENOUGH },
        radio: &STEADY,
        cuts,
        pace,
        network,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: None,
        silence: FOREVER,
        talks: 0,
        power_save: PowerSave::Awake,
    });
    let retired = shown.told.contains(&Told::Retired);
    let is = (retired, shown.linked, shown.on);
    let shuts = script.contains(&Do::ShutDown);
    assert_eq!(
        is,
        (shuts, shown.wanted, shown.wanted),
        "{script:?} {pace:?} {cuts:?} {:?}",
        shown.told
    );
    // A link that was opened stood, though its run was over by the time that this was read. One that a
    // Disconnect found is told to nobody.
    if let Some(opened) = shown.opened
        && network == Network::Wpa2
        && !shuts
        && !script.contains(&Do::Disconnect)
    {
        let links = |told: &&Told| matches!(told, Told::Linked | Told::LinkedAgain);
        let told = shown.told.iter().filter(links).count();
        assert_eq!(
            told, opened,
            "{script:?} {pace:?} {cuts:?} {:?}",
            shown.told
        );
    }
    // The last that it heard of a link that it wants is that it stands.
    let stands = |told: &Told| match told {
        Told::Linked | Told::LinkedAgain => Some(true),
        Told::Interrupted { .. } | Told::Disconnected | Told::Replaced => Some(false),
        _ => None,
    };
    if shown.wanted {
        let last = shown.told.iter().rev().find_map(stands);
        assert_eq!(
            last,
            Some(true),
            "{script:?} {network:?} {cuts:?} {:?}",
            shown.told
        );
    }
    let given_up = |told: &Told| matches!(told, Told::GivenUp(_) | Told::Down);
    assert!(!shown.told.iter().any(given_up), "{script:?} {cuts:?}");
    shown.cuts
}

/// The orders of `script` in which the level does two things at the most between two reads of any turn,
/// `every` being how far apart the second ones lie that are looked at.
fn search(script: &[Do], over: (By, Network, Pace), every: usize) -> usize {
    const ACTS: [Act; 3] = [Act::Radio, Act::Station, Act::Stops];
    let mut orders = 1;
    for first in 0..holds(script, over, &[]) {
        for act in ACTS {
            let cuts = holds(script, over, &[(first, act)]);
            orders += 1;
            for second in (first..cuts).step_by(every) {
                for then in ACTS {
                    let _: usize = holds(script, over, &[(first, act), (second, then)]);
                    orders += 1;
                }
            }
        }
    }
    orders
}

/// A level that does all of its work behind a turn, and one that is always late.
const PACES: [Pace; 2] = [Pace::Whole, Pace::One];

/// The level comes between any two reads: every place once, and two of them a way apart. A run's end is read
/// with what a role achieved in it and without, before the end of what was asked and behind it.
fn searches(by: By, network: Network, scripts: &[&[Do]]) {
    for script in scripts {
        for pace in PACES {
            assert!(search(script, (by, network, pace), 397) > 300);
        }
    }
}

/// The link of an open network stands by a frame.
#[test]
fn every_order_over_an_open_network_comes_to_rest() {
    searches(By::Script, Network::Open, &SCRIPTS);
}

/// That of a protected one stands by an end of the station's lane.
#[test]
fn every_order_over_a_protected_network_comes_to_rest() {
    let (some, _) = SCRIPTS.split_at(4);
    searches(By::Script, Network::Wpa2, some);
}

#[test]
fn every_order_of_the_others_over_a_protected_network_comes_to_rest() {
    let (_, others) = SCRIPTS.split_at(4);
    searches(By::Script, Network::Wpa2, others);
}

/// The data engine's level comes to rest from every place of its own too. A pass takes both lanes, so there
/// is one thing for it to do between two reads, and its stop.
#[test]
fn every_place_over_the_engine_comes_to_rest() {
    for script in SCRIPTS {
        for network in [Network::Open, Network::Wpa2] {
            for pace in PACES {
                let over = (By::Engine, network, pace);
                let cuts = holds(script, over, &[]);
                assert!(cuts > 50);
                for cut in 0..cuts {
                    for act in [Act::Radio, Act::Stops] {
                        let _: usize = holds(script, over, &[(cut, act)]);
                    }
                }
            }
        }
    }
}

/// A Message 1 that comes before the application's level read the Association Response, and so before the
/// link, is the station's as the one behind it is: the access point says it once, and the link stands
/// without its timer.
#[test]
fn a_message1_in_front_of_the_link_is_the_only_one() {
    let late = ms(2);
    for (spacing, late) in [
        (Duration::ZERO, Duration::ZERO),
        (Duration::ZERO, late),
        (ms(1), late),
        (ms(3), late),
    ] {
        let shown = shows(&Plan {
            by: By::Engine,
            script: &[Do::Connect],
            policy: &TWICE,
            radio: &STEADY,
            cuts: &[],
            pace: Pace::Whole,
            network: Network::Wpa2,
            spacing,
            late,
            ether: None,
            silence: FOREVER,
            talks: 0,
            power_save: PowerSave::Awake,
        });
        assert_eq!(shown.told, [Told::Linked]);
        assert_eq!(shown.said, 1, "{spacing:?} {late:?}");
        assert!(shown.at[0].is_shorter_than(REPEATS), "{:?}", shown.at);
    }
}

/// What `script` shows of both roles by `policy`.
fn both_show(policy: &'static RetryPolicy, script: &[Do]) -> Shown {
    both_show_on(&STEADY, policy, script)
}

/// The same of a radio that is tried again by `radio`.
fn both_show_on(radio: &'static RadioPolicy, policy: &'static RetryPolicy, script: &[Do]) -> Shown {
    both::shows(&Plan {
        by: By::Engine,
        script,
        policy,
        radio,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Open,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: None,
        silence: FOREVER,
        talks: 0,
        power_save: PowerSave::Awake,
    })
}

/// Our own network alone runs on its own channel, and stops by its command; a shutdown takes it down with the
/// installation. A second Start of one that runs is refused.
#[test]
fn a_network_of_our_own_runs_on_its_channel() {
    let serves = Told::Own(Own::Serves(OWN_ON));
    let shown = both_show(&TWICE, &[Do::Start]);
    assert_eq!(shown.told, [serves]);
    assert!(shown.on && shown.serves);
    assert_eq!(shown.runs, [OWN_ON]);
    let shown = both_show(&TWICE, &[Do::Start, Do::Start, Do::Stop]);
    let refused = Told::Own(Own::Refused(AccessPointRefusal::Serves));
    assert_eq!(shown.told, [serves, refused, Told::Own(Own::Stopped)]);
    assert!(!shown.on && !shown.serves, "nobody needs the radio");
    let shown = both_show(&TWICE, &[Do::Start, Do::ShutDown]);
    assert_eq!(shown.told, [serves, Told::Retired]);
}

/// Asked for at once, our own network waits for the end of the station's first attempt. Behind a link it runs
/// on that network's channel.
#[test]
fn our_own_network_comes_up_where_the_station_is_linked() {
    let shown = both_show(&TWICE, &[Do::Both]);
    assert_eq!(
        shown.told,
        [Told::Linked, Told::Own(Own::Serves(NETWORK_ON))]
    );
    assert_eq!(shown.runs, [1], "one run for both");
    let shown = both_show(&TWICE, &[Do::Both, Do::Stop, Do::ShutDown]);
    assert_eq!(shown.told[2..], [Told::Own(Own::Stopped), Told::Retired]);
}

/// Where the station found nothing it runs on its own channel, while the station's attempts go on; and it goes
/// with the station to the network that is there at last.
#[test]
fn our_own_network_does_not_wait_for_one_that_is_gone() {
    let script = [Do::Network(false), Do::Both];
    let shown = both_show(&SLOWLY, &script);
    assert_eq!(shown.told, [Told::Own(Own::Serves(OWN_ON))]);
    assert!(shown.serves && !shown.linked);
    let script = [
        Do::Network(false),
        Do::Both,
        Do::Network(true),
        Do::Waits(15_000),
    ];
    let shown = both_show(&SLOWLY, &script);
    // The application hears where its network is from then on.
    assert_eq!(
        shown.told,
        [
            Told::Own(Own::Serves(OWN_ON)),
            Told::Own(Own::ServesAgain(NETWORK_ON)),
            Told::Linked
        ]
    );
    assert!(shown.serves && shown.linked);
}

/// A run that ends by itself is one failure of each: each comes back by its own policy, the network behind the
/// station's attempt.
#[test]
fn a_run_that_ended_brings_both_back() {
    let shown = both_show(&TWICE, &[Do::Both, Do::Stops]);
    let serves = Told::Own(Own::ServesAgain(NETWORK_ON));
    let interrupted = [
        Told::Interrupted {
            after: BEHIND_A_LINK,
        },
        Told::Own(Own::Interrupted { after: ms(100) }),
    ];
    assert_eq!(shown.told[2..4], interrupted);
    assert_eq!(shown.told[4..], [Told::LinkedAgain, serves]);
    // The same of our own network alone.
    let shown = both_show(&TWICE, &[Do::Start, Do::Stops]);
    assert_eq!(
        shown.told[1..],
        [interrupted[1], Told::Own(Own::ServesAgain(OWN_ON))]
    );
}

/// A network that never came up is given up behind the policy's attempts, with the last one's cause, and a stop in
/// the pause between two is no attempt. One that ran is down, for which no command waited.
#[test]
fn our_own_network_is_given_up_behind_the_policys_attempts() {
    let shown = both_show(&TWICE, &[Do::StartsFail(1), Do::Start]);
    assert_eq!(shown.told, [Told::Own(Own::Serves(OWN_ON))]);
    let shown = both_show(&TWICE, &[Do::StartsFail(2), Do::Start]);
    let [Told::Own(Own::GivenUp(AccessPointFailure::Radio(_)))] = shown.told[..] else {
        panic!("{:?}", shown.told);
    };
    assert!(!shown.on);
    // Two failures behind a run that made the attempts whole.
    let shown = both_show(&TWICE, &[Do::Start, Do::StartsFail(1), Do::Stops]);
    let interrupted = Told::Own(Own::Interrupted { after: ms(100) });
    assert_eq!(shown.told[1..], [interrupted, Told::Own(Own::Down)]);
    // A Stop in the pause, and a Start anew.
    let script = [Do::StartsFail(1), Do::Start, Do::Stop, Do::Start];
    let told = both_show(&SLOWLY, &script).told;
    let [replaced, stopped] = [Own::Replaced, Own::Stopped].map(Told::Own);
    assert_eq!(told, [replaced, stopped, Told::Own(Own::Serves(OWN_ON))]);
}

/// What `script` shows of our own network, over the controller of an access point alone and over that of both.
fn own_shows(script: &[Do]) -> Shown {
    let plan = Plan {
        by: By::Engine,
        script,
        policy: &TWICE,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Open,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: None,
        silence: FOREVER,
        talks: 0,
        power_save: PowerSave::Awake,
    };
    let [alone, both] = [own::shows, both::shows].map(|shows| shows(&plan));
    let is = |shown: &Shown| {
        let Shown {
            told, sent, runs, ..
        } = shown;
        let stands = (shown.on, shown.serves, shown.unheard);
        (told.clone(), sent.clone(), runs.clone(), stands)
    };
    assert_eq!(is(&alone), is(&both), "{script:?}");
    alone
}

/// An access point alone lives over its own lanes as it does beside a station that is asked nothing: it runs,
/// comes back behind a run that ended, stops, and gives everything back in a shutdown.
#[test]
fn an_access_point_alone_lives_over_its_own_lanes() {
    let serves = Told::Own(Own::Serves(OWN_ON));
    let script = [Do::Start, Do::Stops, Do::Stop, Do::Start, Do::ShutDown];
    let shown = own_shows(&script);
    let [interrupted, again, stopped] = [
        Own::Interrupted { after: ms(100) },
        Own::ServesAgain(OWN_ON),
        Own::Stopped,
    ]
    .map(Told::Own);
    let expected = [serves, interrupted, again, stopped, serves, Told::Retired];
    assert_eq!(shown.told, expected);
    assert_eq!(shown.runs, [OWN_ON; 3]);
}

/// Data of who has no link is answered once: a stranger is told a Deauthentication, and who is authenticated and
/// not associated a Disassociation.
#[test]
fn data_without_a_link_is_answered_once() {
    let shown = own_shows(&[Do::Start, Do::Data(&[7], None)]);
    assert_eq!(shown.sent, [(0xc0, 7)]);
    let shown = own_shows(&[Do::Start, Do::Authenticate(&[7]), Do::Data(&[7], None)]);
    assert_eq!(shown.sent, [(0xb0, 7), (0xa0, 7)]);
    assert_eq!(shown.unheard, 0);
    // The word's ticket is home with those of the frames, which a shutdown looks at.
    let shown = own_shows(&[Do::Start, Do::Data(&[7], None), Do::ShutDown]);
    assert_eq!(shown.told[1..], [Told::Retired]);
}

/// Data of many addresses takes one of the strangers' tickets and no other: a client that says in the same moment
/// that it leaves is heard, and what found no ticket is counted.
#[test]
fn strangers_data_takes_no_ticket_of_a_client() {
    const STRANGERS: &[u8] = &[1, 2, 3, 4, 5, 6];
    let script = [
        Do::Start,
        Do::Authenticate(&[7]),
        Do::Associate(&[7]),
        Do::Data(STRANGERS, Some(7)),
    ];
    let shown = own_shows(&script);
    let [joined, left] = [Own::Joined(7), Own::Left(7)].map(Told::Own);
    assert_eq!(shown.told[1..], [joined, left]);
    assert_eq!(shown.unheard, 5);
    let told = shown.sent.iter().filter(|(control, _)| *control == 0xc0);
    assert!(told.count() <= 1, "{:?}", shown.sent);
}

/// What the searches of both begin from.
const PAIRS: [&[Do]; 6] = [
    &[Do::Start],
    &[Do::Both],
    &[Do::Both, Do::Farewell],
    &[Do::Both, Do::Disconnect, Do::Stop],
    &[Do::Start, Do::Connect, Do::ShutDown],
    &[Do::Network(false), Do::Both, Do::Network(true)],
];

/// Of every order: each role that is wanted runs at last and no other does, no failure spent two attempts, each
/// command ended once, and a shutdown leaves nothing.
#[test]
fn every_place_over_both_comes_to_rest() {
    for script in PAIRS {
        let wants = |on: [Do; 2], off: Do| {
            let asked = |ask: &Do| on.contains(ask);
            let down = |ask: &Do| [off, Do::ShutDown].contains(ask);
            script.iter().any(asked) && !script.iter().any(down)
        };
        let station = wants([Do::Connect, Do::Both], Do::Disconnect);
        let network = wants([Do::Start, Do::Both], Do::Stop);
        for pace in PACES {
            // A beacon is a turn too, so each order has a time behind it to come to rest in.
            let whole = [script, &[Do::Waits(2_000)]].concat();
            let shows = |script: &[Do], cuts: &[(usize, Act)]| {
                let shown = both::shows(&Plan {
                    by: By::Engine,
                    script,
                    policy: if script.contains(&Do::Network(false)) {
                        &ENDLESS
                    } else {
                        &ENOUGH
                    },
                    radio: &STEADY,
                    cuts,
                    pace,
                    network: Network::Open,
                    spacing: Duration::ZERO,
                    late: Duration::ZERO,
                    ether: None,
                    silence: FOREVER,
                    talks: 0,
                    power_save: PowerSave::Awake,
                });
                let is = (shown.linked, shown.serves, shown.on);
                assert_eq!(
                    is,
                    (station, network, station || network),
                    "{script:?} {pace:?} {cuts:?} {:?}",
                    shown.told
                );
                let retired = shown.told.contains(&Told::Retired);
                assert_eq!(retired, script.contains(&Do::ShutDown));
                shown.cuts
            };
            let cuts = shows(script, &[]);
            assert!(cuts > 30);
            for cut in (0..cuts).step_by(5) {
                for act in [Act::Radio, Act::Stops, Act::MoveFails] {
                    let _: usize = shows(&whole, &[(cut, act)]);
                }
            }
        }
    }
}

/// A move of the radio that fails, or does not begin, in every place of a turn, while a station joins and while
/// it goes away for a scan: the rules of the lanes hold ([`rules`]), and the link that is wanted stands again.
#[test]
fn every_move_that_comes_to_nothing_comes_to_rest() {
    let script: &[Do] = &[Do::Connect, Do::Scan];
    let mut seen = Seen::default();
    for (by, acts) in [
        (By::Script, &[Act::MoveFails, Act::MoveStays][..]),
        (By::Engine, &[Act::MoveFails]),
    ] {
        for network in [Network::Open, Network::Wpa2] {
            for pace in PACES {
                let shows = |cuts: &[(usize, Act)]| {
                    let shown = shows(&Plan {
                        by,
                        script,
                        policy: &ENOUGH,
                        radio: &STEADY,
                        cuts,
                        pace,
                        network,
                        spacing: Duration::ZERO,
                        late: Duration::ZERO,
                        ether: None,
                        silence: FOREVER,
                        talks: 0,
                        power_save: PowerSave::Awake,
                    });
                    assert!(shown.linked && shown.on, "{by:?} {cuts:?} {:?}", shown.told);
                    shown
                };
                for cut in 0..shows(&[]).cuts {
                    for act in acts {
                        let more = shows(&[(cut, *act)]).seen;
                        seen.leaves += more.leaves;
                        seen.stayed += more.stayed;
                        seen.lost += more.lost;
                    }
                }
            }
        }
    }
    assert!(
        seen.leaves > 0 && seen.stayed > 0 && seen.lost > 0,
        "{seen:?}"
    );
}

/// The station joins, stays a while and leaves.
const JOINS: &[Do] = &[Do::Connect, Do::Waits(20_000), Do::Disconnect];
/// Our network is there all the while.
const SERVES: &[Do] = &[Do::Start, Do::Waits(25_000)];

/// Our station by the script `joins` and our access point by `serves` over one air, with `trouble` of one frame:
/// what each showed, and how many frames went.
fn meeting(
    network: Network,
    (joins, serves): (&[Do], &[Do]),
    trouble: Option<(usize, Trouble)>,
) -> (Shown, Shown, usize) {
    talking(network, (joins, serves), trouble, 0)
}

/// The same of two roles whose networks have so many bursts of data each.
fn talking(
    network: Network,
    (joins, serves): (&[Do], &[Do]),
    trouble: Option<(usize, Trouble)>,
    talks: u8,
) -> (Shown, Shown, usize) {
    // A network that is stopped is gone for longer than any number of attempts.
    let policy = if serves.contains(&Do::Stop) {
        &ENDLESS
    } else {
        &ENOUGH
    };
    fn plan<'p>(
        network: Network,
        policy: &'static RetryPolicy,
        script: &'p [Do],
        talks: u8,
        ether: ether::End,
    ) -> Plan<'p> {
        Plan {
            by: By::Engine,
            script,
            policy,
            radio: &STEADY,
            cuts: &[],
            pace: Pace::Whole,
            network,
            spacing: Duration::ZERO,
            late: Duration::ZERO,
            ether: Some(ether),
            silence: FOREVER,
            talks,
            power_save: PowerSave::Awake,
        }
    }
    let (station, own, went) = ether::meet(
        trouble,
        async |end| both::lives(&plan(network, policy, joins, talks, end), Talks::of(talks)).await,
        async |end| own::lives(&plan(network, policy, serves, talks, end), Talks::of(talks)).await,
    );
    (station, own, went.len())
}

/// The data of each side has it ask the other for an agreement, and goes in aggregates behind the answer: on an
/// open link, and on one whose data is sealed and whose agreements are asked for under its key.
#[test]
fn our_station_and_our_access_point_send_aggregates_to_each_other() {
    for network in NETWORKS {
        let (station, own, _) = talking(network, (JOINS, SERVES), None, 3);
        assert_eq!(station.told, [Told::Linked, Told::Disconnected]);
        assert!(station.aggregates > 0, "{network:?} {own:?}");
        assert!(own.aggregates > 0, "{network:?} {own:?}");
    }
}

/// Whatever frame of the negotiations the air loses, tells twice or late, the data goes, and in aggregates in the
/// end, both ways; nobody waits for the other for good.
#[test]
fn a_frame_in_trouble_keeps_no_station_from_its_aggregates() {
    // The network's data lasts longer than the station waits for the answer to its Association Request, which is the first
    // frame of these: one that is lost is asked for again only then.
    let shows = |trouble| talking(Network::Open, (JOINS, SERVES), trouble, 60);
    let (undisturbed, _, frames) = shows(None);
    let mut fewer = 0;
    // The last of the join; the first data, the request and its answer.
    for which in 6..frames.min(26) {
        for trouble in [Trouble::Lost, Trouble::Twice, Trouble::Late(ms(130))] {
            let (station, own, _) = shows(Some((which, trouble)));
            let why = std::format!("{which} {trouble:?} {station:?} {own:?}");
            assert_eq!(station.told, [Told::Linked, Told::Disconnected], "{why}");
            assert!(station.aggregates > 0 && own.aggregates > 0, "{why}");
            fewer += usize::from(station.aggregates < undisturbed.aggregates);
        }
    }
    assert!(fewer > 0, "one of them was of the negotiation");
}

const NETWORKS: [Network; 3] = [Network::Open, Network::Wpa2, Network::Wpa3];

/// The station finds our network, is linked and leaves again, and the network hears of each: open, with WPA2 and
/// with WPA3, whose handshakes and keys are computed on both sides.
#[test]
fn our_station_meets_our_access_point() {
    for network in NETWORKS {
        let (station, own, _) = meeting(network, (JOINS, SERVES), None);
        let expected = [Told::Linked, Told::Disconnected];
        assert_eq!(station.told, expected, "{network:?} {:?}", own.told);
        let expected = [Own::Serves(NETWORK_ON), Own::Joined(1), Own::Left(1)].map(Told::Own);
        assert_eq!(own.told, expected, "{network:?}");
    }
}

/// The station's port needs a stop under its link: it is linked again by its policy, and the network takes it
/// for the same client. With WPA3 that one is asked first whether its old keys are gone.
#[test]
fn a_station_whose_port_stopped_comes_back_to_our_network() {
    for network in NETWORKS {
        let joins = [Do::Connect, Do::Stops, Do::Waits(20_000)];
        let (station, own, _) = meeting(network, (&joins, SERVES), None);
        let interrupted = Told::Interrupted {
            after: BEHIND_A_LINK,
        };
        assert_eq!(
            station.told,
            [Told::Linked, interrupted, Told::LinkedAgain],
            "{network:?}"
        );
        assert!(station.linked, "{network:?}");
        let joined = |told: &&Told| **told == Told::Own(Own::Joined(1));
        assert_eq!(
            own.told.iter().filter(joined).count(),
            2,
            "{network:?} {:?}",
            own.told
        );
    }
}

/// Our network is stopped and started: its client hears that it goes, and is linked again to the next one.
#[test]
fn a_station_comes_back_to_a_network_that_was_started_again() {
    for network in NETWORKS {
        let serves = [
            Do::Start,
            Do::Waits(3_000),
            Do::Stop,
            Do::Start,
            Do::Waits(15_000),
        ];
        let joins = [Do::Connect, Do::Waits(18_000)];
        let (station, own, _) = meeting(network, (&joins, &serves), None);
        let [linked, .., again] = &station.told[..] else {
            panic!("{network:?} {station:?}");
        };
        assert_eq!(
            (linked, again),
            (&Told::Linked, &Told::LinkedAgain),
            "{network:?}"
        );
        let serves = Own::Serves(NETWORK_ON);
        let expected = [
            serves,
            Own::Joined(1),
            Own::Left(1),
            Own::Stopped,
            serves,
            Own::Joined(1),
        ];
        assert_eq!(own.told, expected.map(Told::Own), "{network:?}");
    }
}

/// One frame of either side is lost behind its acknowledgement, heard twice, or late behind the others. The
/// station is linked all the same, by its attempts and those of the handshake, and the network hears that it
/// leaves, but where that word is the lost one. It stands before `longest`: who waits for the frame asks or
/// says again, and nobody waits for the other's patience to end.
fn every_frame_in_trouble(network: Network, longest: Duration) {
    let shows = |trouble| meeting(network, (JOINS, SERVES), trouble);
    let (undisturbed, _, frames) = shows(None);
    assert!(frames > 4, "{frames}");
    let mut later = 0;
    for which in 0..frames {
        for trouble in [Trouble::Lost, Trouble::Twice, Trouble::Late(ms(30))] {
            let (station, own, _) = shows(Some((which, trouble)));
            let why = std::format!("{network:?} {which} {trouble:?} {station:?} {own:?}");
            assert_eq!(station.told, [Told::Linked, Told::Disconnected], "{why}");
            assert!(station.at[0].is_shorter_than(longest), "{why}");
            later += usize::from(undisturbed.at[0].is_shorter_than(station.at[0]));
            let farewell = which + 1 == frames && trouble == Trouble::Lost;
            let last = if farewell {
                Own::Joined(1)
            } else {
                Own::Left(1)
            };
            assert_eq!(own.told.last(), Some(&Told::Own(last)), "{why}");
        }
    }
    assert!(later > frames, "a frame in trouble costs time: {later}");
}

#[test]
fn a_frame_in_trouble_keeps_no_station_from_an_open_network() {
    // An Authentication's answer is waited for half a second.
    every_frame_in_trouble(Network::Open, ms(700));
}

#[test]
fn a_frame_in_trouble_keeps_no_station_from_a_wpa2_network() {
    // A Message 1 that was acknowledged is said again behind a second.
    every_frame_in_trouble(Network::Wpa2, ms(1_100));
}

#[test]
fn a_frame_in_trouble_keeps_no_station_from_a_wpa3_network() {
    // A Commit's answer is waited for four seconds.
    every_frame_in_trouble(Network::Wpa3, ms(4_200));
}

/// Our network gives its channel up for a station that lost its own by silence and does not find it: it stops,
/// the station looks everywhere, and it runs again whether that one found its network or not.
#[test]
fn our_network_gives_way_to_a_station_that_lost_its_own() {
    let plan = |script| Plan {
        by: By::Engine,
        script,
        policy: &ENDLESS,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Open,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: None,
        silence: NonZeroDuration::constant::<3_000_000>(),
        talks: 0,
        power_save: PowerSave::Awake,
    };
    // Each time the policy's half minute behind the loss, and behind a search that found nothing.
    let gone = [Do::Both, Do::Network(false), Do::Waits(70_000)];
    let shown = both::shows(&plan(&gone));
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    let [serves, gives, again] = [
        Own::Serves(NETWORK_ON),
        Own::GivesWay,
        Own::ServesAgain(NETWORK_ON),
    ]
    .map(Told::Own);
    let once = [Told::Linked, serves, interrupted, gives, again];
    assert_eq!(shown.told, [&once[..], &[gives, again]].concat());
    assert!(shown.serves && !shown.linked);
    let search = Duration::from_secs(30);
    assert!(!shown.at[3].is_shorter_than(shown.at[2].saturating_add(search)));
    // The network is there again, and ours runs beside the link.
    let back = [
        Do::Both,
        Do::Network(false),
        Do::Waits(45_000),
        Do::Network(true),
        Do::Waits(20_000),
    ];
    let shown = both::shows(&plan(&back));
    assert_eq!(shown.told, [&once[..], &[Told::LinkedAgain]].concat());
    assert!(shown.serves && shown.linked);
}

/// The same with every second place.
#[test]
#[ignore = "the full run"]
fn every_order_of_two_cuts_comes_to_rest_full() {
    for script in SCRIPTS {
        for network in [Network::Open, Network::Wpa2] {
            for pace in PACES {
                let orders = search(script, (By::Script, network, pace), 1);
                std::println!("{orders} orders of {script:?}, {network:?}, {pace:?}");
            }
        }
    }
}
