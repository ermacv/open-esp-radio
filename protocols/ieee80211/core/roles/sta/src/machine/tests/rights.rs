//! What the station holds of the channel, over the arbiter itself: a refusal is one that the arbiter
//! gives, and an end one that it tells.

use super::*;
use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;
use oer_protocols_ieee80211_core_arbiter::coordinator::{ApFollowPolicy, ApUnservable};

/// What the arbiter owes, but for the radio: its notices go to the station, and a move that it orders
/// is over at once where `moves`.
fn notices(world: &mut World<'_>, now: Instant, moves: bool) {
    while let Some(action) = world.arbiter.poll_action(now) {
        match action {
            ArbiterAction::Station(notice) => world.input(now, StaInput::Arbiter(notice)),
            ArbiterAction::AccessPoint(_) => {}
            ArbiterAction::Move(order) if moves => {
                if let MoveOrder::Home { to, .. } = order {
                    world.port.on = to;
                }
                world.arbiter.moved(MoveDone::Moved);
            }
            ArbiterAction::Move(_) => {}
        }
    }
}

/// The connect ends as refused, and the station does not ask again: it disables reception, says so and
/// is idle.
fn refused(world: &mut World<'_>, now: Instant, refusal: Refusal) {
    let Some(StaAction::Command(StationCommand::Stop(_))) = poll!(world, now) else {
        panic!("a refused station disables reception before it reports");
    };
    assert!(poll!(world, now).is_none());
    world.input(now, stopped());
    let Some(StaAction::CommandCompleted(terminal)) = poll!(world, now) else {
        panic!("the connect ends");
    };
    let reason = StaDisconnectReason::Refused(refusal);
    assert_eq!(terminal.outcome, StaCommandOutcome::ConnectFailed(reason));
    assert!(matches!(
        poll!(world, now),
        Some(StaAction::Notify(StaNotice::Disconnected(why))) if why == reason
    ));
    assert!(poll!(world, now).is_none());
    assert!(matches!(world.station.lease, LeaseRight::Home(_)));
}

#[test]
fn without_a_run_a_connect_is_refused_once() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.arbiter.ends(ArbiterEnd::PortFailed);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        refused(&mut world, at(0), Refusal::NoRun);
    });
}

#[test]
fn where_the_access_point_may_not_follow_the_join_is_refused_once() {
    installed(|mint| {
        let policy = ArbiterPolicy {
            follow: ApFollowPolicy {
                bands: oer_portable_values_bounded::set::Set::EMPTY,
                unservable: ApUnservable::LeaveUpstream,
                ..ApFollowPolicy::DEFAULT
            },
            ..POLICY
        };
        let mut world = World::beside::<2>(mint, 3, policy, |config, resources| {
            let (mut station, credits) = build_station::<2>(config, resources);
            station
                .set_profile(test_profile(StaSecurity::Open))
                .unwrap();
            (station, credits)
        });
        access_point_on_1(&mut world);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.advance();
        world.receive(at(53), &beacon_on(6));
        while !matches!(world.station.state, State::Join(_) | State::Idle) {
            world.advance();
        }
        let refused = StaDisconnectReason::Refused(Refusal::Unservable);
        assert!(
            world
                .take()
                .contains(&Seen::Notify(StaNotice::Disconnected(refused)))
        );
        assert!(poll!(world, at(1_000)).is_none());
    });
}

/// The run ended and the station was not told yet: its scan asks for an absence once, and the notices
/// that are owed end the link and the scan with it. So also where the next run began meanwhile.
#[test]
fn an_absence_behind_the_end_of_the_run_waits_for_the_notice() {
    for began in [false, true] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.completed.clear();
            world
                .command(at(50), 42, StaCommand::BackgroundScan)
                .unwrap();
            world.arbiter.ends(ArbiterEnd::PortFailed);
            if began {
                world.arbiter.begins(channel(6));
            }
            for _ in 0..2 {
                assert!(poll!(world, at(50)).is_none());
            }
            assert!(world.station.absence.is_home());
            assert!(world.completed.is_empty());
            world.run(at(50));
            let lost = StaDisconnectReason::Arbiter(LeaveReason::PortFailed);
            assert_eq!(
                world.completed,
                [ObservedCommandTerminal {
                    request: ObservedRequest::new(42, StaCommand::BackgroundScan),
                    outcome: StaCommandOutcome::BackgroundScan {
                        interrupted: Some(BackgroundScanEnd::LinkEnded(lost))
                    },
                }]
            );
            assert!(matches!(world.station.state, State::Idle));
            assert!(matches!(world.station.lease, LeaseRight::Home(_)));
        });
    }
}

