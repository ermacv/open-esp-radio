use super::*;
use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};

#[test]
fn a_finished_station_restarts_in_place_idle_and_connects_at_once() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        let draws = world.random.draws;
        assert!(draws > 0);
        let previous_epoch = world.station.epochs.current();
        // The service takes the link back before the station finishes.
        world.unlink();
        world.port_stopped();
        world.arbiter.ends(ArbiterEnd::Stopped);
        world
            .station
            .finish(StaDisconnectReason::Requested, world.arbiter);
        while let Some(action) = world.arbiter.poll_action(at(50)) {
            if let ArbiterAction::Station(notice) = action {
                world.input(at(50), StaInput::Arbiter(notice));
            }
        }
        let mut permits = None;
        let mut notices = Vec::new();
        while let Some(output) = world.station.poll_output() {
            match output {
                StaFinalOutput::Permits(whole) => permits = Some(whole),
                StaFinalOutput::Notify(notice) => notices.push(notice),
                StaFinalOutput::CommandCompleted(_) => {}
            }
        }
        let permits = permits.expect("nothing is on its way");
        world.arbiter.begins(channel(6));
        world.port.on = channel(6);
        world.port.moves = PortMoves::Rests;
        assert_eq!(
            notices,
            [StaNotice::Disconnected(StaDisconnectReason::Requested)]
        );
        world.station.rested().ok().unwrap().restart(permits);
        assert_eq!(world.random.draws, draws);
        world.take();
        // The port's stop was the end of the last run's keys, its receive
        // rule and its HE association: the restarted station owes nothing
        // of them.
        world.run(at(50));
        assert_eq!(world.take(), []);
        assert!(world.link.is_none());
        assert!(world.no_keys());
        assert_eq!(world.station.he, HeldHe::None);
        assert!(matches!(world.station.state, State::Idle));
        world.command(at(53), 1000, StaCommand::Connect).unwrap();
        world.run(at(53));
        assert_ne!(world.station.epochs.current(), previous_epoch);
        world.advance();
        world.receive(at(66), &wpa2_beacon());
        world.advance();
        world.answer_authentication(at(83), 0);
        world.receive(at(84), &association_response(0));
        let m1 = RsnTxFrame::<512>::message1(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        world.receive(at(85), &eapol_frame(m1.as_bytes()));
        assert_eq!(world.random.draws, draws + 1);
        let ptk = Pmk::from_bytes(PMK)
            .derive_ptk(
                oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
                oer_protocols_ieee80211_core_security_rsn::PtkContext {
                    authenticator_address: Eui48::new(BSSID),
                    supplicant_address: Eui48::new(LOCAL),
                    authenticator_nonce: ANONCE,
                    supplicant_nonce: SNONCE,
                },
                &mut software(),
            )
            .done();
        world.receive(at(86), &retry_message3(&ptk, 2, 0x99));
        assert!(world.station.is_connected());
        assert!(
            world
                .completed
                .iter()
                .any(|terminal| terminal.request.correlation() == 1000
                    && matches!(terminal.outcome, StaCommandOutcome::Connected { .. }))
        );
    });
}

/// A finished station gives its permits back whole: with a frame on its way only behind its end.
#[test]
fn a_finished_station_gives_its_permits_once_its_frame_ended() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldTransmissions);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert_eq!(world.losses.built, 1);
        let probe = world.submitted.pop().unwrap();
        world.port_stopped();
        world
            .station
            .finish(StaDisconnectReason::Requested, world.arbiter);
        // Its places come home, so its permits alone are waited for.
        world.arbiter.ends(ArbiterEnd::Stopped);
        while let Some(action) = world.arbiter.poll_action(at(0)) {
            if let ArbiterAction::Station(notice) = action {
                world.input(at(0), StaInput::Arbiter(notice));
            }
        }
        fn permits<'id>(world: &mut World<'id>) -> Option<StationPermits<Types<'id>, Caps>> {
            while let Some(output) = world.station.poll_output() {
                if let StaFinalOutput::Permits(permits) = output {
                    return Some(permits);
                }
            }
            None
        }
        let out = |world: &mut World<'_>| match world.station.rested() {
            Ok(_) => None,
            Err(NotRested::Out(out)) => {
                assert_eq!((out.lease, out.absence), (PlaceAt::Home, PlaceAt::Home));
                Some(out.permits)
            }
            Err(NotRested::Runs) => panic!("it is finished"),
        };
        assert!(permits(&mut world).is_none(), "the probe has the block");
        assert_eq!(out(&mut world), Some(PermitsAt::Out));
        world.end_transmission(at(1), probe, FrameEnd::NotAcknowledged);
        // They are home, and nobody took them.
        assert_eq!(out(&mut world), Some(PermitsAt::Owed));
        let whole = permits(&mut world).expect("each came back");
        assert_eq!(out(&mut world), None, "it may restart");
        assert_eq!(whole.block.0.len(), BLOCK);
        assert!(permits(&mut world).is_none(), "once");
    });
}

/// A key removal out at the port's stop has no end: the restarted
/// station holds no key and waits for none.
#[test]
fn a_removal_out_at_the_stop_has_no_end_and_the_restart_waits_for_none() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldUnlinked);
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert_eq!(world.unlinked.len(), 1, "the pairwise removal is out");
        let mut world = restarted(world);
        world.switches.off(Switch::HoldUnlinked);
        world.take();
        world.run(at(51));
        assert_eq!(world.take(), []);
        assert!(world.no_keys());
        assert!(matches!(world.station.state, State::Idle));
        world.command(at(52), 1000, StaCommand::Connect).unwrap();
    });
}

/// A configuration out at the port's stop has no end: the restarted
/// station is idle at once, and its Connect owes its own configuration.
#[test]
fn a_configuration_out_at_the_stop_has_no_end_and_the_next_run_configures_its_own() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert!(
            world.switches.has(Switch::Configuring),
            "the scan's configuration is out"
        );
        let mut world = restarted(world);
        world.take();
        world.run(at(50));
        assert_eq!(world.take(), []);
        assert!(matches!(world.station.state, State::Idle));
        world.switches.off(Switch::HoldConfigured);
        world.command(at(51), 2, StaCommand::Connect).unwrap();
        world.run(at(51));
        assert!(world.take().contains(&Seen::Configure("scan")));
    });
}
