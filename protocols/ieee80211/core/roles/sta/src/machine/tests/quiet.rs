//! A network that has its stations silent (IEEE Std 802.11-2024, 11.8.3), over whole links.

use super::beacons::{OLD, message3, protected};
use super::lost::probes;
use super::management::associated;
use super::*;
use crate::link_monitor::tests::POLICY as WATCH;

const TU: u64 = 1_024;

/// The beacon at `tsf` of a network that manages the spectrum, with these Quiet elements.
fn saying(tsf: u64, quiets: &[[u8; 6]]) -> Vec<u8> {
    let mut frame = beacon().to_vec();
    frame[24..32].copy_from_slice(&tsf.to_le_bytes());
    frame[35] |= 1;
    for quiet in quiets {
        frame.extend([40, 6]);
        frame.extend(quiet);
    }
    frame
}

/// The element of one interval of `lasts` TU behind the next beacon's time.
const fn once(lasts: u16) -> [u8; 6] {
    let [low, high] = lasts.to_le_bytes();
    [1, 0, low, high, 0, 0]
}

/// A link to a network whose beacons are not protected.
fn open<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.station.config.policy = waits(WATCH);
    super::he_join::join(&mut world, 0, 1, &saying(0, &[]));
    world.receive(at(31), &open_association_response());
    assert!(world.station.is_connected());
    world.take();
    world
}

/// The same whose beacons are. Its next one has the number 10.
fn proven<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let (mut world, ptk, _) = associated(mint);
    world.station.config.policy = waits(WATCH);
    world.receive(at(33), &message3(&ptk, 2, OLD, 9));
    let State::Associated(associated) = &mut world.station.state else {
        panic!("it is linked");
    };
    associated.member.spectrum.managed = true;
    world.take();
    world
}

/// The silences that the engine was told of.
fn told(seen: &[Seen]) -> Vec<Option<(u64, u64)>> {
    let word = |seen: &Seen| match seen {
        Seen::Quiet(quiet) => Some(*quiet),
        _ => None,
    };
    seen.iter().filter_map(word).collect()
}

fn air(seen: &[Seen]) -> Vec<AirStands> {
    let word = |seen: &Seen| match seen {
        Seen::Notify(StaNotice::Air(air)) => Some(*air),
        _ => None,
    };
    seen.iter().filter_map(word).collect()
}

fn micros(now: Instant) -> u64 {
    now.as_micros()
}

/// The engine is told of the next interval as a beacon says it, on the station's own clock, and that there is
/// none as the next beacon says so. A network that does not manage the spectrum has said nothing.
#[test]
fn the_engine_hears_of_the_next_interval() {
    installed(|mint| {
        let mut world = open(mint);
        let heard = micros(at(100));
        // 3 TU behind its own time.
        world.receive(at(100), &saying(103 * TU, &[once(20)]));
        let begins = heard + 97 * TU;
        let silence = Some((begins - TU, begins + 21 * TU));
        assert_eq!(told(&world.take()), [silence]);
        world.receive(at(150), &saying(103 * TU + 50_000, &[once(20)]));
        assert_eq!(told(&world.take()), [] as [Option<(u64, u64)>; 0]);
        world.receive(at(160), &saying(103 * TU + 60_000, &[]));
        assert_eq!(told(&world.take()), [None]);
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        world.receive(at(100), &saying(0, &[once(20)]));
        assert_eq!(told(&world.take()), [] as [Option<(u64, u64)>; 0]);
    });
}

/// Each beacon says the interval behind the next one alone, as one of a count of one does, and is heard before the
/// one that the last beacon said: the station is silent in every one of them.
#[test]
fn each_interval_of_a_network_that_says_one_at_a_time_is_kept() {
    installed(|mint| {
        let mut world = open(mint);
        let first = micros(at(100));
        let mut silent = 0;
        for beacon in 0..10_u64 {
            let now = first + beacon * 100 * TU;
            world.receive(
                Instant::from_micros(now),
                &saying(beacon * 100 * TU, &[[1, 0, 40, 0, 20, 0]]),
            );
            while micros(world.next()) < now + 100 * TU {
                let now = micros(world.advance());
                let State::Associated(associated) = &mut world.station.state else {
                    panic!("it is linked");
                };
                let Now::Up(_, up) = associated.now() else {
                    panic!("it is up");
                };
                if up.connected.quiets.runs() {
                    assert_eq!(now, first + beacon * 100 * TU + 19 * TU);
                    silent += 1;
                }
            }
        }
        assert_eq!(silent, 9, "of each but the first, which no beacon said");
    });
}

/// A row of intervals goes on by itself where the beacons between them are not heard.
#[test]
fn a_row_of_intervals_goes_on_without_a_beacon() {
    installed(|mint| {
        let mut world = open(mint);
        world.receive(at(100), &saying(0, &[[1, 2, 10, 0, 50, 0]]));
        let mut begins = micros(at(100)) + 150 * TU;
        for _ in 0..4 {
            let silence = Some((begins - TU, begins + 11 * TU));
            assert_eq!(told(&world.take()), [silence]);
            assert_eq!(micros(world.advance()), begins - TU);
            assert_eq!(micros(world.advance()), begins + 11 * TU);
            begins += 200 * TU;
        }
    });
}