/// The port goes with the network to another channel and back before the station does anything: the
/// link stands, and its next absence is taken.
#[test]
fn a_link_stands_as_the_port_goes_there_and_back() {
    installed(|mint| {
        let mut world = connected_world(mint);
        for (now, to) in [(50, 11), (60, 6)] {
            world.arbiter.upstream(
                at(now),
                UpstreamFact::SwitchAnnounced {
                    target: channel(to),
                    mode: oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode::Continue,
                    at: at(now),
                },
            );
            notices(&mut world, at(now), true);
            assert_eq!(world.arbiter.channel(), Some(channel(to)));
        }
        world.run(at(61));
        assert!(world.station.is_connected());
        assert_eq!(world.port.on, channel(6));
        world
            .command(at(70), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(70));
        assert!(matches!(world.station.absence, AbsenceRight::Away(_)));
    });
}

/// The port goes with the stay to another channel before the link stands: the link is there with it.
#[test]
fn a_link_that_does_not_stand_yet_goes_along_with_the_port() {
    for confirming in [false, true] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            if confirming {
                world.switches.on(Switch::HoldTransmissions);
                world.receive(at(40), &retry_message3(&ptk, 3, 0x99));
            }
            world.arbiter.upstream(
                at(50),
                UpstreamFact::SwitchAnnounced {
                    target: channel(11),
                    mode: oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode::Continue,
                    at: at(50),
                },
            );
            notices(&mut world, at(50), true);
            let on = match &world.station.state {
                State::Handshake(handshake) if !confirming => handshake.channel,
                State::Connected(connected) if confirming && !connected.stands() => {
                    connected.channel
                }
                _ => panic!("the link does not stand yet"),
            };
            assert_eq!(on, channel(11));
        });
    }
}

/// A station that leaves gives an absence that did not begin back at once: it does not wait for its
/// beginning.
#[test]
fn a_leave_waits_for_no_absence_that_did_not_begin() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // The access point does not hear that the station goes, so the absence is not ready.
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        assert!(matches!(world.station.absence, AbsenceRight::Away(_)));
        world.take();
        world.command(at(41), 2, StaCommand::Disconnect).unwrap();
        world.run(at(41));
        assert_eq!(world.deauthentications, [ReasonCode::DEAUTH_LEAVING]);
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Requested
        ))));
        assert!(world.station.absence.is_home());
        assert!(matches!(world.station.lease, LeaseRight::Home(_)));
    });
}

/// The arbiter hears of the upstream as the station is connected, and that is behind the end of a first
/// Message 4.
#[test]
fn the_arbiter_hears_of_the_upstream_as_the_link_stands() {
    fn starts(world: &mut World<'_>, now: Instant) -> bool {
        world.run(now);
        world
            .take()
            .contains(&Seen::AccessPoint(AccessPointCommand::Start(channel(6))))
    }
    installed(|mint| {
        let mut world = connected_world(mint);
        world.arbiter.want_access_point();
        assert!(starts(&mut world, at(40)));
    });
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.arbiter.want_access_point();
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        assert!(!starts(&mut world, at(34)));
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(35));
        assert!(starts(&mut world, at(35)));
    });
}

/// How far the station is as it is finished.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum At {
    /// It asked for nothing.
    Idle,
    /// Its first visit is granted and was not told to have started.
    Granted,
    /// Its visit runs.
    Visits,
    /// The port is on its way to its visit.
    Goes,
    /// It is beside an access point, and away for its visit.
    AwayForAVisit,
    Connected,
    /// Its absence is granted and not ready.
    NotReady,
    /// Its absence is out.
    Away,
}

