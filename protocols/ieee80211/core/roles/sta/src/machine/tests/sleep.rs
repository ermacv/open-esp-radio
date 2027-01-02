//! The sleep of a connected station's radio: each order of its words, its beacons and what wakes it.

use super::*;
use crate::request::{SleepTimes, Wakes};

const INTERVAL: u64 = 102_400;
const AHEAD: u64 = 4_500;
const NULL_AWAY: Seen = Seen::Transmit {
    subtype: NULL_POWER_SAVE,
    on: 6,
};
const NULL_HOME: Seen = Seen::Transmit {
    subtype: NULL_ACTIVE,
    on: 6,
};

/// What the TIM of a beacon says.
#[derive(Clone, Copy)]
struct Says {
    count: u8,
    period: u8,
    group: bool,
    ours: bool,
}

const NOTHING: Says = Says {
    count: 0,
    period: 1,
    group: false,
    ours: false,
};

/// Our association identifier is 42: octet 5 of the map, bit 2.
fn tim(number: u64, says: Says) -> Vec<u8> {
    let mut frame = beacon().to_vec();
    frame[24..32].copy_from_slice(&(number * INTERVAL).to_le_bytes());
    let control = 4 | u8::from(says.group);
    let ours = if says.ours { 0b100 } else { 0 };
    frame.extend([5, 5, says.count, says.period, control, 0, ours]);
    frame
}

/// A microsecond behind the target time of beacon `number`, as its TSF is our clock.
fn due(number: u64, behind: u64) -> Instant {
    Instant::from_micros(number * INTERVAL + behind)
}

fn sleepy(wakes: Wakes) -> PowerSave {
    PowerSave::Sleeps(Sleeps {
        wakes,
        ahead: Duration::from_micros(AHEAD),
        times: SleepTimes::DEFAULT,
    })
}

fn comes(world: &mut World<'_>, number: u64, says: Says) {
    world.receive(due(number, 0), &tim(number, says));
}

/// A connected station whose mode is this, which read its first TIM, of beacon 1, and nothing else.
fn on_sleepy(wakes: Wakes, says: Says, test: impl for<'id> FnOnce(&mut World<'id>)) {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.station.config.power_save = sleepy(wakes);
        world.run(at(40));
        assert!(world.take().is_empty(), "no TIM was read");
        assert!(world.idles.is_none());
        comes(&mut world, 1, says);
        test(&mut world);
    });
}

/// The same, whose radio sleeps until beacon 2: 50 ms without data, the word, 5 ms behind it, then RF.
fn on_asleep(test: impl for<'id> FnOnce(&mut World<'id>)) {
    on_sleepy(Wakes::EachDtim, NOTHING, |world| {
        let quiet = world.advance();
        assert_eq!(quiet, due(1, 50_000));
        assert_eq!(world.take(), [NULL_AWAY]);
        let asleep = world.advance();
        assert_eq!(asleep, due(1, 55_000));
        let [Seen::Sleeps(back)] = world.take()[..] else {
            panic!("the radio sleeps");
        };
        // The clocks may part meanwhile.
        let parts = (INTERVAL - 55_000) / 5_000;
        assert_eq!(back, 2 * INTERVAL - AHEAD - parts);
        test(world);
    });
}

/// It wakes at its time, for its beacon.
fn wakes(world: &mut World<'_>) {
    world.advance();
    assert_eq!(world.take(), [Seen::Wakes]);
}

/// A beacon that says nothing of the station sends it back to sleep at once, without a word, over and over.
#[test]
fn a_station_sleeps_from_beacon_to_beacon_and_says_so_once() {
    on_asleep(|world| {
        for number in 2..20 {
            wakes(world);
            comes(world, number, NOTHING);
            let seen = world.take();
            assert!(matches!(seen[..], [Seen::Sleeps(_)]), "{seen:?}");
        }
        assert!(world.losses.missed.is_empty());
    });
}

/// Frames for the station: it says that it is home, and sleeps again behind 50 ms without data.
#[test]
fn a_tim_that_names_the_station_brings_it_home() {
    on_asleep(|world| {
        wakes(world);
        let ours = Says {
            ours: true,
            ..NOTHING
        };
        comes(world, 2, ours);
        assert_eq!(world.take(), [NULL_HOME]);
        let asks = world.advance();
        assert_eq!(asks, due(2, 50_000), "what was kept is on its way");
        world.advance();
        assert_eq!(world.take(), [NULL_AWAY]);
    });
}

/// The group's frames behind a DTIM are heard until the engine says that they are over, or for 15 ms.
#[test]
fn the_groups_frames_are_heard_to_their_end() {
    on_asleep(|world| {
        let group = Says {
            group: true,
            ..NOTHING
        };
        for (number, over) in [(2, 3_000), (3, 15_000)] {
            wakes(world);
            comes(world, number, group);
            assert!(world.take().is_empty(), "it hears");
            let Some((until, Idles::Group { since, .. })) = world.idles else {
                panic!("the engine is asked");
            };
            assert_eq!((since, until), (due(number, 0), due(number, 15_000)));
            world.idles = Some((due(number, over), Idles::Link(Duration::ZERO)));
            assert_eq!(world.advance(), due(number, over));
            assert!(matches!(world.take()[..], [Seen::Sleeps(_)]));
        }
    });
}

