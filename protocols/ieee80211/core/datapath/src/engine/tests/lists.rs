//! A frame waits behind its own peer's of its own TID alone: held clients,
//! named TIDs, links that end and buffers that run out, beside others'
//! data.

use super::*;
use crate::queues::QueueSet;
use crate::record::{Attempt, publish_chosen};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

/// A user priority of each access category, the lowest category first.
const EACH: [WmmUserPriority; 4] = [
    WmmUserPriority::UP1,
    WmmUserPriority::UP0,
    WmmUserPriority::UP4,
    WmmUserPriority::UP6,
];

/// The linked peer of `$engine` at `$peer`.
macro_rules! linked {
    ($engine:expr, $peer:expr) => {
        match ap_flowing(&mut *$engine).client(Client::new($peer).unwrap()) {
            PeerPlace::Linked(linked) => linked,
            PeerPlace::Free(_) => panic!("the client is linked"),
        }
    };
}

/// Every chain on the air ends acknowledged, what may go goes, and the air
/// holds that.
fn chains_end<'id, const CLIENTS: usize, const PEERS: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, 8>,
    around: &mut Around<'id, AccessPointModel<CLIENTS>>,
) where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    for category in WmmAccessCategory::ALL {
        around.port.set_air(category, Air::Ack);
    }
    let _ = engine.transmitted(&mut around.turn());
    for category in WmmAccessCategory::ALL {
        around.port.set_air(category, Air::Hold);
    }
}

/// The network offers `client` an MSDU of every access
/// category, named from `first`.
fn offer_each<'id, const CLIENTS: usize, const PEERS: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, 8>,
    around: &mut Around<'id, AccessPointModel<CLIENTS>>,
    first: u32,
    client: [u8; 6],
) where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    for (id, tid) in (first..).zip(EACH) {
        around.net.offer(id, tid, client);
    }
    let _ = engine.offered(&mut around.turn());
}

/// Each single goes `count` times at most.
pub(super) fn transmissions<'id, L: Queues, const P: usize>(
    around: &mut Around<'id, L, P>,
    count: u8,
) {
    around.rates.plan = RetryPlan::new(RetryStage {
        rate: around.rates.plan.first().rate,
        transmissions: NonZeroU8::new(count).unwrap(),
        protection: Protection::None,
    });
}

/// The names of the MSDUs that went on the air, in their order.
fn went<'id, L: Queues, const P: usize>(around: &Around<'id, L, P>) -> Vec<u32> {
    around
        .port
        .published()
        .iter()
        .flat_map(|publication| &publication.frames)
        .filter_map(|frame| named(frame))
        .collect()
}

fn lost<'id, L: Queues, const P: usize>(around: &Around<'id, L, P>, loss: DataLoss) -> usize {
    let events = around.seen.0.iter();
    events.filter(|event| **event == Event::Lost(loss)).count()
}

/// A held client's frames, laid before it was held, wait in the port in
/// every access category, and another client's go past them; released, the
/// held client's go.
#[test]
fn a_held_clients_frames_hold_nobody_in_any_category() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        offer_each(&mut *engine, &mut around, 1, CLIENT_B);
        offer_each(&mut *engine, &mut around, 11, CLIENT_A);
        assert_eq!(laid(&around).len(), 8, "one beside each chain");
        let _ = linked!(engine, 0).hold(&mut around.turn());
        offer_each(&mut *engine, &mut around, 21, CLIENT_B);
        chains_end(&mut *engine, &mut around);
        let mut gone = went(&around);
        gone.sort_unstable();
        assert_eq!(gone, [1, 2, 3, 4, 21, 22, 23, 24]);
        assert_eq!(
            buffered(engine, &around.port, Peer::new(0).unwrap()),
            BufferedTraffic::Buffered
        );
        chains_end(&mut *engine, &mut around);
        assert_eq!(went(&around).len(), 8, "a held client's data stays");
        let _ = linked!(engine, 0).release(&mut around.turn());
        let mut gone = went(&around).split_off(8);
        gone.sort_unstable();
        assert_eq!(gone, [11, 12, 13, 14]);
        assert_eq!(
            buffered(engine, &around.port, Peer::new(0).unwrap()),
            BufferedTraffic::Clear,
            "a frame on the air waits for nothing"
        );
        assert!(around.seen.0.is_empty(), "nothing is lost");
    });
}

