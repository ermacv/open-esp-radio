//! Which channels a connect visits, in which order, and where its scan ends.

use super::*;
use std::vec;

/// A beacon of the network's: on which channel, and how strong, when the port says it.
type Beacon = (u8, Option<i8>);

/// The level from which a candidate ends the scan in these tests.
const GOOD: ScanEnds = ScanEnds::AtACandidate {
    from: Dbm::new(-70),
};

/// Connect from `now` on beside the `beacons`, each heard as its channel is visited: the channels that
/// were visited, the one where the join asked for its Authentication, and when.
fn connects(
    world: &mut World<'_>,
    mut now: Instant,
    beacons: &[Beacon],
) -> (Vec<u8>, Option<u8>, Instant) {
    let mut visited = Vec::new();
    world.take();
    world.command(now, 1, StaCommand::Connect).unwrap();
    world.run(now);
    for _ in 0..100 {
        for seen in world.take() {
            match seen {
                Seen::Transmit {
                    subtype: 0x0040,
                    on,
                } => {
                    visited.push(on);
                    // The one on channel 1 answers an Authentication.
                    let bssid = if on == 1 { BSSID } else { [2, 0, 0, 0, 0, on] };
                    for (_, level) in beacons.iter().filter(|(channel, _)| *channel == on) {
                        let mut meta = RxMeta::unavailable(world.port.on.channel());
                        if let Some(level) = level {
                            meta.rssi_dbm = RxEvidence::HardwareObserved(Dbm::new(*level));
                        }
                        meta.noise_floor_dbm = RxEvidence::HardwareObserved(Dbm::new(-95));
                        let _ = world.deliver(now, &beacon_from(bssid, on), meta);
                        world.run(now);
                    }
                }
                Seen::Transmit {
                    subtype: 0x00b0,
                    on,
                } => return (visited, Some(on), now),
                Seen::Notify(StaNotice::Disconnected(_)) => return (visited, None, now),
                _ => {}
            }
        }
        now = world.advance();
    }
    panic!("the connect ends");
}

/// A world whose scans visit `channels` and end as `ends` says.
fn world<'id, const N: usize>(
    mint: Mint<'id, TestPools>,
    channels: [u8; N],
    ends: ScanEnds,
) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.station.config.channels = scans(channels.map(|number| scanned(channel(number))));
    world.station.config.scan_ends = ends;
    world
}

/// The first channel with a candidate at the level or above it is the last. One below it, or of a level
/// that nobody knows, ends nothing, and the strongest of all is joined then.
#[test]
fn a_scan_ends_behind_the_first_channel_with_a_good_candidate() {
    let all = vec![1, 6, 11];
    for (ends, beacons, visited, joined) in [
        (GOOD, [(1, Some(-70)), (6, Some(-40))], vec![1], 1),
        (GOOD, [(6, Some(-60)), (11, Some(-40))], vec![1, 6], 6),
        (GOOD, [(1, Some(-71)), (6, Some(-80))], all.clone(), 1),
        (GOOD, [(1, None), (11, Some(-71))], all.clone(), 11),
        (
            ScanEnds::BehindTheLast,
            [(1, Some(-40)), (6, Some(-60))],
            all.clone(),
            1,
        ),
    ] {
        installed(|mint| {
            let mut world = world(mint, [1, 6, 11], ends);
            let (seen, on, _) = connects(&mut world, at(0), &beacons);
            assert_eq!((seen, on), (visited, Some(joined)), "{ends:?} {beacons:?}");
        });
    }
}

/// The best of the channel is joined, not the first that was heard on it.
#[test]
fn the_best_of_the_last_channel_is_joined() {
    installed(|mint| {
        let mut world = world(mint, [1, 6], GOOD);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        for (last, level) in [(1, -65), (2, -45), (3, -55)] {
            world.rssi = level;
            world.receive(at(1), &beacon_from([2, 0, 0, 0, 0, last], 1));
        }
        world.advance();
        world.advance();
        let asked = world.frames.iter().find(|frame| frame[0] == 0xb0);
        assert_eq!(asked.unwrap()[4..10], [2, 0, 0, 0, 0, 2]);
    });
}

/// The scan behind a join that failed goes to the last channel, though the one that refused is good: so
/// another is found. Its link makes the next scan short again.
#[test]
fn the_scan_behind_a_failed_join_is_whole() {
    installed(|mint| {
        let mut world = world(mint, [1, 6], GOOD);
        let beacons = [(1, Some(-60)), (6, Some(-50))];
        let (visited, on, now) = connects(&mut world, at(0), &beacons);
        assert_eq!((visited, on), (vec![1], Some(1)));
        world.answer_authentication(now, 1);
        while !matches!(world.station.state, State::Idle) {
            world.advance();
        }
        let (visited, on, _) = connects(&mut world, at(5_000), &beacons);
        assert_eq!((visited, on), (vec![1, 6], Some(6)));
    });
}

/// The network's link was on channel 6: the next connect begins there and visits it once, and another
/// network's at the list's first.
#[test]
fn a_connect_begins_on_the_channel_of_the_last_link() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.station.config.channels = scans([1, 6, 11].map(|number| scanned(channel(number))));
        world.command(at(100), 2, StaCommand::Disconnect).unwrap();
        world.run(at(100));
        while !matches!(world.station.state, State::Idle) {
            world.advance();
        }
        let (visited, _, _) = connects(&mut world, at(5_000), &[]);
        assert_eq!(visited, [6, 1, 11]);
        // Another network was linked nowhere yet.
        world.joins.ssid = heapless::Vec::from_slice(b"another").unwrap();
        let (visited, _, _) = connects(&mut world, at(10_000), &[]);
        assert_eq!(visited, [1, 6, 11]);
    });
}

/// Beside an access point of ours on channel 1 a candidate elsewhere ends no scan, and one on its
/// channel does.
#[test]
fn beside_our_access_point_only_a_candidate_on_its_channel_ends_the_scan() {
    let beacon = |on| [(on, Some(-50))];
    for (channels, on, visited) in [
        ([1, 6, 11], 6, vec![1, 6, 11]),
        ([1, 6, 11], 1, vec![1]),
        ([6, 1, 11], 1, vec![6, 1]),
    ] {
        installed(|mint| {
            let mut world = world(mint, channels, GOOD);
            access_point_on_1(&mut world);
            let (seen, _, _) = connects(&mut world, at(0), &beacon(on));
            assert_eq!(seen, visited, "{channels:?} {on}");
        });
    }
}
