use super::*;
use oer_protocols_ieee80211_core_arbiter::{ArbiterEnd, ArbiterNotice, RetiredArbiter};

#[test]
fn a_finished_station_restarts_in_place_idle_and_connects_at_once() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        let nonce_calls = world.station.config.callbacks.nonce_calls;
        assert!(nonce_calls > 0);
        let previous_epoch = world.station.epoch;
        let previous_lease = world.station.lease.id();
        // The service takes the link back before the station finishes.
        world.return_link();
        world.port_stopped();
        let mut arbiter = world.arbiter.finish(ArbiterEnd::Stopped);
        let mut places = world.station.finish(StaDisconnectReason::Requested);
        while let Some(notice) = arbiter.poll_notice() {
            if let ArbiterNotice::Station(notice) = notice {
                places.returned(notice);
            }
        }
        while world.station.poll_output().is_some() {}
        let RetiredArbiter::Stopped(stopped) = arbiter else {
            panic!()
        };
        let (arbiter, places) = stopped
            .restart(channel(6), places)
            .ok()
            .unwrap()
            .into_parts();
        let (deferred, notice) = world.station.restart(places);
        assert_eq!(world.station.config.callbacks.nonce_calls, nonce_calls);
        assert!(matches!(deferred, DeferredEapol::Empty));
        assert!(notice.is_none());
        world.arbiter = arbiter;
        world.take();
        // The port's stop was the end of the last run's keys, its receive
        // rule and its HE association: the restarted station owes nothing
        // of them.
        world.run(at(50));
        assert_eq!(world.take(), []);
        assert!(world.link.is_none());
        assert!(world.station.keys.clear());
        assert!(!world.station.he);
        assert!(matches!(world.station.state, State::Idle));
        world.command(at(53), 1000, StaCommand::Connect).unwrap();
        world.run(at(53));
        assert_ne!(world.station.epoch, previous_epoch);
        assert_ne!(world.station.lease.id(), previous_lease);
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
        assert_eq!(world.station.config.callbacks.nonce_calls, nonce_calls + 1);
        let ptk = Pmk::from_bytes(PMK).derive_ptk(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            oer_protocols_ieee80211_core_security_rsn::PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
        );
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

#[test]
fn a_frame_out_at_a_finish_holds_its_place_across_the_restart_until_its_end() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldTransmissions);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert_eq!(world.losses.built, 1);
        assert_eq!(world.submitted.len(), 1);
        let old = world.submitted[0];
        assert!(old.is_probe());
        let mut world = restarted(world);
        // The old probe is still the port's: its place stays taken.
        assert!(world.station.out.holds(TxPurpose::Probe));
        world.run(at(50));
        assert!(matches!(world.station.state, State::Idle));
        assert!(world.station.out.holds(TxPurpose::Probe));
        assert_eq!(world.losses.built, 1, "no probe over the one out");
        // The new run's scan closes the gate, which ends the old probe; only
        // then does the new run's probe go, under the new connection.
        world.command(at(51), 2, StaCommand::Connect).unwrap();
        world.run(at(51));
        assert_eq!(world.losses.built, 2);
        assert_eq!(world.submitted.len(), 1);
        assert_ne!(world.submitted[0].epoch(), old.epoch());
        assert!(world.station.out.holds(TxPurpose::Probe));
        world.switches.off(Switch::HoldTransmissions);
        world.run(at(52));
        assert!(world.submitted.is_empty());
        assert!(!world.station.out.holds(TxPurpose::Probe));
        assert!(matches!(world.station.state, State::Scan(_)));
    });
}

/// A key removal out at the port's stop has no end: the restarted
/// station holds no key and waits for none.
#[test]
fn a_removal_out_at_the_stop_has_no_end_and_the_restart_waits_for_none() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldPairwiseRemoval);
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert_eq!(
            world.pending_removals.len(),
            1,
            "the pairwise removal is out"
        );
        let mut world = restarted(world);
        world.switches.off(Switch::HoldPairwiseRemoval);
        world.take();
        world.run(at(51));
        assert_eq!(world.take(), []);
        assert!(world.station.keys.clear());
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
