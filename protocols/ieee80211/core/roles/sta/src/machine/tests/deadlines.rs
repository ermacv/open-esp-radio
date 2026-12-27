use super::renewal::open_message1;
use super::*;

fn assert_scan_overflow(world: &mut World<'_>, now: Instant) {
    assert_eq!(
        world.completed,
        [ObservedCommandTerminal {
            request: ObservedRequest::new(401, StaCommand::BackgroundScan),
            outcome: StaCommandOutcome::BackgroundScan {
                interrupted: Some(BackgroundScanEnd::DeadlineOverflow),
            },
        }]
    );
    assert!(world.station.is_connected());
    assert!(
        world
            .link
            .as_ref()
            .is_some_and(|link| link.carrying == Carrying::Carrying)
    );
    assert_eq!(world.arbiter.channel(), Some(channel(6)));
    assert!(world.station.absence.is_home());
    assert!(matches!(world.station.lease, LeaseRight::Stays(_)));
    assert!(world.deadline().is_none());
    assert!(poll!(world, now).is_none());
    assert!(world.arbiter.poll_action(now).is_none());
    assert!(
        world.frames.is_empty(),
        "failed dwell sends no probe or deauthentication"
    );
    // A subsequent, representable operation really runs on the retained lease.
    world.completed.clear();
    world.station.config.dwell = Duration::from_micros(1);
    world.command(now, 402, StaCommand::BackgroundScan).unwrap();
    world.run(now);
    assert!(world.frames.iter().any(|frame| frame[0] == 0x40));
    world.advance();
    assert_eq!(
        world.completed,
        [ObservedCommandTerminal {
            request: ObservedRequest::new(402, StaCommand::BackgroundScan),
            outcome: StaCommandOutcome::BackgroundScan { interrupted: None },
        }]
    );
    assert!(
        world
            .link
            .as_ref()
            .is_some_and(|link| link.carrying == Carrying::Carrying)
    );
}

#[test]
fn background_overflow_before_configuration_has_no_effect_and_keeps_the_link() {
    for delayed_poll in [false, true] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.station.config.channels =
                heapless::Vec::from_slice(&[scanned(channel(6))]).unwrap();
            world.completed.clear();
            world.frames.clear();
            world.take();
            let late = Instant::from_micros(u64::MAX - 2);
            world
                .command(
                    if delayed_poll { at(50) } else { late },
                    401,
                    StaCommand::BackgroundScan,
                )
                .unwrap();
            world.run(late);
            assert!(
                world.take().is_empty(),
                "no receive, channel or wire effects before refusal"
            );
            assert_scan_overflow(&mut world, late);
        });
    }
}

#[test]
fn delayed_widen_terminal_overflow_restores_receive_before_scan_terminal() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.station.config.channels = heapless::Vec::from_slice(&[scanned(channel(6))]).unwrap();
        world.completed.clear();
        world.frames.clear();
        world.take();
        world.switches.on(Switch::HoldConfigured);
        world
            .command(at(50), 401, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(50));
        assert_eq!(world.take(), [Seen::Configure("bss+scan")]);
        let late = Instant::from_micros(u64::MAX - 2);
        assert!(world.switches.take(Switch::Configuring));
        world.input(late, configured());
        world.run(late);
        assert_eq!(world.take(), [Seen::Configure("bss")]);
        assert!(
            world.completed.is_empty(),
            "cleanup still owns the accepted request"
        );
        assert!(world.deadline().is_none());
        assert!(world.switches.take(Switch::Configuring));
        world.input(late, configured());
        world.switches.off(Switch::HoldConfigured);
        world.run(late);
        assert_scan_overflow(&mut world, late);
    });
}

