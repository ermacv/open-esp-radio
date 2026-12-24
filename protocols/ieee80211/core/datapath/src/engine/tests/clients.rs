//! An access point's clients are sent as a station's access point is: each
//! by its own agreements, limits and window, in one interface's contention.

use super::*;

/// The linked client of `engine` at `$peer`.
macro_rules! linked {
    ($engine:expr, $peer:expr) => {
        match ap_flowing(&mut *$engine).client(Client::new($peer).unwrap()) {
            PeerPlace::Linked(linked) => linked,
            PeerPlace::Free(_) => panic!("the client is linked"),
        }
    };
}

const UP0: WmmUserPriority = WmmUserPriority::UP0;

/// Client `peer`'s UP0 has a transmit agreement of `size`.
pub(super) fn agree<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    peer: u8,
    size: u16,
) {
    let mut data = ap_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.client(Client::new(peer).unwrap()) else {
        panic!("the client is linked");
    };
    let NamePlace::Unnamed(unnamed) = linked.naming() else {
        panic!("no TID is named");
    };
    let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
    let NamePlace::Named(named) = linked.naming() else {
        panic!("the TID's places hold nothing of it: its number is told at once");
    };
    let _ = named.tx_agreement(granted(size), &mut around.turn());
}

/// Client `peer`, at `client`, is offered the MSDUs `ids` while it is held:
/// released, they go together where they may.
fn offer_together<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    (peer, client): (u8, [u8; 6]),
    ids: core::ops::RangeInclusive<u32>,
) {
    let _ = linked!(engine, peer).hold(&mut around.turn());
    for id in ids {
        around.net.offer(id, UP0, client);
    }
    let _ = engine.offered(&mut around.turn());
    let _ = linked!(engine, peer).release(&mut around.turn());
}

/// The chain on the air in best effort ends as `air` says, and what goes
/// after it is held on the air.
fn ends<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    air: Air,
) {
    around.port.set_air(BEST_EFFORT, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Hold);
}

/// The MSDUs of the `index`th publication, by name.
fn publication(around: &Around<'_, AccessPointModel<2>>, index: usize) -> Vec<u32> {
    let frames = around.port.published()[index].frames.iter();
    frames.filter_map(|frame| named(frame)).collect()
}

/// The receiver, the transmitter and the source an MPDU names.
fn addresses(mpdu: &[u8]) -> (&[u8], &[u8], &[u8]) {
    (&mpdu[4..10], &mpdu[10..16], &mpdu[16..22])
}

/// A client under an agreement has its MSDUs in one A-MPDU, addressed to it
/// from the access point; one without has them one by one; and a chain has
/// one client's frames alone.
#[test]
fn a_client_under_an_agreement_is_sent_an_aggregate_and_another_singles() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        agree(engine, &mut around, 0, 8);
        offer_together(engine, &mut around, (0, CLIENT_A), 1..=3);
        assert_eq!(publication(&around, 0), [1, 2, 3]);
        for frame in &around.port.published()[0].frames {
            let (receiver, transmitter, source) = addresses(frame);
            assert_eq!(receiver, CLIENT_A);
            assert_eq!(transmitter, ACCESS_POINT_ADDRESS);
            assert_eq!(source, STATION, "the MSDU's own source");
        }
        offer_together(engine, &mut around, (1, CLIENT_B), 11..=12);
        for _ in 0..3 {
            ends(engine, &mut around, Air::Ack);
        }
        assert_eq!(publication(&around, 1), [11]);
        assert_eq!(publication(&around, 2), [12]);
        assert_eq!(around.port.published().len(), 3);
    });
}

/// The rate policy is asked of the client and the TID whose frames go.
#[test]
fn a_clients_rates_are_asked_of_that_client() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        agree(engine, &mut around, 1, 8);
        offer_together(engine, &mut around, (1, CLIENT_B), 1..=2);
        assert!(!around.rates.asked.is_empty());
        assert!(around.rates.asked.iter().all(|asked| *asked == (1, UP0)));
        around.rates.asked.clear();
        ends(engine, &mut around, Air::Ack);
        around.net.offer(3, WmmUserPriority::UP5, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.rates.asked, [(0, WmmUserPriority::UP5)]);
        around.rates.asked.clear();
        around.net.offer(4, WmmUserPriority::UP6, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.rates.asked, [(1, WmmUserPriority::UP6)]);
    });
}

