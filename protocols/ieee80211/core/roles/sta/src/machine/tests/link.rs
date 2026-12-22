//! The station's link with its holder: handover, holds, numbering, EAPOL and
//! the return.

use super::*;

/// The Sequence Number of a three-address frame the station sent.
fn sequence_of(frame: &[u8]) -> u16 {
    u16::from_le_bytes([frame[22], frame[23]]) >> 4
}

#[test]
fn a_connected_station_hands_its_link_over_once_and_releases_its_data() {
    installed(|mint| {
        let world = connected_world(mint);
        assert_eq!(world.link_actions, [LinkSeen::HandOver, LinkSeen::Release]);
        let link = world.link.as_ref().expect("the holder keeps the link");
        assert_eq!(link.carrying, Carrying::Carrying);
        assert!(!link.numbers.qos(), "the open test BSS is not a QoS BSS");
        assert!(world.pairwise.is_none());
        // The station keeps no number of its own while the link is lent.
        assert!(world.station.link.lent());
    });
}

/// The data header the station hands over with its link: QoS Data on a
/// BSS that advertises WMM, Data otherwise, as the link's numbering is.
#[test]
fn the_handed_over_link_s_header_is_qos_data_exactly_on_a_qos_bss() {
    use oer_protocols_ieee80211_wire::data::PeerQos;
    installed(|mint| {
        let mut world = connected_world(mint);
        let link = world.link.as_mut().expect("the holder keeps the link");
        assert!(!link.numbers.qos());
        let header = link.data.peer.header;
        assert_eq!(header.peer_qos(), PeerQos::NonQos);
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
        assert!(link.numbers.qos(), "a WMM BSS numbers each TID");
        let header = link.data.peer.header;
        assert_eq!(header.peer_qos(), PeerQos::Qos);
    });
}

/// The link brings the policy's retry of an aggregate's missing members, and
/// none from a station that makes no agreements.
#[test]
fn the_handed_over_link_has_the_retry_of_the_stations_agreements() {
    use oer_protocols_ieee80211_core_datapath::AggregateRetry;
    for (agreements, retry) in [
        (None, None),
        (
            Some(crate::machine::tx_block_ack::tests::unassociated()),
            Some(AggregateRetry { attempts: 4 }),
        ),
    ] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.station.config.tx_block_ack = agreements;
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
    use oer_protocols_ieee80211_wire::security::LinkProtection;
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        assert_eq!(world.link_actions, [LinkSeen::HandOver]);
        let link = world.link.as_ref().unwrap();
        assert_eq!(link.data.peer.header.protection(), LinkProtection::Ccmp);
        assert_eq!(link.carrying, Carrying::Held);
        assert!(world.pairwise.is_none());
        // Message 2 took the first number of the link's own space, past the
        // station's before it.
        let message2 = sequence_of(world.frames.last().unwrap());
        let before = sequence_of(&world.frames[world.frames.len() - 2]);
        assert_eq!(message2, before + 1);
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
fn the_returned_link_numbers_the_stations_frames_on() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        // Data took five numbers of the station's own space: the test BSS
        // is a non-QoS BSS.
        let link = world.link.as_mut().unwrap();
        assert!(!link.numbers.qos());
        for _ in 0..5 {
            link.numbers
                .take(oer_protocols_ieee80211_core_datapath::numbers::LinkSpace::Station)
                .unwrap();
        }
        let next = link
            .numbers
            .next(oer_protocols_ieee80211_wire::qos::WmmUserPriority::UP0)
            .get();
        let sent = world.frames.len();
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        // The station asked for its link back before its Deauthentication.
        assert_eq!(world.link_actions.last(), Some(&LinkSeen::Return));
        assert!(world.link.is_none());
        assert!(!world.station.link.lent());
        let deauthentication = world.frames[sent..]
            .iter()
            .find(|frame| frame[0] == 0xc0)
            .expect("the station deauthenticated");
        assert_eq!(sequence_of(deauthentication), next);
        // The pairwise key left with the association.
        assert!(world.station.keys.clear());
        assert!(world.seen.contains(&Seen::RemoveKey));
        // A new connection numbers on from there.
        world.take();
        let sent = world.frames.len();
        world.command(at(60), 3, StaCommand::Connect).unwrap();
        world.run(at(60));
        world.advance();
        let probe = world.frames[sent..]
            .iter()
            .find(|frame| frame[0] == 0x40)
            .expect("the scan probes");
        assert_eq!(sequence_of(probe), next + 1);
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
