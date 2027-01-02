//! An access point that is not heard any more.

use super::*;
use crate::link_monitor::tests::POLICY as WATCH;

/// A connected station that watches its access point, from 31 ms on or so.
pub(super) fn watching<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.station.config.policy = waits(WATCH);
    let mut world = connect_open_world(world);
    world.take();
    world
}

/// The Probe Requests of `frames`: whom each asks.
pub(super) fn probes(frames: &[Vec<u8>]) -> Vec<[u8; 6]> {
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
        let State::Associated(Associated {
            link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
            ..
        }) = &mut world.station.state
        else {
            panic!("it is connected");
        };
        connected.transmission = Transmission::Busy;
        let before = world.frames.len();
        world.input(at(7_000), StaInput::Tick);
        world.run(at(7_000));
        assert_eq!(world.frames.len(), before);
        assert_eq!(world.station.poll_deadline(), None);
        let State::Associated(Associated {
            link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
            ..
        }) = &mut world.station.state
        else {
            panic!("it is connected");
        };
        connected.transmission = Transmission::Free;
        world.run(at(7_100));
        assert_eq!(probes(&world.frames[before..]), [BSSID]);
        assert_eq!(world.station.poll_deadline(), Some(at(7_600)));
    });
}

/// A station whose access point on channel 6 is lost at 9.5 s, beside one of ours there.
fn lost_beside_ours<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let mut world = watching(mint);
    world.arbiter.want_access_point(at(0), channel(6));
    world.arbiter.access_point(ours(100));
    world.receive(at(1_000), &beacon());
    while world.station.is_connected() {
        world.advance();
    }
    world.take();
    world
}

/// Our access point runs on channel 6, its next target time at `next`.
pub(super) fn ours(next: u32) -> AccessPointFact<Ours> {
    AccessPointFact::Running {
        next_tbtt: at(next),
    }
}

const STOP: Seen = Seen::Stop;

/// The application does not connect again: our access point runs on, and nothing is waited for.
#[test]
fn our_access_point_runs_on_beside_a_station_that_does_not_connect_again() {
    installed(|mint| {
        let mut world = lost_beside_ours(mint);
        assert_eq!(world.arbiter.poll_deadline(), None);
        for now in [at(39_500), at(3_600_000)] {
            world.run(now);
            assert_eq!(world.take(), []);
        }
    });
}

/// A connect behind the policy's time stops our access point, whose stop takes a second here. The scan
/// begins on the last link's channel, which is that access point's too and needs no move; the other
/// waits for the stop. Each is listened to all the same, and as nothing is found the access point starts again.
#[test]
fn a_connect_long_behind_the_loss_has_the_radio_alone() {
    installed(|mint| {
        let mut world = lost_beside_ours(mint);
        let built = world.losses.built;
        world.command(at(40_000), 2, StaCommand::Connect).unwrap();
        world.run(at(40_000));
        let probe = Seen::Transmit {
            subtype: 0x0040,
            on: 6,
        };
        assert_eq!(world.take(), [STOP, Seen::Configure("scan"), probe]);
        world.advance();
        let waits = (world.station.poll_deadline(), world.arbiter.poll_deadline());
        assert_eq!(waits, (None, None), "its stop is waited for");
        world.arbiter.access_point(AccessPointFact::Stopped);
        world.run(at(41_000));
        let mut seen = world.take();
        let from = at(41_000);
        let mut now = from;
        while !matches!(world.station.state, State::Idle) {
            now = world.advance();
            seen.extend(world.take());
        }
        world.run(now);
        seen.extend(world.take());
        // The other channel, 10 ms, and a probe on each.
        assert!(now >= from.saturating_add(Duration::from_millis(10)));
        assert_eq!(world.losses.built, built + 2);
        let scan = ScanCoverage::Complete;
        let not_found = StaNotice::Disconnected(StaDisconnectReason::NotFound { scan });
        assert!(seen.contains(&Seen::Notify(not_found)), "{seen:?}");
        let start = Seen::Start(6);
        assert!(seen.contains(&start), "{seen:?}");
    });
}
