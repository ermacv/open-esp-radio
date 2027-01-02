//! What rests while the radio is elsewhere, and behind a switch that the access point announced: the
//! moves themselves are the installation's machine's.

use super::beacons::{INTERVAL, begins, on, orders, pass_to, settle, start, went};
use super::clients_commanded::{End, LONG, OPEN, ends, frame, give, order};
use super::receive::{from_client, meta, qos_data};
use super::sleep::{Beside, Two};
use super::*;
use core::task::{Context, Waker};
use oer_protocols_ieee80211_contracts_lower_mac::{
    PortRates, RadioPort, RegulatedChannel, RetunePoll, SupportedChannel,
};
use oer_protocols_ieee80211_testing_model::BeaconQueue;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use std::vec;

/// The radio is to leave over the open gate.
pub(super) fn away<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    leaves: &Leaves,
) -> Result<Rest, Stays> {
    let EngineGate::Open(open) = engine.gate_now() else {
        panic!("the gate is open");
    };
    let turn = around.turn();
    let rest = open.leaves(leaves, turn.port, turn.now)?;
    Ok(rest.and(engine.round(&mut around.turn())))
}

/// The radio leaves as `leaves` says, and the gate shuts behind what is on the air.
fn leaves<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    leaves: Leaves,
) -> Result<(), Stays> {
    let _: Rest = away(engine, around, &leaves)?;
    settle(engine, around);
    assert!(matches!(engine.gate_now(), EngineGate::Shut(_)));
    Ok(())
}

/// The gate opens as `arrival` says.
fn arrives<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, arrival: Arrival) -> Arrived {
    let live = around.live.take().expect("the radio runs");
    let EngineGate::Shut(shut) = engine.gate_now() else {
        panic!("the gate is shut");
    };
    let turn = around.turn();
    let (arrived, rest) = shut.arrives(&arrival, &live, turn.port, turn.now);
    assert_eq!(rest, Rest::Round);
    let _ = engine.round(&mut around.turn());
    around.live = Some(live);
    settle(engine, around);
    arrived
}

fn offer<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, id: u32) {
    around.net.offer(id, WmmUserPriority::UP0, CLIENT_A);
    let _ = engine.offered(&mut around.turn());
    settle(engine, around);
}

fn announced(switches: Switches) -> Announced {
    let Switches::At(announced) = switches else {
        panic!("it is announced: {switches:?}");
    };
    announced
}

/// While the station is away nothing of the access point goes and nothing is heard for it: a target
/// time passes, and data waits. It takes no attempt, no lesson and no buffer. Home again it goes on.
#[test]
fn an_access_point_rests_as_a_whole_while_the_station_is_away() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        leaves(engine, &mut around, Leaves::Station).unwrap();
        let there = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        assert_eq!(there.next_beacon, None);
        let before = around.port.published().len();
        offer(engine, &mut around, 1);
        assert_eq!(engine.deadline(), None, "no target time wakes anybody");
        around.micros = 2 * INTERVAL + 10;
        let _ = engine.due(&mut around.turn());
        around
            .port
            .land(&from_client(CLIENT_A, qos_data(1, 9)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.published().len(), before, "nothing goes");
        assert!(around.net.received.is_empty());
        assert_eq!(engine.rx_refusals().foreign, 1);
        assert_eq!(around.net.offered(), [1], "and nothing is lent a buffer");

        leaves(engine, &mut around, Leaves::Station).unwrap();
        let home = arrives(engine, &mut around, Arrival::Home);
        assert_eq!(home.next_beacon, Some(Instant::from_micros(3 * INTERVAL)));
        assert_eq!(
            went(&around, before),
            [0x88],
            "the data goes, and no late beacon"
        );
        pass_to(engine, &mut around, 3 * INTERVAL + 10);
        assert_eq!(went(&around, before), [0x88, 0x80]);
    });
}

/// From the switch on nothing of the interface goes, its data neither, until the radio has moved with
/// it: then the BSS is on the channel that it announced, and its beacons say so.
#[test]
fn an_access_point_rests_from_its_switch_until_the_radio_moved() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let announced = announced(orders(engine, &mut around, 2 * INTERVAL));
        pass_to(engine, &mut around, 2 * INTERVAL + 10);
        let before = around.port.published().len();
        offer(engine, &mut around, 1);
        assert_eq!(around.port.published().len(), before);
        // It hears its clients yet.
        around
            .port
            .land(&from_client(CLIENT_A, qos_data(1, 9)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received.len(), 1);

        leaves(engine, &mut around, Leaves::Bss(announced)).unwrap();
        let there = arrives(engine, &mut around, Arrival::There(Leaves::Bss(announced)));
        assert_eq!(there.next_beacon, Some(Instant::from_micros(3 * INTERVAL)));
        assert_eq!(went(&around, before), [0x88]);
        pass_to(engine, &mut around, 3 * INTERVAL + 10);
        let beacon = around.port.published().last().unwrap().frames[0].clone();
        let channel = beacon.windows(2).position(|element| element == [3, 1]);
        assert_eq!(beacon[channel.unwrap() + 2], 11);
        assert!(
            !beacon.windows(2).any(|element| element == [37, 3]),
            "it is over"
        );
        // The announcement was for one move.
        let again = away(engine, &mut around, &Leaves::Bss(announced));
        assert!(matches!(again, Err(Stays::Unannounced)));
    });
}

