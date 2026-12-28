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

/// The access point grants what `ask` asked for.
fn granted(ask: AgreementAsk) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 24];
    frame[0] = 0xd0;
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    let mut body = ask.body(SequenceNumber::ZERO);
    // The Request's fields behind its token are the Response's behind the status.
    body[1] = 1;
    let (head, parameters) = body.split_at(3);
    frame.extend_from_slice(head);
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&parameters[..4]);
    frame
}

/// The connected station gets an agreement of TID 0 at `now`.
pub(super) fn agrees(world: &mut World<'_>, now: Instant) {
    world.makes_agreements();
    world.run(now);
    world.watched(
        now,
        Watched::Wants(Priorities::EMPTY.with(WmmUserPriority::UP0)),
    );
    let ask = *world.asks.last().expect("it asks for one");
    world.receive(now, &granted(ask));
    world.run(now);
}

/// Data of a TID without an agreement has the station ask for one, and the engine hears of the window
/// that the access point granted. Then it watches again.
#[test]
fn the_engine_is_asked_for_a_negotiation_and_hears_its_agreement() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.makes_agreements();
        world.link_actions.clear();
        world.frames.clear();
        world.run(at(40));
        let all = WmmUserPriority::ALL
            .into_iter()
            .fold(Priorities::EMPTY, Priorities::with);
        assert_eq!(world.watch.as_ref().map(|(_, of)| *of), Some(all));
        let up5 = Priorities::EMPTY.with(WmmUserPriority::UP5);
        world.watched(at(41), Watched::Wants(up5));
        assert_eq!(world.link_actions, [LinkSeen::Ask(5)]);
        assert_eq!(world.asks[..].len(), 1);
        assert!(
            world.frames.is_empty(),
            "the request is the engine's to write"
        );
        assert!(world.watch.is_none(), "it is negotiated");
        let ask = world.asks[0];
        world.receive(at(42), &granted(ask));
        world.run(at(42));
        let window = Agreed::Window(
            BlockAckWindow::constant::<32>(),
            Idleness::After(
                oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits::constant::<5_000>(),
            ),
        );
        assert_eq!(world.link_actions[1..], [LinkSeen::Agreement(5, window)]);
        assert_eq!(world.watch.as_ref().map(|(_, of)| *of), Some(all));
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
            world.makes_agreements();
            world.link_actions.clear();
            world.run(at(40));
            world.outcomes.push_back(end);
            let up5 = Priorities::EMPTY.with(WmmUserPriority::UP5);
            world.watched(at(40), Watched::Wants(up5));
            let ended = LinkSeen::Agreement(5, Agreed::Nothing);
            if end == FrameEnd::Delivered {
                assert_eq!(
                    world.link_actions,
                    [LinkSeen::Ask(5)],
                    "its answer is awaited"
                );
                // Nobody answers.
                let late = world.station.poll_deadline().unwrap();
                assert_eq!(late, at(140));
                world.input(late, StaInput::Tick);
                world.run(late);
            }
            assert_eq!(world.link_actions, [LinkSeen::Ask(5), ended]);
        });
    }
}

/// An idle agreement ends, the engine hears it, and the access point is told by one DELBA. A new
/// watch says what comes next.
#[test]
fn an_idle_agreement_ends_with_a_delba() {
    installed(|mint| {
        let mut world = connected_world(mint);
        agrees(&mut world, at(40));
        world.link_actions.clear();
        world.frames.clear();
        world.watched(
            at(5_040),
            Watched::Idle(Priorities::EMPTY.with(WmmUserPriority::UP0)),
        );
        world.run(at(5_041));
        assert_eq!(
            world.link_actions,
            [LinkSeen::Agreement(0, Agreed::Nothing)]
        );
        let [delba] = &world.frames[..] else {
            panic!("one DELBA");
        };
        assert_eq!(
            parse_block_ack_action(&delba[24..]),
            Some(BlockAckAction::Delba {
                tid: Tid::constant::<0>(),
                initiator:
                    oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Originator,
                reason: oer_protocols_ieee80211_wire::status::ReasonCode::END_BLOCK_ACK,
            })
        );
        assert!(world.watch.is_some());
    });
}

/// The end of a link ends its watch, and none is asked for behind it. A link of nothing to agree on is
/// not watched at all.
#[test]
fn a_link_that_ends_is_watched_no_more() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.run(at(39));
        assert!(world.watch.is_none(), "no policy, no agreements");
        world.makes_agreements();
        world.run(at(40));
        world.watched(at(41), Watched::Over);
        assert!(world.watch.is_none(), "the engine has no such link");
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        world.makes_agreements();
        world.run(at(40));
        world.command(at(41), 2, StaCommand::Disconnect).unwrap();
        world.run(at(41));
        assert!(!world.station.is_connected());
        assert!(world.watch.is_none());
    });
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
