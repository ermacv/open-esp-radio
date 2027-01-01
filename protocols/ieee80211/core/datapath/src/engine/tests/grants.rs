//! What happens between a grant and its answer: the network is another task, and a link's
//! end, a key, a hold, a name or a stop may come first.

use super::receive::{on_protected, refusals};
use super::renewal::{ends, last_sent, renew};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::TxEstimate;
use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP3: WmmUserPriority = WmmUserPriority::UP3;

std::thread_local! {
    /// The walks of this test's engine over all of the port's buffers.
    pub(in crate::engine) static BOOK_WALKS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// The queues that a grant did not ask, each of which the reference refused.
    pub(in crate::engine) static PASSED_OVER: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

type Engine<'r, 'id> = StationEngine<'r, 'id, 4>;

/// A station whose network answers when the test says so.
fn on_later(test: impl for<'e, 'id> FnOnce(&'e mut Engine<'e, 'id>, Around<'id, StationModel>)) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Engine<'_, '_>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.pace = Pace::Later;
        test(engine, around);
    });
}

fn out(around: &Around<'_, StationModel>) -> usize {
    around.port.rooms_out().get()
}

/// The network answers its oldest grant, and the engine takes the answer.
fn answered<'id, const LENT: usize>(
    engine: &mut StationEngine<'_, 'id, LENT>,
    around: &mut Around<'id, StationModel>,
) -> Rest {
    around.net.answer_oldest();
    engine.offered(&mut around.turn())
}

fn unlink<'id>(engine: &mut Engine<'_, 'id>, around: &mut Around<'id, StationModel>) {
    let mut data = station_flowing(engine);
    let PeerPlace::Linked(peer) = data.access_point() else {
        panic!("the access point is linked");
    };
    let _ = peer.unlink(&mut around.turn());
}

fn link<'id>(engine: &mut Engine<'_, 'id>, around: &mut Around<'id, StationModel>) {
    let mut data = station_flowing(engine);
    let PeerPlace::Free(free) = data.access_point() else {
        panic!("the access point is free");
    };
    let _ = free.link(
        station_link(2, HOUR),
        Carrying::Carrying,
        &mut around.turn(),
    );
}

/// A queue that only asked is granted one buffer. The answer says how many wait, and as many are
/// granted at once, but for the most that may be out and what the next publication takes; what is
/// written goes in the order of the grants, and no buffer comes back unused.
#[test]
fn a_run_of_grants_is_as_long_as_what_waits_and_what_may_be_out() {
    for (waits, granted) in [(2, 1), (4, 3), (9, 4)] {
        on_later(|engine, mut around| {
            linked(&mut *engine, |peer| agree(peer, UP0, 8, &mut around));
            for id in 1..=waits {
                around.net.offer(id, UP0, DESTINATION);
            }
            assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
            assert_eq!(out(&around), 1, "one is certain");
            let _ = answered(engine, &mut around);
            assert_eq!(around.port.published().len(), 1, "it waits for no other");
            assert_eq!(out(&around), granted, "of {waits}");
            let mut answers = 1;
            while out(&around) > 0 {
                let _ = answered(engine, &mut around);
                answers += 1;
                if out(&around) == 0 {
                    ends(engine, &mut around, Air::Ack);
                }
            }
            assert_eq!(answers, waits, "each buffer had its frame");
            assert_eq!(first_sequence(&around, 1), 1);
        });
    }
}

/// What the budget of a section leaves of a run is owed a round, which goes on with it: what waits is
/// known, and no answer has to come first.
#[test]
fn a_run_past_the_budget_goes_on_in_the_round_that_is_owed() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 2, 2, HOUR);
        around.net.pace = Pace::Later;
        linked(&mut *engine, |peer| agree(peer, UP0, 8, &mut around));
        for id in 1..=7 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.net.answer_oldest();
        for (now_out, rest) in [(2, Rest::Round), (4, Rest::Round), (6, Rest::Event)] {
            assert_eq!(engine.round(&mut around.turn()), rest);
            assert_eq!(out(&around), now_out);
        }
    });
}

/// A queue that asks behind the end of the budget is owed a round.
#[test]
fn a_queue_past_the_budget_is_owed_a_round() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Engine<'_, '_>>>::new();
        let (engine, mut around) = station(run, &mut slot, 2, 2, HOUR);
        around.net.pace = Pace::Later;
        around.net.offer(1, UP0, DESTINATION);
        around.net.offer(2, WmmUserPriority::UP6, DESTINATION);
        around.net.offer(3, WmmUserPriority::UP1, DESTINATION);
        assert_eq!(engine.offered(&mut around.turn()), Rest::Round);
        assert_eq!(out(&around), 2);
        assert_eq!(engine.round(&mut around.turn()), Rest::Event);
        assert_eq!(out(&around), 3);
    });
}