/// RF is not closed while a BSS of ours runs: its clients send as they like. The gate stays open. One that starts while
/// the radio sleeps ends the sleep.
#[test]
fn a_radio_with_a_bss_of_ours_does_not_sleep() {
    on(BeaconQueue::Apart, |engine, mut around| {
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        let stays = away(engine, &mut around, &Leaves::Sleep);
        assert!(matches!(stays, Err(Stays::Listens)));
        assert!(matches!(engine.gate_now(), EngineGate::Open(_)));
    });
}

/// The radio leaves with a BSS by its last announcement alone, and stays without closing the gate
/// else.
#[test]
fn a_bss_moves_by_its_own_last_word() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let first = announced(orders(engine, &mut around, 9 * INTERVAL));
        let second = announced(orders(engine, &mut around, 9 * INTERVAL));
        for stale in [Leaves::Home, Leaves::Bss(first)] {
            let stays = away(engine, &mut around, &stale);
            assert!(matches!(stays, Err(Stays::Unannounced)));
            assert!(matches!(engine.gate_now(), EngineGate::Open(_)));
        }
        leaves(engine, &mut around, Leaves::Bss(second)).unwrap();
        // It did not come to it: the stay goes on, and so does the announcement.
        let stayed = arrives(engine, &mut around, Arrival::Stayed);
        assert_eq!(stayed.next_beacon, Some(Instant::from_micros(INTERVAL)));
        leaves(engine, &mut around, Leaves::Bss(second)).unwrap();
    });
}

/// A switch that begins while the station is away waits for it: home again the access point rests
/// at once, and says nothing on the channel it has left, until the radio moves with it.
#[test]
fn a_switch_that_begins_in_an_absence_waits_for_its_end() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let announced = announced(orders(engine, &mut around, 2 * INTERVAL));
        leaves(engine, &mut around, Leaves::Station).unwrap();
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        offer(engine, &mut around, 1);
        let before = around.port.published().len();
        around.micros = 2 * INTERVAL + 500;
        leaves(engine, &mut around, Leaves::Station).unwrap();
        let home = arrives(engine, &mut around, Arrival::Home);
        assert_eq!((home.next_beacon, engine.deadline()), (None, None));
        assert_eq!(around.port.published().len(), before);
        leaves(engine, &mut around, Leaves::Bss(announced)).unwrap();
        let there = arrives(engine, &mut around, Arrival::There(Leaves::Bss(announced)));
        assert_eq!(there.next_beacon, Some(Instant::from_micros(3 * INTERVAL)));
        assert_eq!(went(&around, before), [0x88]);
    });
}

/// A BSS that starts behind one that stopped at its switch is on its channel.
#[test]
fn the_rest_behind_a_switch_ends_with_its_bss() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        assert_eq!(
            begins(orders(engine, &mut around, 2 * INTERVAL)),
            Some(2 * INTERVAL)
        );
        pass_to(engine, &mut around, 2 * INTERVAL + 10);
        let stop = BssCommand::Stop(BssTickets::of([(); BSS_COMMANDS]).stop);
        let _ = engine.bss(stop, &mut around.turn());
        settle(engine, &mut around);
        drop(engine.bss_ended(&mut around.port).expect("it stops"));
        let before = around.port.published().len();
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        assert_eq!(went(&around, before), [0x80]);
    });
}

/// A BSS that moves takes its group with it: what its clients are all sent waits over the move, and
/// goes at the group's rate on the new channel.
#[test]
fn a_group_goes_at_its_rate_on_the_channel_that_its_bss_moved_to() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let announced = announced(orders(engine, &mut around, 2 * INTERVAL));
        pass_to(engine, &mut around, 2 * INTERVAL + 10);
        let before = around.port.published().len();
        around.net.offer(1, WmmUserPriority::UP0, [0xff; 6]);
        let _ = engine.offered(&mut around.turn());
        leaves(engine, &mut around, Leaves::Bss(announced)).unwrap();
        tuned(&mut around, 11);
        assert_eq!(around.port.published().len(), before, "it waits");
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Bss(announced)));
        let published = around.port.published();
        let went = published[before..]
            .iter()
            .find(|went| went.frames[0][4..10] == [0xff; 6]);
        let went = went.expect("the group's frame goes");
        assert_eq!(went.rate, PhyRate::Legacy(LegacyRate::Ofdm6M));
        assert_eq!(around.port.channel().number(), 11);
    });
}

/// The controller gives a frame of this tag that `goes` so.
fn gives<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, (goes, tag): (FrameGoes, u8)) {
    let order = FrameOrder {
        goes,
        ..order(FrameClass::Management, OPEN)
    };
    let frame = frame(around, order, tag);
    give(engine, around, (0, FrameTo::Nobodys), frame);
    settle(engine, around);
}