#[test]
fn late_authentication_terminal_overflow_finishes_connect_once_with_all_credits() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 403, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &beacon());
        // Enter join and complete the first Authentication transmission.
        world.advance();
        // The fixture normally completes each frame in the same step; arrange
        // the delayed terminal using the real published context and owners.
        let late = Instant::from_micros(u64::MAX - 2);
        // Expire attempt 1, allowing attempt 2 to publish at this finite time.
        let deadline = world.station.poll_deadline().unwrap();
        world.input(deadline, StaInput::Tick);
        let transmit = given!(world, deadline, "the second attempt");
        world.transmitted(transmit);
        world.frames.clear();
        world.take();
        world.end_transmissions(late);
        world.run(late);
        assert_eq!(
            world.completed,
            [ObservedCommandTerminal {
                request: ObservedRequest::new(403, StaCommand::Connect),
                outcome: StaCommandOutcome::ConnectFailed(StaDisconnectReason::DeadlineOverflow),
            }]
        );
        assert_eq!(
            world.take(),
            [
                Seen::Configure("off"),
                Seen::Notify(StaNotice::Disconnected(
                    StaDisconnectReason::DeadlineOverflow
                ))
            ]
        );
        assert!(world.frames.is_empty());
        assert!(matches!(world.station.lease, LeaseRight::Home(_)));
        assert!(poll!(world, late).is_none());
        assert!(world.deadline().is_none());
    });
}

#[test]
fn handshake_deadline_overflow_finishes_connect_without_sending_eapol() {
    for message1 in [false, true] {
        installed(|mint| {
            let mut world = World::with_groups::<2>(mint, 3, personal());
            world.command(at(0), 404, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            world.receive(at(13), &wpa2_beacon());
            world.advance();
            world.answer_authentication(at(30), 0);
            let late = Instant::from_micros(u64::MAX - 2);
            if message1 {
                world.receive(at(31), &association_response(0));
                let frame = RsnTxFrame::<512>::message1(
                    oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
                    Eui48::new(LOCAL),
                    oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
                    ANONCE,
                )
                .unwrap();
                world.receive(late, &eapol_frame(frame.as_bytes()));
            } else {
                world.receive(late, &association_response(0));
            }
            assert_eq!(
                world.completed,
                [ObservedCommandTerminal {
                    request: ObservedRequest::new(404, StaCommand::Connect),
                    outcome: StaCommandOutcome::ConnectFailed(
                        StaDisconnectReason::DeadlineOverflow
                    ),
                }]
            );
            assert!(world.eapol.is_empty());
            assert!(matches!(world.station.state, State::Idle));
            assert!(matches!(world.station.lease, LeaseRight::Home(_)));
            assert!(world.no_keys());
            assert!(world.deadline().is_none());
            assert!(poll!(world, late).is_none());
        });
    }
}

/// The wait for Message 3 is one: a Message 1 that comes again, which anybody can send, is
/// answered and does not move its end.
#[test]
fn a_repeated_message1_does_not_move_the_handshakes_end() {
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let end = Some(at(6032));
        assert_eq!(world.station.poll_deadline(), end);
        for (now, counter) in [(2000, 2), (4000, u64::MAX), (6000, 1)] {
            let before = world.frames.len();
            let stranger = Nonce::new([0x44; 32]);
            world.receive(at(now), &open_message1(counter, stranger));
            assert_eq!(world.frames.len(), before + 1, "it is answered");
            assert_eq!(world.station.poll_deadline(), end);
        }
        world.input(at(6032), StaInput::Tick);
        assert!(matches!(world.station.state, State::Leave(_)));
    });
}

/// Each wait of a join goes by its own number of the application's policy.
#[test]
fn each_wait_of_a_join_is_its_own_number() {
    let ms = Duration::from_millis;
    installed(|mint| {
        let mut world = World::with_groups::<2>(mint, 3, personal());
        let mut values = crate::policy::tests::VALUES;
        values.authentication = ms(700);
        values.association.retry = ms(150);
        values.association.answer = ms(800);
        values.message1 = ms(900);
        values.message3 = ms(1_100);
        world.station.config.policy = StaPolicy::new(values).unwrap();
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &wpa2_beacon());
        let mut now = at(13);
        while !world.frames.iter().any(|frame| frame[0] == 0xb0) {
            now = world.advance();
        }
        // Its acknowledgement came at once.
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(700))));
        now = now.saturating_add(ms(1));
        world.answer_authentication(now, 0);
        world.run(now);
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(150))));
        let State::Join(Join {
            step: JoinStep::Associate(runtime, _),
            ..
        }) = &world.station.state
        else {
            panic!("the station associates");
        };
        let until = now.saturating_add(ms(800));
        assert_eq!(runtime.response_deadline(), until);
        now = now.saturating_add(ms(1));
        world.receive(now, &association_response(0));
        world.run(now);
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(900))));
        now = now.saturating_add(ms(1));
        world.receive(now, &open_message1(1, ANONCE));
        world.run(now);
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(1_100))));
    });
}