/// A beacon that does not come within 25 ms: the station is home, and sleeps only behind the next TIM. Whether the radio
/// was late or the air lost it is told apart.
#[test]
fn behind_a_missed_beacon_the_station_is_awake_until_a_tim_is_read() {
    for late in [false, true] {
        on_asleep(|world| {
            if late {
                world
                    .station
                    .input(due(2, 1), StaInput::Tick, &mut world.losses);
                world.run(due(2, 1));
                assert_eq!(world.take(), [Seen::Wakes]);
            } else {
                wakes(world);
            }
            assert_eq!(world.advance(), due(2, 25_000));
            assert_eq!(world.take(), [NULL_HOME]);
            let missed = if late {
                MissedBeacon::Late
            } else {
                MissedBeacon::Lost
            };
            assert_eq!(world.losses.missed, [missed]);
            world.run(due(6, 0));
            assert!(world.idles.is_none(), "nobody knows the next DTIM");
            comes(world, 7, NOTHING);
            assert!(world.idles.is_some());
        });
    }
}

/// Something for the air ends the sleep before its time: the station says that it is home.
#[test]
fn a_sleep_that_ends_early_or_does_not_begin_brings_the_station_home() {
    on_asleep(|world| {
        world.port.moves = PortMoves::Rests;
        world.arbiter.woke(due(1, 70_000));
        world.run(due(1, 70_000));
        assert_eq!(world.take(), [NULL_HOME]);
    });
    on_sleepy(Wakes::EachDtim, NOTHING, |world| {
        world.advance();
        world.switches.on(Switch::RefuseMove);
        world.advance();
        assert_eq!(world.take(), [NULL_AWAY, NULL_HOME]);
    });
}

/// A word that nobody acknowledged may have been heard: the station says that it is home, and does not try again before
/// another beacon.
#[test]
fn a_word_that_was_not_heard_is_taken_back() {
    on_sleepy(Wakes::EachDtim, NOTHING, |world| {
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world.advance();
        assert_eq!(world.take(), [NULL_AWAY, NULL_HOME]);
        world.run(due(1, 102_000));
        assert!(world.take().is_empty() && world.idles.is_none());
        comes(world, 2, NOTHING);
        world.advance();
        assert_eq!(world.take(), [NULL_AWAY]);
    });
}

/// A scan in the middle of a sleep goes behind the word that the station is home; a farewell goes at once.
#[test]
fn what_the_station_itself_wants_ends_its_sleep() {
    on_asleep(|world| {
        let now = due(1, 80_000);
        world.command(now, 3, StaCommand::BackgroundScan).unwrap();
        world.run(now);
        assert_eq!(world.take(), [NULL_HOME, Seen::Wakes, NULL_AWAY]);
        world.advance();
        assert!(world.take().contains(&Seen::Retune(1)), "the visit goes");
    });
    on_asleep(|world| {
        let now = due(1, 80_000);
        world.command(now, 3, StaCommand::Disconnect).unwrap();
        world.run(now);
        let seen = world.take();
        assert!(!seen.contains(&NULL_HOME) && !seen.contains(&NULL_AWAY));
        assert!(seen.contains(&Seen::Wakes), "{seen:?}");
        assert!(!world.station.is_connected());
        assert_eq!(world.deauthentications.len(), 1);
    });
}

/// Once a listen interval, of ten beacons here, the station wakes: for the last DTIM within it.
#[test]
fn a_listen_interval_ends_at_a_dtim() {
    let third = Says {
        count: 1,
        period: 3,
        ..NOTHING
    };
    on_sleepy(Wakes::EachListenInterval, third, |world| {
        world.advance();
        world.advance();
        let seen = world.take();
        let [word, Seen::Sleeps(back)] = &seen[..] else {
            panic!("it sleeps: {seen:?}");
        };
        assert_eq!(*word, NULL_AWAY);
        // Beacon 1 is one before a DTIM: 2, 5, 8 and 11 are.
        let beacon = 11 * INTERVAL;
        let parts = (beacon - INTERVAL - 55_000) / 5_000;
        assert_eq!(*back, beacon - AHEAD - parts);
    });
}

/// An access point that keeps a silent station for 1.024 s, and a DTIM each tenth beacon or a listen interval of ten: the
/// station says its word again within each half of that time, and sleeps between two of them.
#[test]
fn a_short_idle_period_is_met_by_a_word_and_a_sleep_in_turn() {
    use oer_protocols_ieee80211_wire::management::{KeepAlive, MaxIdlePeriod};
    for wakes in [Wakes::EachDtim, Wakes::EachListenInterval] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.station.config.power_save = sleepy(wakes);
            let State::Associated(associated) = &mut world.station.state else {
                panic!("it is connected");
            };
            associated.member.peer.associated.max_idle = Some(MaxIdlePeriod::new(
                core::num::NonZeroU16::MIN,
                KeepAlive::Any,
            ));
            let says = |number: u64| Says {
                count: ((20 - number % 10) % 10) as u8,
                period: 10,
                ..NOTHING
            };
            comes(&mut world, 1, says(1));
            let mut seen = Vec::new();
            // Each beacon is heard by a radio that is awake.
            for number in 2..60 {
                while world.next() < due(number, 0) {
                    world.advance();
                }
                if !matches!(world.port.moves, PortMoves::Asleep(_)) {
                    comes(&mut world, number, says(number));
                }
                seen.extend(world.take());
            }
            let words = seen.iter().enumerate();
            let words: Vec<_> = words.filter(|(_, seen)| **seen == NULL_AWAY).collect();
            assert!((11..=14).contains(&words.len()), "{wakes:?} {seen:?}");
            for two in words.windows(2) {
                let between = &seen[two[0].0..two[1].0];
                assert!(between.iter().any(|seen| matches!(seen, Seen::Sleeps(_))));
            }
            assert!(!seen.contains(&NULL_HOME) && world.losses.missed.is_empty());
        });
    }
}
