//! The station's link with its holder: handover, holds, EAPOL and the return.

use super::*;

#[test]
fn a_connected_station_hands_its_link_over_once_and_releases_its_data() {
    installed(|mint| {
        let world = connected_world(mint);
        assert_eq!(world.link_actions, [LinkSeen::HandOver, LinkSeen::Release]);
        let link = world.link.as_ref().expect("the holder keeps the link");
        assert_eq!(link.carrying, Carrying::Carrying);
        assert!(world.pairwise.is_none());
    });
}

/// The ends of the data that the station hands over with its link: QoS Data on a
/// BSS that advertises WMM, Data otherwise.
#[test]
fn the_handed_over_link_s_header_is_qos_data_exactly_on_a_qos_bss() {
    use oer_protocols_ieee80211_wire::data::PeerQos;
    installed(|mint| {
        let mut world = connected_world(mint);
        let link = world.link.as_mut().expect("the holder keeps the link");
        let ends = link.data.peer.ends;
        assert_eq!(ends.peer_qos(), PeerQos::NonQos);
    });
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let wmm = wmm_element(1, 3, 10);
        world.receive(at(13), &with_element(&beacon(), &wmm));
        world.advance();
        world.answer_authentication(at(30), 0);
        world.receive(at(31), &with_element(&open_association_response(), &wmm));
        assert!(world.station.is_connected());
        let link = world.link.as_mut().expect("the holder keeps the link");
        let ends = link.data.peer.ends;
        assert_eq!(ends.peer_qos(), PeerQos::Qos);
    });
}

/// The network's receive rule, which says how the link's data is protected, is set before the first
/// link is there: without it none of the link's data would go.
#[test]
fn the_networks_rule_is_set_before_the_first_link() {
    use oer_protocols_ieee80211_wire::security::Spp;
    installed(|mint| {
        let world = connected_world(mint);
        assert_eq!(world.ruled_at_link, [("bss", InterfaceProtection::Open)]);
    });
    installed(|mint| {
        let (world, _) = wpa2_associated::<2>(mint);
        let sealed = InterfaceProtection::Ccmp128(Spp::NotNegotiated);
        assert_eq!(world.ruled_at_link, [("bss", sealed)]);
    });
}

/// The link brings the policy's retry of an aggregate's missing members, and
/// none from a station that makes no agreements.
#[test]
fn the_handed_over_link_has_the_retry_of_the_stations_agreements() {
    use oer_protocols_ieee80211_core_datapath::AggregateRetry;
    const CAPACITY: GroupCapacity<2> = GroupCapacity::new();
    for (policy, retry) in [
        (None, None),
        (Some(&AGREEMENTS), Some(AggregateRetry { attempts: 4 })),
    ] {
        installed(|mint| {
            let world = World::with_builder::<2>(mint, 3, |mut config, resources| {
                config.tx_block_ack = policy;
                let (mut station, credits) = Station::build(
                    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit())),
                    config,
                    resources,
                    CAPACITY,
                );
                station
                    .set_profile(test_profile(StaSecurity::Open))
                    .unwrap();
                (station, credits)
            });
            let world = connect_open_world(world);
            let link = world.link.as_ref().expect("the holder keeps the link");
            assert_eq!(link.data.peer.retry, retry);
        });
    }
}

/// The link is there from the association on, before Message 1 and any key:
/// protected, as its network is, and held until the keys are confirmed.
#[test]
fn a_protected_link_is_held_from_the_association_until_its_keys_are_confirmed() {
    use oer_protocols_ieee80211_wire::security::Spp;
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        assert_eq!(world.link_actions, [LinkSeen::HandOver]);
        let link = world.link.as_ref().unwrap();
        assert_eq!(link.carrying, Carrying::Held);
        let protected = InterfaceProtection::Ccmp128(Spp::NotNegotiated);
        assert_eq!(world.protection, Some(protected));
        assert!(world.pairwise.is_none());
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        // Connected, Message 4 in flight: the link is held.
        assert!(!world.station.is_connected());
        assert_eq!(world.link_actions, [LinkSeen::HandOver]);
        let link = world.link.as_ref().unwrap();
        assert_eq!(link.carrying, Carrying::Held);
        assert!(world.pairwise.is_some(), "the engine has the PTK");
        assert!(world.station.keys.keyed());
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(34));
        world.run(at(34));
        assert!(world.station.is_connected());
        assert_eq!(world.link_actions, [LinkSeen::HandOver, LinkSeen::Release]);
    });
}