/// An MSDU still in the engine's queue is buffered data of its client, and
/// of no other.
#[test]
fn an_msdu_in_the_engines_queue_is_its_clients_buffered_data() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let _ = linked!(engine, 0).hold(&mut around.turn());
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert!(laid(&around).is_empty(), "nothing is laid for it");
        assert_eq!(
            buffered(engine, &around.port, Peer::new(0).unwrap()),
            BufferedTraffic::Buffered
        );
        assert_eq!(
            buffered(engine, &around.port, Peer::new(1).unwrap()),
            BufferedTraffic::Clear
        );
    });
}

/// More held clients than the port has buffers for: every one that carries
/// still gets its buffers, from the client held longest and its lowest
/// access category first. The client whose last frame was taken has nothing
/// buffered any more, so its bit in the TIM goes out.
#[test]
fn a_client_that_carries_gets_the_buffers_of_the_one_held_longest() {
    const CLIENTS: usize = 9;
    const PEERS: usize = CLIENTS + 1;
    const CARRIES: u8 = 8;
    const LONGEST: u8 = 3;
    let client = |index: u8| [2, 0, 0, 0, 0, 0x40 + index];
    running::<AccessPointModel<CLIENTS>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, CLIENTS, PEERS, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for index in 0..=CARRIES {
            let mut data = ap_flowing(&mut *engine);
            let mut place = data.client(Client::new(index).unwrap());
            if let PeerPlace::Linked(linked) = place {
                let _ = linked.unlink(&mut around.turn());
                place = data.client(Client::new(index).unwrap());
            }
            let PeerPlace::Free(free) = place else {
                panic!("the peer is free");
            };
            let _ = free.link(
                client_link(client(index)),
                Carrying::Carrying,
                &mut around.turn(),
            );
        }
        // The one that carries has a chain on the air in every category.
        offer_each(&mut *engine, &mut around, 1, client(CARRIES));
        // Seven clients fill the port, four frames each but the last, whose others would take
        // the engine's own buffers, and are held.
        for (first, index) in (5..).step_by(4).zip([LONGEST, 0, 1, 2, 4, 5]) {
            offer_each(&mut *engine, &mut around, first, client(index));
            let _ = linked!(engine, index).hold(&mut around.turn());
        }
        for (id, tid) in (29..30).zip(EACH) {
            around.net.offer(id, tid, client(6));
        }
        let _ = engine.offered(&mut around.turn());
        let _ = linked!(engine, 6).hold(&mut around.turn());
        assert_eq!(
            laid(&around).len(),
            DATA_BUFFERS_OF_AP,
            "every buffer is taken"
        );
        // Held again, it is held as long as it was.
        let _ = linked!(engine, LONGEST).hold(&mut around.turn());
        assert!(around.seen.0.is_empty());

        around.net.offer(101, WmmUserPriority::UP6, client(CARRIES));
        let _ = engine.offered(&mut around.turn());
        assert!(mpdu_of(&around, 101).is_some(), "it is laid");
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::HeldTooLong)]);
        assert!(mpdu_of(&around, 5).is_none(), "background's went");
        for kept in 6..9 {
            assert!(mpdu_of(&around, kept).is_some(), "{kept} stays");
        }
        for (id, tid) in (102..).zip(EACH.into_iter().take(2)) {
            around.net.offer(id, tid, client(CARRIES));
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(lost(&around, DataLoss::HeldTooLong), 3);
        assert_eq!(
            buffered(engine, &around.port, Peer::new(LONGEST).unwrap()),
            BufferedTraffic::Buffered,
            "voice's is left"
        );
        around.net.offer(104, WmmUserPriority::UP4, client(CARRIES));
        let _ = engine.offered(&mut around.turn());
        assert_eq!(lost(&around, DataLoss::HeldTooLong), 4);
        assert_eq!(
            buffered(engine, &around.port, Peer::new(LONGEST).unwrap()),
            BufferedTraffic::Clear,
            "its bit in the TIM goes out"
        );
        for other in [0, 1, 2, 4, 5, 6] {
            assert_eq!(
                buffered(engine, &around.port, Peer::new(other).unwrap()),
                BufferedTraffic::Buffered
            );
        }
        // Every frame of the one that carries goes, and the next buffers
        // are those its chains gave back: nobody else loses a frame.
        chains_end(&mut *engine, &mut around);
        chains_end(&mut *engine, &mut around);
        let mut gone = went(&around);
        gone.sort_unstable();
        assert_eq!(gone, [1, 2, 3, 4, 101, 102, 103, 104]);
        offer_each(&mut *engine, &mut around, 105, client(CARRIES));
        assert_eq!(lost(&around, DataLoss::HeldTooLong), 4);
    });
}

