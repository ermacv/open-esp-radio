//! What a step is lent may give nothing, a frame may not be made, and a station may have no network:
//! each is an outcome.

use super::*;
use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;

fn why(world: &mut World<'_>) -> Vec<StaDisconnectReason> {
    let notices = world.take().into_iter().filter_map(|seen| match seen {
        Seen::Notify(StaNotice::Disconnected(reason)) => Some(reason),
        _ => None,
    });
    notices.collect()
}

/// The handshake draws its nonce as the access point takes the station. Without one, or with zeros, it
/// does not begin: the link ends by name, the access point is told, and no other draw is made.
#[test]
fn a_handshake_without_a_nonce_ends_by_name() {
    for gives in [Gives::Nothing, Gives::Zeros] {
        installed(|mint| {
            let mut world = World::with_groups::<2>(mint, 3, personal());
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            world.receive(at(13), &wpa2_beacon());
            world.advance();
            world.answer_authentication(at(30), 0);
            world.random.gives = gives;
            world.take();
            world.receive(at(31), &association_response(0));
            assert_eq!(
                why(&mut world),
                [StaDisconnectReason::NoRandom],
                "{gives:?}"
            );
            assert_eq!(world.deauthentications, [ReasonCode::UNSPECIFIED]);
            assert_eq!(world.random.draws, 1);
            assert!(world.no_keys());
            assert!(matches!(world.station.state, State::Idle));
        });
    }
}

/// So a renewal of the key: the station has no answer to Message 1, and the link ends.
#[test]
fn a_renewal_without_a_nonce_ends_the_link_by_name() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.take();
        world.random.gives = Gives::Nothing;
        let draws = world.random.draws;
        world.receive_verified(at(50), &renewal::message1(3));
        assert_eq!(why(&mut world), [StaDisconnectReason::NoRandom]);
        assert_eq!(world.deauthentications, [ReasonCode::UNSPECIFIED]);
        assert_eq!(world.random.draws, draws + 1);
    });
}

/// A block that holds no frame. A scan listens without its probe, and an authentication that never goes
/// fails by its attempts: nothing is tried for ever.
#[test]
fn a_connect_whose_frames_are_not_made_fails_by_their_answers() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.block_of(0);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &beacon());
        world.advance();
        assert_eq!(why(&mut world), [StaDisconnectReason::AuthenticationFailed]);
        assert!(world.frames.is_empty());
        assert!(matches!(world.station.state, State::Idle));
    });
}

/// A connected station does not leave its network for a frame that is not made: an answer to a group key
/// that came is one that nobody heard, and the access point says its message again.
#[test]
fn a_link_stands_without_the_answers_that_are_not_made() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.block_of(0);
        world.completed.clear();
        let before = world.frames.len();
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        world.receive(at(51), &retry_message3(&ptk, 4, 0x99));
        world
            .command(at(52), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(52));
        while world.completed.is_empty() {
            world.advance();
        }
        // The scan went over its channels without a probe.
        assert_eq!(
            world.completed.last().map(|terminal| terminal.outcome),
            Some(StaCommandOutcome::BackgroundScan { interrupted: None })
        );
        assert!(world.station.is_connected());
        assert_eq!(why(&mut world), []);
        assert_eq!(world.frames.len(), before);
        // The block has room again, and the key goes before the next answer.
        world.new_block();
        world.receive_verified(at(900), &group_message1(&ptk, 5, 2));
        assert_eq!(world.frames.len(), before + 1);
        assert!(world.groups().iter().any(|(key_id, _)| *key_id == 2));
    });
}

/// A station without a network has no step to take. What comes is kept, no frame is its, and it ends and
/// begins its runs.
#[test]
fn a_station_without_a_network_takes_no_step() {
    installed(|mint| {
        let mut world = World::with_builder::<2>(mint, 3, build_station::<2, _>);
        world.input(at(0), StaInput::Tick);
        for frame in [beacon().to_vec(), eapol_frame(&[2, 3, 0, 0])] {
            assert!(world.deliver(at(1), &frame, meta()).is_err());
        }
        assert!(poll!(world, at(1)).is_none());
        assert_eq!(world.station.poll_deadline(), None);
        let refused = world.command(at(1), 7, StaCommand::Connect).unwrap_err();
        assert_eq!(refused.reason, CommandRefusal::NoProfile);
        world.arbiter.ends(ArbiterEnd::Stopped);
        let mut world = restarted(world);
        world.run(at(60));
        assert!(world.frames.is_empty());
        world
            .station
            .set_profile(test_profile(StaSecurity::Open))
            .unwrap();
        world.command(at(61), 8, StaCommand::Connect).unwrap();
    });
}