#[test]
fn station_frames_and_data_draw_one_packet_number_space_of_the_link() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        // Data draws from the link's key as the plane's intake does.
        let data =
            |world: &mut World<'_>| world.pairwise.as_mut().unwrap().allocate().unwrap().value();
        let before = data(&mut world);
        let sent = world.packet_numbers.len();
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        // Group Message 2 went under the link's key.
        assert_eq!(world.packet_numbers.len(), sent + 1);
        let response = *world.packet_numbers.last().unwrap();
        let after = data(&mut world);
        assert!(
            before < response && response < after,
            "{before} {response} {after}"
        );
    });
}

#[test]
fn eapol_of_a_connected_station_is_answered_under_the_links_key() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let frame = group_message1(&ptk, 3, 2);
        // Without the port's evidence it is nobody's.
        assert_eq!(
            world.deliver(at(50), &frame, meta()),
            Err(oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason::Integrity.into())
        );
        assert!(poll!(world, at(50)).is_none());
        assert_eq!(world.deliver(at(50), &frame, verified_meta()), Ok(()));
        world.run(at(50));
        assert_eq!(
            world.eapol.last(),
            Some(&(true, true)),
            "Group Message 2 under the pairwise key"
        );
    });
}

#[test]
fn a_background_scan_holds_the_links_data_while_the_station_is_away() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.link_actions.clear();
        let now = at(40);
        world.command(now, 61, StaCommand::BackgroundScan).unwrap();
        world.run(now);
        for _ in 0..10 {
            if world.link_actions.contains(&LinkSeen::Release) {
                break;
            }
            world.advance();
        }
        assert_eq!(world.link_actions, [LinkSeen::Hold, LinkSeen::Release]);
        assert_eq!(world.link.as_ref().unwrap().carrying, Carrying::Carrying);
    });
}

/// The repeats of Message 4 ended without an acknowledgement, and the access point has it: its first
/// frame under the key opens the link, and the station is connected. Nothing of the kind comes, and
/// the handshake ends by its time.
#[test]
fn an_access_point_that_shows_that_it_has_message_4_has_a_station() {
    for shows in [true, false] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            world.outcomes.push_back(FrameEnd::NotAcknowledged);
            world.receive(at(50), &retry_message3(&ptk, 2, 0x99));
            assert!(!world.station.is_connected());
            assert!(world.awaits_opening.is_some());
            if shows {
                world.shows(at(60));
                assert!(world.station.is_connected());
                assert!(world.awaits_opening.is_none());
                return;
            }
            while !matches!(world.station.state, State::Idle) {
                world.advance();
            }
            let failed = StaNotice::Disconnected(StaDisconnectReason::HandshakeFailed);
            assert!(world.take().contains(&Seen::Notify(failed)));
        });
    }
}

/// Message 3 comes again behind a Message 4 that was not acknowledged: it is answered as before, and
/// the link is opened once, whether the answer is delivered or the access point shows meanwhile that
/// it has one. The end of the answer frees the station's place for its next frame.
#[test]
fn a_repeated_message_3_is_answered_beside_the_wait() {
    for shows in [true, false] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            world.outcomes.push_back(FrameEnd::NotAcknowledged);
            world.receive(at(50), &retry_message3(&ptk, 2, 0x99));
            world.switches.on(Switch::HoldTransmissions);
            let before = world.frames.len();
            world.receive(at(60), &retry_message3(&ptk, 3, 0x99));
            assert_eq!(world.frames.len(), before + 1);
            world.take();
            if shows {
                world.shows(at(61));
                assert!(world.station.is_connected());
                world.outcomes.push_back(FrameEnd::NotAcknowledged);
            }
            world.end_transmissions(at(62));
            world.run(at(62));
            assert!(world.station.is_connected());
            assert!(world.awaits_opening.is_none());
            let State::Associated(Associated {
                link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
                ..
            }) = &world.station.state
            else {
                panic!("it is connected");
            };
            assert_eq!(connected.transmission, Transmission::Free);
            let connected =
                |seen: &&Seen| matches!(seen, Seen::Notify(StaNotice::Connected { .. }));
            assert!(world.take().iter().filter(connected).count() <= 1);
        });
    }
}