/// A link ends while its chain is on the air: what waited beside it is left
/// behind at once. The next link's frames lie in the same list behind that
/// chain, are none of its, and go when it ended, unanswered.
#[test]
fn the_next_links_frames_wait_behind_the_ended_links_chain_and_go() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        transmissions(&mut around, 3);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1, 2]);
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        assert_eq!(laid(&around), [1], "the chain on the air stays");
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the peer is free");
            };
            let _ = free.link(
                client_link(CLIENT_A),
                Carrying::Carrying,
                &mut around.turn(),
            );
        }
        around.net.offer(3, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1, 3]);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(went(&around)[..2], [1, 3], "1 is not sent again");
        assert_eq!(lost(&around, DataLoss::LeftBehind), 1);
    });
}

/// A TID named beside another TID of its access category waits for its own
/// frames alone: its number is told once its chain ended, the other's laid
/// and on the air, and the other goes on.
#[test]
fn a_named_tid_waits_for_none_of_another_tids_frames() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, WmmUserPriority::UP3, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1, 2], "each in its TID's list");
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = data.client(Client::new(0).unwrap()) else {
                panic!("the client is linked");
            };
            let NamePlace::Unnamed(unnamed) = linked.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        }
        around.net.offer(3, WmmUserPriority::UP0, CLIENT_A);
        around.net.offer(4, WmmUserPriority::UP3, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert!(
            engine.parts.0.number_of(Client::new(0).unwrap()).is_none(),
            "its own is on the air"
        );
        chains_end(&mut *engine, &mut around);
        assert_eq!(
            engine.parts.0.number_of(Client::new(0).unwrap()),
            Some((WmmUserPriority::UP0, SequenceNumber::new(1).unwrap()))
        );
        chains_end(&mut *engine, &mut around);
        assert_eq!(went(&around), [1, 2, 4], "3 waits for the name's end");
    });
}

/// A station's two TIDs of one access category share its air by their time
/// on it: at no moment is one ahead by more than the frames not yet charged,
/// the one on the air and the one laid behind it.
#[test]
fn two_tids_of_a_category_share_its_air() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<StationEngine<'_, '_, 8>>>::uninit();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let tids = [WmmUserPriority::UP0, WmmUserPriority::UP3];
        for id in 1..=8 {
            around.net.offer(id, tids[id as usize % 2], DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        for _ in 0..8 {
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Hold);
            let _ = engine.round(&mut around.turn());
        }
        let mut turns: Vec<u32> = Vec::new();
        for publication in around.port.published() {
            let of: Vec<u32> = publication.frames.iter().filter_map(|f| named(f)).collect();
            assert!(of.iter().all(|id| id % 2 == of[0] % 2), "one TID: {of:?}");
            turns.push(of[0] % 2);
        }
        let mut gone = went(&around);
        gone.sort_unstable();
        assert_eq!(gone, [1, 2, 3, 4, 5, 6, 7, 8]);
        for count in 0..=turns.len() {
            let ahead = turns[..count].iter().filter(|of| **of == 1).count();
            assert!(ahead.abs_diff(count - ahead) <= 2, "{turns:?}");
        }
    });
}

/// A client's MSDU waits in the queue for its category's place in the port,
/// which another's frame has, the air quiet under a shut gate. The other's
/// link ends: the place is free, and the MSDU is laid in that turn.
#[test]
fn a_link_that_ends_gives_its_place_to_who_waited_for_it() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1]);
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        assert_eq!(laid(&around), [2]);
    });
}

/// A frame that waited outlives its lifetime under a shut gate, and an MSDU
/// waits in the queue for its place. As the gate opens the frame is dropped,
/// nothing of the category goes in that pass, and the MSDU takes the place
/// and goes in the same turn: no later event is owed to it.
#[test]
fn a_dropped_frame_gives_its_place_to_the_msdu_that_waited_for_it() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1]);
        around.pass(AP_LIFETIME.as_micros());
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::Expired)]);
        assert_eq!(went(&around), [2]);
    });
}