/// A work raised just after the network said that no more waits is granted: "no more"
/// takes no bit. The two cross on their lanes: the engine reads the raise first.
#[test]
fn a_raise_beside_an_answer_that_says_no_more_is_not_lost() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.answer_oldest();
        around.net.offer(2, UP0, DESTINATION);
        let unread = core::mem::take(&mut around.net.answers);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 1, "1's, whose answer is not read");
        around.net.answers = unread;
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around), [1]);
        assert_eq!(out(&around), 1, "2 is granted");
    });
}

/// A link ends while its buffer is with the network: the frame that comes back is laid
/// nowhere and told as left behind, the buffer is free, and the next link begins with
/// nothing lent, though the old one's buffers count among those that are out.
#[test]
fn a_frame_written_for_a_link_that_ended_is_left_behind() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 1);
        // Written before the end, read after it.
        around.net.answer_oldest();
        unlink(engine, &mut around);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        assert_eq!(out(&around), 0);

        link(engine, &mut around);
        around.net.offer(2, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        unlink(engine, &mut around);
        link(engine, &mut around);
        around.net.offer(3, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 2, "the ended link's and its own");
        // The ended link's grant finds 3, and its frame goes nowhere.
        let _ = answered(engine, &mut around);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind); 2]);
        assert!(laid(&around).is_empty());
        let _ = answered(engine, &mut around);
        assert_eq!(out(&around), 0);
    });
}

/// A key is renewed while a buffer is with the network. The frame is laid with the front
/// it was lent with, under the key installed at that moment, and goes under the new one's
/// first number.
#[test]
fn a_frame_written_while_its_key_is_renewed_goes_under_the_new_one() {
    for before_the_write in [true, false] {
        on_protected(|engine, mut around| {
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            around.net.pace = Pace::Later;
            around.net.offer(2, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            assert_eq!(out(&around), 1);
            renew(engine, &mut around);
            if before_the_write {
                let _ = answered(engine, &mut around);
                assert_eq!(laid(&around), [1, 2]);
                ends(engine, &mut around, Air::Ack);
            } else {
                ends(engine, &mut around, Air::Ack);
                assert_eq!(out(&around), 1, "the renewal disowns nothing");
                let _ = answered(engine, &mut around);
            }
            assert_eq!(last_sent(&around), [(1, 1, false, Some(2))]);
            assert!(around.seen.0.is_empty());
            assert_eq!(refusals(engine).replayed, 0);
        });
    }
}

/// A key is removed while a buffer is with the network: its frame is lost, and none goes
/// open.
#[test]
fn a_frame_written_for_a_key_that_was_removed_is_lost() {
    on_protected(|engine, mut around| {
        around.net.pace = Pace::Later;
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = remove_key(engine, &mut around);
        let _ = answered(engine, &mut around);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        assert!(around.port.published().is_empty() && laid(&around).is_empty());
    });
}

/// The link is held while a buffer is with the network: its frame is laid and waits, and
/// goes with the release; nothing more is granted meanwhile.
#[test]
fn a_frame_written_for_a_held_link_waits_for_its_release() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.net.offer(2, UP0, DESTINATION);
        let _ = answered(engine, &mut around);
        assert_eq!(laid(&around), [1]);
        assert_eq!(out(&around), 0, "2 is not granted");
        assert!(around.port.published().is_empty());
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        assert_eq!(around.port.published().len(), 1);
        assert_eq!(out(&around), 1, "2 is granted now");
    });
}

/// A TID is named while a buffer is with the network: its number is told once that came
/// back, past the one its frame took.
#[test]
fn a_named_tids_number_waits_for_what_is_being_written() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
        });
        assert!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none(),
            "a frame of it is being written"
        );
        let _ = answered(engine, &mut around);
        assert!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none(),
            "it is on the air"
        );
        ends(engine, &mut around, Air::Ack);
        assert_eq!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT),
            Some((UP0, SequenceNumber::new(1).unwrap()))
        );
    });
}

/// Its last buffer comes back unused: the number is told in the call that takes the buffer.
#[test]
fn a_named_tids_number_is_told_as_its_last_buffer_comes_back_unused() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
        });
        assert!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none(),
            "a buffer of it is out"
        );
        around.net.decline_oldest();
        assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
        assert_eq!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT),
            Some((UP0, SequenceNumber::ZERO))
        );
    });
}