/// An open beacon keeps the station silent for 100 TU at the most, however often its elements say more, and no
/// application hears of it.
#[test]
fn an_open_beacon_silences_for_a_beacon_interval() {
    installed(|mint| {
        let mut world = open(mint);
        world.receive(at(100), &saying(0, &[once(u16::MAX)]));
        let begins = micros(at(100)) + 100 * TU;
        let silence = Some((begins - TU, begins + 101 * TU));
        let seen = world.take();
        assert_eq!(told(&seen), [silence]);
        world.advance();
        assert_eq!(micros(world.advance()), begins + 101 * TU);
        let seen = world.take();
        assert_eq!(told(&seen), [] as [Option<(u64, u64)>; 0], "it is over");
        assert_eq!(air(&seen), []);
    });
}

/// Protected beacons silence for as long as they say. The application hears that the link stands and until when
/// it waits; the link's watch counts nothing of it, and no probe goes.
#[test]
fn a_long_silence_is_told_and_ends_no_link() {
    installed(|mint| {
        let mut world = proven(mint);
        world.receive(at(100), &protected(&saying(0, &[once(20_000)]), OLD, 10));
        let begins = micros(at(100)) + 100 * TU;
        let over = begins + 20_001 * TU;
        assert_eq!(told(&world.take()), [Some((begins - TU, over))]);
        let sent = world.frames.len();
        assert_eq!(micros(world.advance()), begins - TU);
        let until = Instant::from_micros(over);
        assert_eq!(air(&world.take()), [AirStands::SilentUntil(until)]);
        assert!(20_000 * TU > 3 * WATCH.silence.get().as_micros());
        assert_eq!(world.advance(), until);
        assert_eq!(air(&world.take()), [AirStands::Open]);
        assert_eq!(world.frames.len(), sent);
        assert!(world.station.is_connected());
        // The access point is missed as long behind it as it would have been without it.
        let missed = micros(at(100)) + WATCH.silence.get().as_micros() + 20_002 * TU;
        assert_eq!(world.next().as_micros(), missed);
    });
}

/// The same interval as the watch already asks: what waits for an answer waits on behind it.
#[test]
fn a_probe_is_waited_for_behind_an_interval() {
    installed(|mint| {
        let mut world = open(mint);
        world.receive(at(100), &saying(0, &[[60, 0, 50, 0, 0, 0]]));
        let begins = micros(at(100)) + 6_000 * TU;
        // The silence of the access point ends before it: a probe goes, and then the interval begins.
        let asked = world.frames.len();
        while world.frames.len() == asked {
            world.advance();
        }
        assert_eq!(probes(&world.frames[asked..]), [BSSID]);
        // Its answer is waited for over the interval, which lasts 52 TU.
        let waits = micros(at(100 + 6_000 + 500));
        assert!((begins - TU..waits).contains(&(begins + 51 * TU)));
        let mut now = 0;
        while world.frames.len() == asked + 1 {
            now = micros(world.advance());
        }
        assert_eq!(now, waits + 52 * TU);
        assert!(world.station.is_connected());
    });
}

/// An interval that begins as the station is away to scan holds nothing of the visit: the probe goes, and the
/// station comes back. Its word that it is back, and what is next of the scan at home, wait for the end.
#[test]
fn an_interval_over_a_visit_holds_what_goes_at_home() {
    installed(|mint| {
        let mut world = open(mint);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        // The beacon says so as the station is about to leave, at 50 ms for 12 ms.
        world.receive(at(41), &saying(85 * TU, &[once(90)]));
        world.take();
        let completed = world.completed.len();
        let begins = micros(at(41)) + 14 * TU;
        let over = begins + 92 * TU;
        let transmits = |seen: Vec<Seen>| -> Vec<(u16, u8)> {
            let sent = |seen| match seen {
                Seen::Transmit { subtype, on } => Some((subtype, on)),
                _ => None,
            };
            seen.into_iter().filter_map(sent).collect()
        };
        let (mut within, mut back) = (Vec::new(), false);
        loop {
            let now = micros(world.advance());
            let seen = world.take();
            if now >= over {
                // Home, and then the network's own channel is probed.
                assert_eq!(transmits(seen), [(NULL_ACTIVE, 6), (0x0040, 6)]);
                break;
            }
            back |= now >= begins && seen.contains(&Seen::Retune(6));
            within.extend(
                transmits(seen)
                    .into_iter()
                    .map(|(_, on)| (now >= begins, on)),
            );
        }
        assert!(back, "it came home within the interval");
        assert!(!within.contains(&(true, 6)), "{within:?}");
        while world.completed.len() == completed {
            world.advance();
        }
        assert_eq!(
            world.completed.last().unwrap().outcome,
            StaCommandOutcome::BackgroundScan { interrupted: None }
        );
    });
}

/// A network that goes to another channel has said nothing of that one.
#[test]
fn another_channel_has_no_interval_of_the_last() {
    installed(|mint| {
        let mut world = open(mint);
        let mut frame = saying(0, &[once(90)]);
        frame.extend([37, 3, 0, 1, 1]);
        world.receive(at(100), &frame);
        world.take();
        let mut seen = Vec::new();
        while !seen.contains(&Seen::Retune(1)) {
            world.advance();
            seen.extend(world.take());
        }
        world.run(at(100).saturating_add(Duration::from_micros(150 * TU)));
        seen.extend(world.take());
        assert_eq!(told(&seen), [None]);
    });
}
