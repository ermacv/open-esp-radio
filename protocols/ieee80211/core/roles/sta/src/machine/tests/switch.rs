//! The network goes to another channel.

use super::lost::{ours, watching};
use super::*;

/// The network's beacon on channel 6 with these elements behind its own.
fn saying(elements: &[u8]) -> Vec<u8> {
    let mut frame = beacon().to_vec();
    frame.extend_from_slice(elements);
    frame
}

/// A Channel Switch Announcement: this mode, channel and count.
const fn announcement(mode: u8, channel: u8, count: u8) -> [u8; 5] {
    [37, 3, mode, channel, count]
}

fn retuned(world: &mut World<'_>) -> Vec<Seen> {
    let mut seen = world.take();
    seen.retain(|seen| matches!(seen, Seen::Retune(_)));
    seen
}

/// Each beacon counts down to the switch. The port goes once, at the time that the first one named,
/// and the link goes on there: its next beacons are of the new channel.
#[test]
fn an_announced_switch_is_followed() {
    for count in [0, 3] {
        installed(|mint| {
            let mut world = connected_world(mint);
            // The interval of its beacons is 100 time units.
            let interval = Duration::from_micros(102_400);
            let first = at(100);
            let goes = first.saturating_add(interval.saturating_mul(u64::from(count)));
            for left in (0..=count).rev() {
                let now = first.saturating_add(interval.saturating_mul(u64::from(count - left)));
                if now < goes {
                    world.receive(now, &saying(&announcement(0, 1, left)));
                    assert_eq!(retuned(&mut world), [], "{left} beacons are left");
                }
            }
            if count == 0 {
                world.receive(goes, &saying(&announcement(0, 1, 0)));
            }
            world.run(goes);
            assert_eq!(retuned(&mut world), [Seen::Retune(1)]);
            assert!(world.station.is_connected());
            assert_eq!(world.port.on, channel(1));
            world.receive(goes.saturating_add(interval), &beacon_on(1));
            world.run(goes.saturating_add(interval));
            assert_eq!(retuned(&mut world), []);
            assert!(world.station.is_connected());
        });
    }
}

/// Our access point beside the station is told of the switch once.
#[test]
fn our_access_point_announces_the_switch_once() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.arbiter.want_access_point();
        world.arbiter.access_point(ours(100));
        world.run(at(90));
        world.take();
        for (now, left) in [(100, 5), (202, 4), (305, 3)] {
            world.receive(at(now), &saying(&announcement(1, 1, left)));
        }
        let said = world.take().into_iter().filter_map(|seen| match seen {
            Seen::Switch(target, mode) => Some((target, mode)),
            _ => None,
        });
        let mode =
            oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode::StopTransmitting;
        assert_eq!(said.collect::<Vec<_>>(), [(1, mode)]);
    });
}

/// A beacon that names another channel was sent there: the station goes after it, once.
#[test]
fn a_switch_that_was_not_announced_is_followed_too() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.receive(at(100), &beacon_on(1));
        world.receive(at(101), &beacon_on(1));
        assert_eq!(retuned(&mut world), [Seen::Retune(1)]);
        assert!(world.station.is_connected());
    });
}

/// Where the station may not go it stays, and no beacon ends the link by itself: the silence does. A
/// beacon from there is no sign that the network is here.
#[test]
fn a_network_that_goes_where_the_station_may_not_is_lost_by_its_silence() {
    for unannounced in [false, true] {
        installed(|mint| {
            let mut world = watching(mint);
            world.receive(at(1_000), &beacon());
            if unannounced {
                world.receive(at(3_000), &beacon_on(11));
            } else {
                world.receive(at(3_000), &saying(&announcement(0, 11, 1)));
            }
            assert_eq!(retuned(&mut world), []);
            assert!(world.station.is_connected());
            let mut now = at(3_000);
            while world.station.is_connected() {
                now = world.advance();
            }
            let heard = if unannounced { 1_000 } else { 3_000 };
            assert_eq!(now, at(heard + 6_000 + 5 * 500));
        });
    }
}

/// The same beside our access point, which stays where it is and is told nothing.
#[test]
fn our_access_point_stays_as_a_network_goes_where_the_station_may_not() {
    installed(|mint| {
        let mut world = watching(mint);
        world.arbiter.access_point(ours(100));
        world.receive(at(1_000), &saying(&announcement(0, 11, 1)));
        while world.station.is_connected() {
            world.advance();
        }
        let of_ours = |seen: &Seen| {
            matches!(
                seen,
                Seen::Retune(_) | Seen::Switch(..) | Seen::Start(_) | Seen::Stop
            )
        };
        assert!(!world.take().iter().any(of_ours));
        assert_eq!(world.arbiter.channel(), Some(channel(6)));
    });
}

/// An announcement that says nothing sound is none.
#[test]
fn an_unsound_announcement_changes_nothing() {
    installed(|mint| {
        let mut world = connected_world(mint);
        for elements in [
            &announcement(7, 1, 1)[..],
            &[37, 2, 0, 1],
            &announcement(0, 0, 1),
        ] {
            world.receive(at(100), &saying(elements));
        }
        world.run(at(400));
        assert_eq!(retuned(&mut world), []);
        assert!(world.station.is_connected());
    });
}
