//! An access point that is not heard any more.

use super::*;
use crate::link_monitor::tests::POLICY as WATCH;

/// A connected station that watches its access point, from 31 ms on or so.
fn watching<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.station.config.link = WATCH;
    let mut world = connect_open_world(world);
    world.take();
    world
}

/// The Probe Requests of `frames`: whom each asks.
fn probes(frames: &[Vec<u8>]) -> Vec<[u8; 6]> {
    let probes = frames.iter().filter(|frame| frame[0] == 0x40);
    probes
        .map(|frame| {
            // The network is named to a hidden one's sake, and the BSSID is as the receiver.
            assert_eq!(frame[4..10], frame[16..22]);
            assert_eq!(frame[24..26], [0, SSID.len() as u8]);
            assert_eq!(&frame[26..26 + SSID.len()], SSID);
            frame[4..10].try_into().unwrap()
        })
        .collect()
}

/// A Probe Response of the access point's to `receiver`.
fn answer(receiver: [u8; 6]) -> Vec<u8> {
    let mut frame = beacon().to_vec();
    frame[0] = 0x50;
    frame[4..10].copy_from_slice(&receiver);
    frame
}

/// Behind the silence it is asked for five times, and then the link is over: the station says so to
/// the access point, which may hear it all the same, and to the application.
#[test]
fn a_silent_access_point_ends_the_link() {
    installed(|mint| {
        let mut world = watching(mint);
        let (before, since) = (world.frames.len(), at(1_000));
        world.receive(since, &beacon());
        let mut now = since;
        while world.station.is_connected() {
            now = world.advance();
        }
        let (all, one) = ([0xff; 6], BSSID);
        assert_eq!(probes(&world.frames[before..]), [one, one, one, all, all]);
        assert_eq!(now, at(1_000 + 6_000 + 5 * 500));
        assert_eq!(world.deauthentications, [ReasonCode::INACTIVITY]);
        let lost = StaNotice::Disconnected(StaDisconnectReason::Lost);
        assert!(world.take().contains(&Seen::Notify(lost)));
        assert!(matches!(world.station.state, State::Idle));
    });
}

/// A beacon and an answer of its own say that it is there. Another network's say nothing, nor does an
/// answer in the name of another.
#[test]
fn an_access_point_that_is_heard_is_not_lost() {
    let mut other = answer(LOCAL);
    other[16..22].copy_from_slice(&[2, 9, 9, 9, 9, 9]);
    for (heard, stays) in [
        (beacon().to_vec(), true),
        (answer(LOCAL), true),
        (other, false),
    ] {
        installed(|mint| {
            let mut world = watching(mint);
            world.receive(at(1_000), &beacon());
            while world.next() < at(9_400) {
                world.advance();
            }
            world.receive(at(9_400), &heard);
            world.input(at(9_600), StaInput::Tick);
            world.run(at(9_600));
            assert_eq!(world.station.is_connected(), stays);
            if stays {
                assert_eq!(world.station.poll_deadline(), Some(at(9_400 + 3_000)));
            }
        });
    }
}

/// A probe that is due while a frame of the station's is out waits for its end, and asks for no turn
/// meanwhile.
#[test]
fn a_probe_waits_for_the_frame_before_it() {
    installed(|mint| {
        let mut world = watching(mint);
        world.receive(at(1_000), &beacon());
        let State::Connected(connected) = &mut world.station.state else {
            panic!("it is connected");
        };
        connected.transmission = Transmission::Busy;
        let before = world.frames.len();
        world.input(at(7_000), StaInput::Tick);
        world.run(at(7_000));
        assert_eq!(world.frames.len(), before);
        assert_eq!(world.station.poll_deadline(), None);
        let State::Connected(connected) = &mut world.station.state else {
            panic!("it is connected");
        };
        connected.transmission = Transmission::Free;
        world.run(at(7_100));
        assert_eq!(probes(&world.frames[before..]), [BSSID]);
        assert_eq!(world.station.poll_deadline(), Some(at(7_600)));
    });
}

/// Beside an access point of ours the arbiter hears of the loss: behind its time it stops that access
/// point, so that the station has the radio alone, and starts it again as a connect finds nothing.
#[test]
fn the_arbiter_hears_that_the_access_point_is_lost_and_not_found() {
    installed(|mint| {
        let mut world = watching(mint);
        let runs = |now| AccessPointFact::Running {
            channel: channel(6),
            next_tbtt: now,
            beacon_interval: oer_protocols_ieee80211_wire::tsf::BeaconInterval::new(
                oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
            )
            .unwrap(),
        };
        world.arbiter.want_access_point();
        world.arbiter.access_point(runs(at(100)));
        world.receive(at(1_000), &beacon());
        while world.station.is_connected() {
            world.advance();
        }
        let lost = at(9_500);
        world.take();
        let due = world.arbiter.poll_deadline();
        assert_eq!(due, Some(lost.saturating_add(Duration::from_secs(30))));
        world.run(due.unwrap());
        let stop = Seen::AccessPoint(AccessPointCommand::Stop);
        assert!(world.take().contains(&stop));
        world.arbiter.access_point(AccessPointFact::Stopped);
        let from = at(40_000);
        world.command(from, 2, StaCommand::Connect).unwrap();
        world.run(from);
        let mut seen = world.take();
        for _ in 0..8 {
            if !matches!(world.station.state, State::Idle) {
                world.advance();
                seen.extend(world.take());
            }
        }
        let scan = ScanCoverage::Complete;
        let not_found = StaNotice::Disconnected(StaDisconnectReason::NotFound { scan });
        assert!(seen.contains(&Seen::Notify(not_found)), "{seen:?}");
        let start = AccessPointCommand::Start(channel(6));
        assert!(seen.contains(&Seen::AccessPoint(start)), "{seen:?}");
    });
}