/// The data stops while buffers are with the network: the stop waits for none, each comes
/// back in stopped data and goes nowhere, and the port's memory is home only then.
#[test]
fn a_stop_waits_for_no_buffer_and_the_memory_for_each() {
    on_later(|engine, mut around| {
        for (id, priority) in [(1, UP0), (2, WmmUserPriority::UP6)] {
            around.net.offer(id, priority, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 2);
        around.net.answer_oldest();
        let _ = stop_data!(engine, &mut around.turn());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
        let home = |around: &mut Around<'_, StationModel>| {
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            oer_protocols_ieee80211_contracts_lower_mac::RadioPort::poll_units_home(
                &mut around.port,
                &mut cx,
            )
            .is_ready()
        };
        let _ = engine.offered(&mut around.turn());
        assert!(!home(&mut around), "one is with the network");
        let _ = answered(engine, &mut around);
        assert!(home(&mut around));
        // The network ended the other's MSDU as the link ended.
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
    });
}

/// Admission control closes best effort's better neighbour, so two priorities the network
/// asks for go one way: a grant is for both, and neither waits behind the other.
#[test]
fn a_grant_names_every_priority_that_goes_its_way() {
    on_later(|engine, mut around| {
        unlink(engine, &mut around);
        let mut to = station_link(2, HOUR);
        let standard = WmmParameterSet::WMM_DEFAULT;
        // In the order of the ACIs, as the element has them.
        let records = [
            WmmAccessCategory::BestEffort,
            WmmAccessCategory::Background,
            WmmAccessCategory::Video,
            WmmAccessCategory::Voice,
        ]
        .map(|category| {
            let mut record = standard.access_category(category);
            record.admission_control_mandatory = category == WmmAccessCategory::Video;
            record
        });
        let set = WmmParameterSet::new(
            oer_portable_values_bounded::bits::U8::constant::<0>(),
            standard.uapsd,
            records,
        );
        to.bss.edca = SupportedEdca::new(EdcaParameterSet::from_wmm(set)).unwrap();
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("the access point is free");
            };
            let _ = free.link(to, Carrying::Carrying, &mut around.turn());
        }
        let lowered = [WmmUserPriority::UP4, WmmUserPriority::UP5];
        let tids = lowered.map(|asked| engine.parts.0.plane.tid(PeerOf::ACCESS_POINT, asked));
        assert_eq!(tids[0], tids[1], "both are lowered to one");
        for (id, asked) in (1..).zip(lowered) {
            around.net.offer(id, asked, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 1);
        let granted = around.net.held[0].priorities();
        assert!(lowered.iter().all(|asked| granted.has(*asked)));
        let _ = answered(engine, &mut around);
        let _ = answered(engine, &mut around);
        assert_eq!(laid(&around), [1, 2]);
    });
}

/// A busy queue's bit falls at each grant and rises with each frame that says more waits.
/// It does not begin anew by that: the queue that had less air keeps what it is owed.
#[test]
fn a_busy_queue_whose_bit_falls_keeps_the_air_it_is_owed() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let queue = |peer: u8| QueueId::new(Peer::new(peer).unwrap(), UP0);
        for id in 0..8 {
            around.net.offer(1 + id, UP0, CLIENT_A);
            around.net.offer(11 + id, UP0, CLIENT_B);
        }
        let _ = engine.offered(&mut around.turn());
        // B took much of the air before: A is owed the next ones.
        engine
            .queues
            .charge(queue(1), TxEstimate::Estimated(Duration::from_millis(50)));
        for _ in 0..5 {
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Hold);
        }
        let went: Vec<_> = around.port.published()[2..]
            .iter()
            .filter_map(|went| named(&went.frames[0]))
            .collect();
        assert!(went.iter().all(|id| *id <= 8), "A's alone: {went:?}");
    });
}

/// The other TID of the category is granted nothing while a frame of the first is being
/// written: it has the next publication.
#[test]
fn a_queue_being_written_for_has_its_categorys_next_publication() {
    on_later(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, UP3, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 1);
        let _ = answered(engine, &mut around);
        assert_eq!(out(&around), 1, "1 went, and 2 is granted beside it");
        assert!(around.net.held[0].priorities().has(UP3));
    });
}

/// The port's buffers are gone over for a buffer that somebody waits for, once a look, and for nobody
/// else: not as an answer is laid behind which nothing waits, nor at a chain's end.
#[test]
fn the_buffers_that_are_out_are_counted_only_where_somebody_waits() {
    let walks = || BOOK_WALKS.with(core::cell::Cell::get);
    on_later(|engine, mut around| {
        let _ = engine.offered(&mut around.turn());
        assert_eq!(walks(), 0, "nobody asked");
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 1);
        assert_eq!(walks(), 1, "one look, and none behind the grant");
        let _ = answered(engine, &mut around);
        ends(engine, &mut around, Air::Ack);
        assert!(laid(&around).is_empty(), "it went");
        assert_eq!(walks(), 1, "nothing more waits");
    });
}
