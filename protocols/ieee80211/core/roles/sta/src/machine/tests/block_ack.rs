use super::*;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckAction, encode_addba_request, parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// An ADDBA Request that reaches the station is none of its own: the data engine answers those that
/// prove whose they are, and this one did not.
#[test]
fn a_request_for_a_receive_agreement_is_not_the_stations_to_answer() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.frames.clear();
        let clock = VirtualClock::<8>::starting_at(at(40));
        let body = encode_addba_request(
            DialogToken::new(17),
            Tid::constant::<0>(),
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<16>(),
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0),
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported,
            SequenceNumber::ZERO,
        );
        let mut request = std::vec![0; 24];
        request[0] = 0xd0;
        request[4..10].copy_from_slice(&LOCAL);
        request[10..16].copy_from_slice(&BSSID);
        request[16..22].copy_from_slice(&BSSID);
        request.extend_from_slice(&body);
        world.receive(clock.now(), &request);
        assert!(world.frames.is_empty());
        assert!(world.station.is_connected());
    });
}

/// The DELBA the station sends to end its own transmit agreement names it
/// the originator, with the TID and the timeout's reason.
#[test]
fn the_station_s_own_delba_names_it_the_agreement_s_originator() {
    for tid in WmmUserPriority::ALL {
        let body = super::super::own_delba(tid);
        assert_eq!(
            parse_block_ack_action(&body),
            Some(BlockAckAction::Delba {
                tid: tid.tid(),
                initiator:
                    oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Originator,
                reason: oer_protocols_ieee80211_wire::status::ReasonCode::TIMEOUT,
            })
        );
    }
}

/// The station's agreement as the link's holder hears it: negotiated at the
/// number the holder told, and its window once it is operational.
#[test]
fn the_links_holder_numbers_a_negotiation_and_hears_its_agreement() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let started = |world: &mut World<'_>, tx| {
            world.station.config.tx_block_ack = Some(tx);
            let State::Connected(connected) = &mut world.station.state else {
                panic!("the world is connected");
            };
            connected.tx_block_ack = crate::machine::TxAgreements::Started;
            world.link_actions.clear();
            world.frames.clear();
            world.run(at(40));
        };
        world.switches.on(Switch::HoldTransmissions);
        let next = world
            .link
            .as_ref()
            .unwrap()
            .numbers
            .next(WmmUserPriority::UP5);
        started(
            &mut world,
            crate::machine::tx_block_ack::tests::negotiating(WmmUserPriority::UP5),
        );
        assert!(world.link_actions.contains(&LinkSeen::Sequence(5)));
        let requests: Vec<_> = world
            .frames
            .iter()
            .filter_map(|frame| oer_protocols_ieee80211_wire::frame::DecodedHeader::decode(frame))
            .filter_map(|header| parse_block_ack_action(header.body()))
            .collect();
        assert!(matches!(
            requests.as_slice(),
            [BlockAckAction::AddbaRequest { parameters, starting_sequence, .. }]
                if parameters.tid() == WmmUserPriority::UP5.tid() && *starting_sequence == next
        ));
        assert_eq!(
            world.submitted.last().unwrap().names_sequence(),
            Some(WmmUserPriority::UP5)
        );
        started(
            &mut world,
            crate::machine::tx_block_ack::tests::operational(),
        );
        assert!(
            world.link_actions.iter().any(
                |seen| matches!(seen, LinkSeen::Agreement(0, Some(window)) if window.size == 32)
            )
        );
    });
}