/// The station's frame under the same: its TID's next MSDU takes the place.
#[test]
fn a_stations_dropped_frame_gives_its_place_to_the_next_msdu() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<StationEngine<'_, '_, 8>>>::uninit();
        let lifetime = Duration::from_millis(100);
        let (engine, mut around) = station(run, &mut slot, 4, 2, lifetime);
        let _ = close_gate!(station_flowing(&mut *engine), around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1]);
        around.pass(lifetime.as_micros());
        let _ = open_gate!(station_flowing(&mut *engine), around);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::Expired)]);
        assert_eq!(went(&around), [2]);
    });
}

/// A frame kept for its retry and another's that waits behind its chain:
/// the one of the least time on the air goes first, whichever peer it is
/// of.
#[test]
fn a_kept_frame_goes_after_a_client_of_less_air() {
    for (first, second) in [(CLIENT_A, CLIENT_B), (CLIENT_B, CLIENT_A)] {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
            let (engine, mut around) = access_point(run, &mut slot, 4);
            transmissions(&mut around, 3);
            around.net.offer(1, WmmUserPriority::UP0, first);
            let _ = engine.offered(&mut around.turn());
            around.net.offer(2, WmmUserPriority::UP0, second);
            let _ = engine.offered(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::NoAck);
            let _ = engine.transmitted(&mut around.turn());
            assert_eq!(went(&around)[..2], [1, 2]);
        });
    }
}

/// The same of a station's two TIDs of one access category.
#[test]
fn a_kept_frame_goes_after_a_tid_of_less_air() {
    let tids = [WmmUserPriority::UP0, WmmUserPriority::UP3];
    for (first, second) in [(tids[0], tids[1]), (tids[1], tids[0])] {
        running::<StationModel, _>(|run| {
            let mut slot = MaybeUninit::<RoomOf<StationEngine<'_, '_, 8>>>::uninit();
            let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
            transmissions(&mut around, 3);
            around.net.offer(1, first, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            around.net.offer(2, second, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            assert_eq!(laid(&around).len(), 2);
            around.port.set_air(BEST_EFFORT, Air::NoAck);
            let _ = engine.transmitted(&mut around.turn());
            assert_eq!(went(&around)[..2], [1, 2]);
        });
    }
}

/// A station's named TID waits for none of another TID's frames, and the
/// data's stop leaves no TID's frame that waits.
#[test]
fn a_stations_tids_wait_and_stop_each_for_itself() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<StationEngine<'_, '_, 8>>>::uninit();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP3, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, WmmUserPriority::UP3, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = data.access_point() else {
                panic!("the access point is linked");
            };
            let NamePlace::Unnamed(unnamed) = linked.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        }
        assert_eq!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT),
            Some((WmmUserPriority::UP0, SequenceNumber::ZERO)),
            "what is on the air and behind it is not its own"
        );
        let _ = station_flowing(&mut *engine).stop(&mut around.turn());
        assert_eq!(laid(&around), [1], "the chain on the air alone stays");
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
    });
}

/// A queue whose head cannot go now gives its turn to the next of its
/// category.
#[test]
fn a_queue_that_cannot_go_gives_its_turn_to_the_next() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<StationEngine<'_, '_, 8>>>::uninit();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        transmissions(&mut around, 3);
        for (id, tid) in [(1, WmmUserPriority::UP0), (2, WmmUserPriority::UP3)] {
            around.net.offer(id, tid, DESTINATION);
            let _ = engine.offered(&mut around.turn());
        }
        let _ = close_gate!(station_flowing(&mut *engine), around);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(laid(&around).len(), 2, "both wait, the air quiet");
        let mut asked = Vec::new();
        let did = publish_chosen(
            &mut around.port,
            &QueueSet::ALL,
            QueueSet::first,
            |_, queue| {
                asked.push(queue.tid());
                Attempt::Waits
            },
        );
        assert_eq!(did, Publishing::Nothing);
        assert_eq!(asked, [WmmUserPriority::UP0, WmmUserPriority::UP3]);
    });
}
