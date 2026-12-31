//! The network goes to another channel.

use super::lost::{ours, watching};
use super::management::{
    GROUP_EXTENDED_SWITCH, GROUP_SWITCH, connected as protected, is_sa_query_request,
    plain_disconnect, wire,
};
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
        world.arbiter.want_access_point(at(0), channel(6));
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

/// What the station sent, whatever it was, and its words of a silence.
fn said(seen: &[Seen]) -> Vec<&Seen> {
    let of_ours = |seen: &&Seen| {
        matches!(
            seen,
            Seen::Transmit { .. } | Seen::Rests | Seen::RestOver | Seen::Retune(_)
        )
    };
    seen.iter().filter(of_ours).collect()
}

/// Where the network asks for silence the engine is told so once, and of its end at the time that was
/// announced. A scan that is asked for meanwhile waits, on the new channel too, until the access point
/// is heard there. A beacon from the old channel that is read late is no sign of it.
#[test]
fn a_station_rests_until_the_switch_and_until_it_hears_its_network_there() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let interval = Duration::from_micros(102_400);
        let goes = at(100).saturating_add(interval.saturating_mul(2));
        world.receive(at(100), &saying(&announcement(1, 1, 2)));
        assert_eq!(said(&world.take()), [&Seen::Rests]);
        world
            .command(at(110), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(110));
        let next = at(100).saturating_add(interval);
        world.receive(next, &saying(&announcement(1, 1, 1)));
        assert_eq!(said(&world.take()), [] as [&Seen; 0]);
        assert_eq!(world.next(), goes);
        world.run(goes);
        let seen = world.take();
        for word in [Seen::RestOver, Seen::Retune(1)] {
            assert_eq!(seen.iter().filter(|seen| **seen == word).count(), 1);
        }

        let later = goes.saturating_add(Duration::from_millis(5));
        world.receive_on(later, &beacon(), channel(6).channel());
        assert_eq!(said(&world.take()), [] as [&Seen; 0]);
        world.receive(goes.saturating_add(interval), &beacon_on(1));
        assert!(!said(&world.take()).is_empty(), "the scan goes on");
        assert!(world.station.is_connected());
    });
}

/// A network that asks for no silence is not kept waiting: there is none before the switch, and one
/// behind it all the same. An announcement of a switch at once leaves no time for one.
#[test]
fn a_switch_without_a_word_of_silence_has_one_behind_it_alone() {
    for (mode, count) in [(0, 2), (1, 0)] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.receive(at(100), &saying(&announcement(mode, 1, count)));
            let goes = at(100).saturating_add(Duration::from_micros(102_400 * u64::from(count)));
            world.run(goes);
            assert_eq!(said(&world.take()), [&Seen::Retune(1)]);
            world.command(goes, 3, StaCommand::BackgroundScan).unwrap();
            world.run(goes);
            assert_eq!(said(&world.take()), [] as [&Seen; 0]);
        });
    }
}

/// While the station may say nothing no probe goes, and an access point that is not heard is lost at the
/// time at which it is lost else.
#[test]
fn a_network_that_is_not_heard_on_its_new_channel_is_lost_without_a_probe() {
    installed(|mint| {
        let mut world = watching(mint);
        world.receive(at(1_000), &saying(&announcement(1, 1, 3)));
        let before = world.frames.len();
        let mut now = at(1_000);
        while world.station.is_connected() {
            now = world.advance();
        }
        assert_eq!(now, at(1_000 + 6_000 + 5 * 500));
        assert!(!world.frames[before..].iter().any(|frame| frame[0] == 0x40));
    });
}

/// Another announcement takes the place of the last, its time too: the engine is told of one end.
#[test]
fn a_later_announcement_has_the_silence_end_by_its_own_time() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.receive(at(100), &saying(&announcement(1, 1, 9)));
        world.receive(at(110), &saying(&announcement(1, 6, 1)));
        let end = at(110).saturating_add(Duration::from_micros(102_400));
        world.run(end);
        let seen = world.take();
        let words: Vec<_> = seen
            .iter()
            .filter(|seen| matches!(seen, Seen::Rests | Seen::RestOver))
            .collect();
        assert_eq!(words, [&Seen::Rests, &Seen::RestOver]);
    });
}

/// How many SA Query Requests went since `before`.
fn asked(world: &World<'_>, before: usize) -> usize {
    let frames = world.frames[before..].iter();
    frames.filter(|frame| is_sa_query_request(frame)).count()
}