fn station_at<'id>(mint: Mint<'id, TestPools>, stage: At) -> (World<'id>, Instant) {
    let mut world = match stage {
        At::Connected | At::NotReady | At::Away => connected_world(mint),
        At::Idle | At::Granted | At::Visits | At::Goes | At::AwayForAVisit => World::new(mint, 3),
    };
    if stage == At::AwayForAVisit {
        access_point_on_1(&mut world);
    }
    match stage {
        At::Idle | At::Connected => return (world, at(40)),
        At::Granted | At::Visits | At::Goes | At::AwayForAVisit => {
            world.command(at(40), 1, StaCommand::Connect).unwrap();
            if stage == At::Granted {
                assert!(poll!(world, at(40)).is_none());
                return (world, at(40));
            }
            world.run(at(40));
        }
        At::NotReady | At::Away => {
            if stage == At::NotReady {
                world.outcomes.push_back(FrameEnd::NotAcknowledged);
            }
            world
                .command(at(40), 3, StaCommand::BackgroundScan)
                .unwrap();
            world.run(at(40));
        }
    }
    if matches!(stage, At::Visits | At::NotReady) {
        return (world, at(41));
    }
    // Until the arbiter ordered a move, which is not over.
    loop {
        let now = world.next();
        world.input(now, StaInput::Tick);
        let mut acted = true;
        while acted {
            acted = false;
            while poll!(world, now).is_some() {}
            while let Some(action) = world.arbiter.poll_action(now) {
                acted = true;
                match action {
                    ArbiterAction::Station(notice) => world.input(now, StaInput::Arbiter(notice)),
                    ArbiterAction::Move(_) => {
                        notices(&mut world, now, false);
                        return (world, now);
                    }
                    ArbiterAction::AccessPoint(_) => {}
                }
            }
        }
    }
}

/// Wherever the station is finished, before the end of the run or behind it, both places come home once
/// by the arbiter's notices, and until then nobody restarts it.
#[test]
fn a_finished_station_has_its_places_on_both_sides_of_the_runs_end() {
    for stage in [
        At::Idle,
        At::Granted,
        At::Visits,
        At::Goes,
        At::AwayForAVisit,
        At::Connected,
        At::NotReady,
        At::Away,
    ] {
        for behind in [false, true] {
            installed(|mint| {
                let (mut world, now) = station_at(mint, stage);
                assert_eq!(world.station.rested().err(), Some(NotRested::Runs));
                world.port_stopped();
                if behind {
                    world.arbiter.ends(ArbiterEnd::Stopped);
                }
                world
                    .station
                    .finish(StaDisconnectReason::Requested, world.arbiter);
                let (lease, absence) = match stage {
                    At::Idle => (PlaceAt::Home, PlaceAt::Home),
                    At::Granted | At::Visits | At::Goes | At::AwayForAVisit | At::Connected => {
                        (PlaceAt::Out, PlaceAt::Home)
                    }
                    At::NotReady | At::Away => (PlaceAt::Out, PlaceAt::Out),
                };
                let places = |world: &mut World<'_>| match world.station.rested() {
                    Err(NotRested::Out(out)) => (out.lease, out.absence),
                    // Its permits are not given yet.
                    Ok(_) | Err(NotRested::Runs) => panic!("{stage:?} {behind}"),
                };
                assert_eq!(places(&mut world), (lease, absence), "{stage:?} {behind}");
                notices(&mut world, now, false);
                // What is out comes home with its move, or with the run.
                let waits = !behind && matches!(stage, At::Goes | At::AwayForAVisit | At::Away);
                let then = if waits {
                    (lease, absence)
                } else {
                    (PlaceAt::Home, PlaceAt::Home)
                };
                assert_eq!(places(&mut world), then, "{stage:?} {behind}");
                world.arbiter.ends(ArbiterEnd::Stopped);
                notices(&mut world, now, false);
                assert!(world.arbiter.poll_action(now).is_none());
                for frame in core::mem::take(&mut world.submitted) {
                    world.end_transmission(now, frame, FrameEnd::NotAcknowledged);
                }
                let mut given = None;
                while let Some(output) = world.station.poll_output() {
                    if let StaFinalOutput::Permits(permits) = output {
                        given = Some(permits);
                    }
                }
                let given = given.expect("no command is on its way");
                let Ok(rested) = world.station.rested() else {
                    panic!("both are home");
                };
                rested.restart(given);
                assert!(matches!(world.station.state, State::Idle));
                assert_eq!(world.station.rested().err(), Some(NotRested::Runs));
                world.arbiter.begins(channel(1));
                assert!(poll!(world, now).is_none());
            });
        }
    }
}