/// What waits for home, or for a third channel, keeps none back that is where it goes; and the
/// frames for one place go in the order they were given, whichever line each has, also behind one
/// that nobody answered.
#[test]
fn a_frame_passes_those_for_other_places_and_none_for_its_own() {
    on(BeaconQueue::Apart, |engine, mut around| {
        let sent = |around: &Beside<'_>| -> Vec<u8> {
            let published = around.port.published().iter();
            published
                .map(|went| *went.frames[0].last().unwrap())
                .collect()
        };
        let on = |number| FrameGoes::On(Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap());
        let home = around.port.channel().number();
        leaves(engine, &mut around, Leaves::Station).unwrap();
        // Beside the port's own channel until it is tuned: nothing of these goes yet.
        for (at, goes, tag) in [
            (3, FrameGoes::Home, 1),
            (2, on(11), 2),
            (1, on(3), 3),
            (0, on(3), 4),
        ] {
            let order = FrameOrder {
                goes,
                ..order(FrameClass::Management, OPEN)
            };
            let frame = frame(&mut around, order, tag);
            give(engine, &mut around, (at, FrameTo::Nobodys), frame);
        }
        assert_eq!(sent(&around), vec![]);
        around.port.set_air(WmmAccessCategory::Voice, Air::NoAck);
        tuned(&mut around, 3);
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        let _ = engine.transmitted(&mut around.turn());
        settle(engine, &mut around);
        assert_eq!(sent(&around), [3, 3, 4, 4], "each as often as it goes");
        around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, 11);
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        settle(engine, &mut around);
        assert_eq!(sent(&around)[4..], [2]);
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, home);
        let _ = arrives(engine, &mut around, Arrival::Home);
        settle(engine, &mut around);
        assert_eq!(sent(&around)[5..], [1]);
    });
}

/// The port runs on channel `number` now.
fn tuned(around: &mut Beside<'_>, number: u8) {
    tuned_to(
        around,
        Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap(),
    );
}

/// The port runs on `to` now.
pub(super) fn tuned_to<L: Queues>(around: &mut Around<'_, L>, to: Channel) {
    let live = around.live.take().expect("the radio runs");
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(to))
        .unwrap();
    let to = SupportedChannel::new(permitted).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let retuning = around
        .port
        .retune(live, to, Instant::from_micros(around.micros));
    let Ok(RetunePoll::Running(live)) =
        around
            .port
            .poll_retune(retuning, &mut cx, Instant::from_micros(around.micros))
    else {
        panic!("the model tunes at once");
    };
    around.live = Some(live);
}

/// A frame for a channel goes while the radio stands there: one laid before the move waits for it, one
/// that is late goes on no other channel and ends by its time, and one for the channel at home needs
/// no move. One for home waits for that.
#[test]
fn a_frame_goes_on_the_channel_that_it_is_for() {
    on(BeaconQueue::Apart, |engine, mut around| {
        let sent = |around: &Beside<'_>| -> Vec<u8> {
            let published = around.port.published().iter();
            published
                .map(|went| *went.frames[0].last().unwrap())
                .collect()
        };
        let on = |number| FrameGoes::On(Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap());
        let home = around.port.channel().number();
        assert!(![3, 11].contains(&home));
        let delivered = [End::Frame(0, FrameEnd::Delivered)];
        gives(engine, &mut around, (on(3), 1));
        assert_eq!((sent(&around), ends(engine, &mut around)), (vec![], vec![]));
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, 3);
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        assert_eq!(ends(engine, &mut around), delivered);
        gives(engine, &mut around, (FrameGoes::Home, 2));
        assert_eq!(
            (sent(&around), ends(engine, &mut around)),
            (vec![1], vec![])
        );
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, home);
        let _ = arrives(engine, &mut around, Arrival::Home);
        assert_eq!(sent(&around), [1, 2]);
        assert_eq!(ends(engine, &mut around), delivered);
        // A scan of the channel at home is the same frame without a move.
        gives(engine, &mut around, (on(home), 4));
        assert_eq!(sent(&around), [1, 2, 4]);
        assert_eq!(ends(engine, &mut around), delivered);
        // The move that it was laid for never began, and the next one goes elsewhere.
        gives(engine, &mut around, (on(3), 3));
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, 11);
        let _ = arrives(engine, &mut around, Arrival::There(Leaves::Station));
        assert_eq!(
            (sent(&around), ends(engine, &mut around)),
            (vec![1, 2, 4], vec![])
        );
        pass_to(engine, &mut around, LONG.as_micros());
        let over = End::Frame(0, FrameEnd::NotSent(Unsent::Over));
        assert_eq!(ends(engine, &mut around), [over]);
        leaves(engine, &mut around, Leaves::Station).unwrap();
        tuned(&mut around, home);
        let _ = arrives(engine, &mut around, Arrival::Home);
    });
}