/// An announcement of silence that names the present channel, and an unprotected Deauthentication behind
/// it, both forged: the station cannot ask its access point, so no time runs in which that does not
/// answer. It asks as the silence is over, once for however many of them, and the link stands.
#[test]
fn a_forged_silence_and_a_forged_farewell_end_no_protected_link() {
    installed(|mint| {
        let (mut world, _, _) = protected(mint);
        world.receive(at(100), &saying(&announcement(1, 6, 30)));
        let end = at(100).saturating_add(Duration::from_micros(30 * 102_400));
        let before = world.frames.len();
        for now in [110, 500, 2_000] {
            world.receive(at(now), &plain_disconnect(0xc0, 7));
        }
        while world.next() < end {
            world.advance();
        }
        assert_eq!(asked(&world, before), 0);
        assert!(world.station.is_connected());
        world.run(end);
        let heard = end.saturating_add(Duration::from_millis(100));
        world.receive(heard, &beacon());
        assert_eq!(asked(&world, before), 1);
        assert!(world.station.is_connected());
        // From its beginning on it has the time that it has else.
        let begun = world.next();
        let mut now = begun;
        while world.station.is_connected() {
            now = world.advance();
        }
        let since = now.saturating_duration_since(end);
        assert!(since >= Duration::from_millis(1_024), "{since:?}");
        assert!(since <= Duration::from_millis(1_124), "{since:?}");
    });
}

/// A procedure that runs as a silence begins goes on from its end with the time that was left.
#[test]
fn a_query_that_runs_rests_with_the_station() {
    installed(|mint| {
        let (mut world, _, _) = protected(mint);
        let before = world.frames.len();
        world.receive(at(50), &plain_disconnect(0xc0, 7));
        world.receive(at(150), &saying(&announcement(1, 6, 30)));
        assert_eq!(asked(&world, before), 1);
        let silence = Duration::from_micros(30 * 102_400);
        let end = at(150).saturating_add(silence);
        while world.next() < end {
            world.advance();
        }
        assert_eq!(asked(&world, before), 1);
        let mut now = end;
        while world.station.is_connected() {
            now = world.advance();
            // The network is heard, and answers nothing.
            world.receive(now, &beacon());
        }
        assert_eq!(now, at(50 + 1_024).saturating_add(silence));
        assert_eq!(asked(&world, before), 6);
    });
}

/// An answer to a Request that went before the silence ends the procedure in it.
#[test]
fn an_answer_in_a_silence_ends_the_query() {
    installed(|mint| {
        let (mut world, _, _) = protected(mint);
        world.receive(at(50), &plain_disconnect(0xc0, 7));
        let request = world.frames.last().unwrap().clone();
        world.receive(at(60), &saying(&announcement(1, 6, 3)));
        let answer = super::management::opened(0xd0, 11, &[8, 1, request[34], request[35]]);
        world.receive_verified(at(70), &answer);
        let before = world.frames.len();
        world.run(at(3_000));
        world.receive(at(3_100), &beacon());
        assert_eq!(asked(&world, before), 0);
        assert!(world.station.is_connected());
    });
}

/// An Action frame of the access point's to everybody, with this body.
pub(super) fn action(body: &[u8]) -> Vec<u8> {
    let mut frame = std::vec![0_u8; 24];
    frame[0] = 0xd0;
    frame[4..10].fill(0xff);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame.extend_from_slice(body);
    frame
}

/// The access point announces its switch in an Action frame too, by the interval of its beacons. Where
/// the link protects its management frames one that has to be protected and is not says nothing; a Public
/// one never is, and is as good as a beacon. A protected one is never taken in the open.
#[test]
fn a_switch_is_read_from_the_action_frames_too() {
    let plain = action(&[0, 4, 37, 3, 0, 1, 1]);
    let public = action(&[4, 4, 0, 81, 1, 1]);
    let dual = action(&[9, 4, 0, 81, 1, 1]);
    let (sealed, sealed_dual) = (wire(GROUP_SWITCH), wire(GROUP_EXTENDED_SWITCH));
    let mut forged = sealed.clone();
    *forged.last_mut().unwrap() ^= 1;
    for (frame, open, robust) in [
        (&plain, true, false),
        (&public, true, true),
        (&dual, false, false),
        (&sealed, true, true),
        (&sealed_dual, false, true),
        (&forged, true, false),
    ] {
        for (protects, taken) in [(false, open), (true, robust)] {
            installed(|mint| {
                let mut world = if protects {
                    protected(mint).0
                } else {
                    connected_world(mint)
                };
                world.receive(at(110), frame);
                world.run(at(110).saturating_add(Duration::from_micros(102_400)));
                let goes = if taken {
                    std::vec![Seen::Retune(1)]
                } else {
                    Vec::new()
                };
                assert_eq!(retuned(&mut world), goes, "{frame:x?} {protects}");
            });
        }
    }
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
