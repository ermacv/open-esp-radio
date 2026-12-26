use super::*;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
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
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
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

/// The station's agreement as the engine hears it: asked for, and its window once it is
/// operational.
#[test]
fn the_engine_is_asked_for_a_negotiation_and_hears_its_agreement() {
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
        started(
            &mut world,
            crate::machine::tx_block_ack::tests::negotiating(WmmUserPriority::UP5),
        );
        assert_eq!(world.link_actions, [LinkSeen::Ask(5)]);
        let [ask] = &world.asks[..] else {
            panic!("one ask");
        };
        assert_eq!(ask.tid, WmmUserPriority::UP5);
        assert!(
            world.frames.is_empty(),
            "the request is the engine's to write"
        );
        started(
            &mut world,
            crate::machine::tx_block_ack::tests::operational(),
        );
        assert!(world.link_actions.contains(&LinkSeen::Agreement(
            0,
            Agreed::Window(BlockAckWindow::constant::<32>())
        )));
    });
}

/// Whatever a negotiation comes to, the engine hears its end: the TID rested for it.
#[test]
fn the_engine_hears_the_end_of_a_negotiation_that_came_to_nothing() {
    for end in [
        FrameEnd::NotAcknowledged,
        FrameEnd::NotSent(Unsent::Over),
        FrameEnd::Delivered,
    ] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.station.config.tx_block_ack = Some(
                crate::machine::tx_block_ack::tests::negotiating(WmmUserPriority::UP5),
            );
            let State::Connected(connected) = &mut world.station.state else {
                panic!("the world is connected");
            };
            connected.tx_block_ack = crate::machine::TxAgreements::Started;
            world.link_actions.clear();
            world.outcomes.push_back(end);
            world.run(at(40));
            let ended = LinkSeen::Agreement(5, Agreed::Nothing);
            if end == FrameEnd::Delivered {
                assert_eq!(
                    world.link_actions,
                    [LinkSeen::Ask(5)],
                    "its answer is awaited"
                );
                // Nobody answers.
                let late = world.station.poll_deadline().unwrap();
                world.input(late, StaInput::Tick);
                world.run(late);
            }
            assert_eq!(world.link_actions[..2], [LinkSeen::Ask(5), ended]);
        });
    }
}

/// An open Action is the access point's to this station by every address and by no Protected bit: one
/// field that is another's makes it nobody's.
#[test]
fn an_open_action_is_the_link_s_by_each_of_its_fields() {
    let body = encode_addba_request(
        DialogToken::new(17),
        Tid::constant::<0>(),
        BlockAckWindow::constant::<16>(),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported,
        SequenceNumber::ZERO,
    );
    let mut action = std::vec![0; 24];
    action[0] = 0xd0;
    action[4..10].copy_from_slice(&LOCAL);
    action[10..16].copy_from_slice(&BSSID);
    action[16..22].copy_from_slice(&BSSID);
    action.extend_from_slice(&body);
    let taken = |frame: &[u8]| {
        let Ok(Received::Management(heard)) = crate::receive::classify(frame) else {
            return false;
        };
        let local = OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap());
        super::super::block_ack::unprotected_action(heard, local, the_bssid()).is_some()
    };
    assert!(taken(&action));
    // The subtype, the To DS, From DS, More Fragments and Protected bits, each address, a fragment's
    // number.
    for (octet, bits) in [
        (0, 0x10),
        (1, 0x01),
        (1, 0x02),
        (1, 0x04),
        (1, 0x40),
        (9, 1),
        (15, 1),
        (21, 1),
        (22, 1),
    ] {
        let mut other = action.clone();
        other[octet] ^= bits;
        assert!(!taken(&other), "{octet}: {bits:#x}");
    }
}

/// A BlockAck of the access point's says that the agreement is not idle: its end is counted anew.
#[test]
fn a_block_ack_holds_an_agreement() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.station.config.tx_block_ack =
            Some(crate::machine::tx_block_ack::tests::operational());
        let State::Connected(connected) = &mut world.station.state else {
            panic!("the world is connected");
        };
        connected.tx_block_ack = crate::machine::TxAgreements::Started;
        world.run(at(40));
        let idle = world.deadline().expect("the agreement may end");
        world.station.tx_block_ack(WmmUserPriority::UP0, at(130));
        world.run(idle);
        assert!(
            !world
                .link_actions
                .contains(&LinkSeen::Agreement(0, Agreed::Nothing))
        );
        let idle = world.deadline().expect("it may end later");
        assert_eq!(idle, at(130).saturating_add(Duration::from_secs(5)));
        world.run(idle);
        assert!(
            world
                .link_actions
                .contains(&LinkSeen::Agreement(0, Agreed::Nothing))
        );
    });
}