/// What a BlockAck of one client missed is retried by that client's rule;
/// given up, it owes that client a BlockAckReq to its window's new head, and
/// the other client's window stays where it is.
#[test]
fn a_clients_miss_moves_its_own_window_alone() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        agree(engine, &mut around, 0, 8);
        agree(engine, &mut around, 1, 8);
        offer_together(engine, &mut around, (1, CLIENT_B), 1..=3);
        // Frames 2 and 3 missed: they go again, together.
        first_only(&mut around);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(publication(&around, 1), [2, 3]);
        assert!(take_own(&mut around).is_empty());
        // Past their lifetime they are given up.
        around.pass(AP_LIFETIME.as_micros());
        around.port.acknowledge(FrameSet::EMPTY);
        ends(engine, &mut around, Air::Ack);
        let expired = Event::Lost(DataLoss::Expired);
        assert_eq!(around.seen.0.iter().filter(|e| **e == expired).count(), 2);
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_B, Own::Request(0, 3))]
        );
    });
}

/// A client leaves while its aggregate is on the air: what the aggregate
/// missed goes home and teaches nothing, and the other client's agreement
/// goes on as it was.
#[test]
fn a_client_that_leaves_takes_nothing_of_the_others_agreement() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        agree(engine, &mut around, 0, 8);
        agree(engine, &mut around, 1, 8);
        offer_together(engine, &mut around, (0, CLIENT_A), 1..=3);
        offer_together(engine, &mut around, (1, CLIENT_B), 11..=13);
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        first_only(&mut around);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(around.rates.lessons, 0, "an ended link teaches nothing");
        assert_eq!(publication(&around, 1), [11, 12, 13]);
        first_only(&mut around);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(around.rates.lessons, 1);
        assert_eq!(publication(&around, 2), [12, 13], "client B's go again");
    });
}

/// An agreement ends: the client's MSDUs go one by one from then on.
#[test]
fn a_client_whose_agreement_ended_is_sent_singles() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        agree(engine, &mut around, 0, 8);
        agree(engine, &mut around, 1, 8);
        let _ = linked!(engine, 0).tx_agreement_ended(UP0, &mut around.turn());
        offer_together(engine, &mut around, (0, CLIENT_A), 1..=2);
        assert_eq!(publication(&around, 0), [1]);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(publication(&around, 1), [2]);
        ends(engine, &mut around, Air::Ack);
        offer_together(engine, &mut around, (1, CLIENT_B), 11..=12);
        assert_eq!(publication(&around, 2), [11, 12], "the other's holds");
    });
}

/// A client whose link is protected is sent nothing while the engine has no
/// key of it: its MSDUs wait, and none goes open.
#[test]
fn a_protected_clients_data_waits_while_it_has_no_key() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        let mut protected = client_link(CLIENT_A);
        protected.data.header = DataHeaderTemplate::to_client(
            IndividualAddress::new(Eui48::new(CLIENT_A)).unwrap(),
            access_point_address(),
            PeerQos::Qos,
            LinkProtection::Ccmp,
        );
        let mut data = ap_flowing(&mut *engine);
        let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
            panic!("the client left");
        };
        let _ = free.link(protected, Carrying::Carrying, &mut around.turn());
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.offered(), [1]);
        assert_eq!(around.port.rooms_out().get(), 0);
        assert!(around.port.published().is_empty());
    });
}

/// Everything that is not QoS Data to one client is numbered by one counter of the interface: Data
/// to two clients without QoS and to the group, each once and in the order it is laid (IEEE Std
/// 802.11-2024, 10.3.2.14.2).
#[test]
fn clients_without_qos_and_the_group_share_one_row_of_numbers() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        for (peer, client) in [(0, CLIENT_A), (1, CLIENT_B)] {
            let _ = linked!(engine, peer).unlink(&mut around.turn());
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.client(Client::new(peer).unwrap()) else {
                panic!("the client left");
            };
            let mut link = client_link(client);
            link.data.header = DataHeaderTemplate::to_client(
                IndividualAddress::new(Eui48::new(client)).unwrap(),
                access_point_address(),
                PeerQos::NonQos,
                LinkProtection::Open,
            );
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        super::group::link(engine, &mut around, LinkProtection::Open);
        for (id, to) in [
            (1, CLIENT_A),
            (2, super::group::ALL),
            (3, CLIENT_B),
            (4, CLIENT_A),
        ] {
            around.net.offer(id, UP0, to);
            let _ = engine.offered(&mut around.turn());
            ends(engine, &mut around, Air::Ack);
        }
        while !laid(&around).is_empty() {
            ends(engine, &mut around, Air::Ack);
        }
        let numbers: Vec<_> = (0..around.port.published().len())
            .map(|index| first_sequence(&around, index))
            .collect();
        assert_eq!(numbers, [0, 1, 2, 3]);
    });
}
