//! What a client that sleeps, or a peer that is gone, costs the others, and they it: on an
//! engine of both interfaces, whose peers share the buffers and the air.

use super::both::{BothEngine, Layout, OWN, both, ends, flowing, linked, went};
use super::*;
use oer_protocols_ieee80211_core_upper_mac::protection::{BssProtection, TxopRtsThreshold};
use oer_protocols_ieee80211_wire::he::HeTxopDurationRtsThreshold;

const UP0: WmmUserPriority = WmmUserPriority::UP0;

fn on_both(act: impl for<'e, 'id> FnOnce(&'e mut BothEngine<'e, 'id>, Around<'id, Layout>)) {
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<BothEngine<'_, '_>>>::uninit();
        let (engine, around, ..) = both(run, &mut slot);
        act(engine, around);
    });
}

/// Client A polls.
fn polls<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>) {
    let poll = super::receive::ps_poll(1, OWN, CLIENT_A);
    around.port.land(&poll, super::receive::meta());
    let mut rest = engine.received(&mut around.turn());
    while rest == Rest::Round {
        rest = engine.round(&mut around.turn());
    }
}

/// Offer `ids` to `destination`, and lay what may be laid.
fn offer<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    destination: [u8; 6],
    ids: core::ops::Range<u32>,
) {
    for id in ids {
        around.net.offer(id, UP0, destination);
    }
    let mut rest = engine.offered(&mut around.turn());
    while rest == Rest::Round {
        rest = engine.round(&mut around.turn());
    }
}

/// `$linked` has a transmit agreement of UP0 of `$size` from its next number.
macro_rules! agrees {
    ($linked:expr, $size:expr, $around:expr) => {{
        let NamePlace::Unnamed(unnamed) = $linked.naming() else {
            panic!("no TID is named");
        };
        let _ = unnamed.name(UP0, &mut $around.turn()).unwrap();
        let NamePlace::Named(named) = $linked.naming() else {
            panic!("nothing of the TID is laid");
        };
        let _ = named.tx_agreement(granted($size), &mut $around.turn());
    }};
}

/// Client B's chain is on the air and behind it lie the MSDUs of client A, `ids`, under a
/// window of `size`: A falls asleep over them.
fn asleep<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    size: u16,
    ids: core::ops::Range<u32>,
) {
    linked!(engine, 0, |mut client| agrees!(client, size, around));
    offer(engine, around, CLIENT_B, 90..91);
    offer(engine, around, CLIENT_A, ids);
    linked!(engine, 0, |mut client| {
        let _ = client.hold(&mut around.turn());
    });
}

/// Every buffer has a frame of best effort: one of client B, on the air, and the rest of
/// client A, from 100 on, which falls asleep over them.
fn asleep_on_every_buffer<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>) {
    linked!(engine, 0, |mut client| agrees!(client, 64, around));
    offer(engine, around, CLIENT_B, 90..91);
    offer(
        engine,
        around,
        CLIENT_A,
        100..99 + DATA_BUFFERS_OF_BOTH as u32,
    );
    assert_eq!(laid(around).len(), DATA_BUFFERS_OF_BOTH);
    let mut asleep = super::receive::uplink(0x1148, CLIENT_A);
    asleep[4..10].copy_from_slice(&OWN);
    around.port.land(&asleep, super::receive::meta());
    let _ = engine.received(&mut around.turn());
}

fn held_too_long(around: &Around<'_, Layout>) -> usize {
    let seen = around.seen.0.iter();
    seen.filter(|event| **event == Event::Lost(DataLoss::HeldTooLong))
        .count()
}

/// The station needs every buffer, and a sleeping client's whole window is given up. Awake
/// again the client gets what comes next: its window went past each frame that went, and it is
/// owed a BlockAckReq to the new head.
#[test]
fn a_window_goes_past_the_frames_given_up_for_their_buffers() {
    on_both(|engine, mut around| {
        const WINDOW: u32 = 8;
        asleep(engine, &mut around, 8, 100..100 + WINDOW);
        linked!(engine, up, |mut peer| agrees!(peer, 64, around));
        let buffers = DATA_BUFFERS_OF_BOTH as u32;
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..1 + buffers);
        assert_eq!(held_too_long(&around), WINDOW as usize);
        linked!(engine, 0, |mut client| {
            let _ = client.release(&mut around.turn());
        });
        ends(engine, &mut around, Air::Ack);
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(CLIENT_A, Own::Request(0, WINDOW as u16))],
            "the window's head is the next number"
        );
        offer(engine, &mut around, CLIENT_A, 120..121);
        for _ in 0..4 {
            ends(engine, &mut around, Air::Ack);
        }
        assert!(went(&around).contains(&120), "{:?}", went(&around));
        assert!(around.net.offered().is_empty());
    });
}

/// A client falls asleep with a chain on the air and frames behind it. While the chain is out
/// none is given up: the window would pass what the chain carries.
#[test]
fn a_chain_on_the_air_keeps_the_frames_behind_it() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |mut client| agrees!(client, 64, around));
        let buffers = DATA_BUFFERS_OF_BOTH as u32;
        offer(engine, &mut around, CLIENT_A, 100..101);
        offer(engine, &mut around, CLIENT_A, 101..100 + buffers);
        assert_eq!(went(&around), [100]);
        linked!(engine, 0, |mut client| {
            let _ = client.hold(&mut around.turn());
        });
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        assert_eq!(held_too_long(&around), 0);
        assert_eq!(around.net.offered(), [1], "it waits for the chain's end");
        // The chain misses: its frame is the oldest again, and it is the one that goes.
        ends(engine, &mut around, Air::NoAck);
        assert_eq!(went(&around), [100, 1]);
    });
}

/// One MSDU costs a sleeping client one frame, however many buffers a turn lends: what may
/// wait beside it is not known. As many as wait cost as many.
#[test]
fn a_sleeping_client_loses_a_frame_an_msdu() {
    for (agrees, waiting) in [(false, 1), (true, 1), (true, 6)] {
        on_both(|engine, mut around| {
            let buffers = DATA_BUFFERS_OF_BOTH as u32;
            asleep(engine, &mut around, 64, 100..100 + buffers);
            assert_eq!(laid(&around).len(), DATA_BUFFERS_OF_BOTH);
            if agrees {
                linked!(engine, up, |mut peer| agrees!(peer, 64, around));
            }
            offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..1 + waiting);
            assert_eq!(held_too_long(&around), waiting as usize);
            let waits = around.net.offered();
            assert!(waits.iter().all(|id| *id >= 100), "each has its buffer");
        });
    }
}

/// The station's access point is gone: no CTS answers its RTS. Its attempts are charged, and
/// the client has its turns of the air.
#[test]
fn a_peer_that_answers_no_rts_does_not_keep_the_others_out() {
    on_both(|engine, mut around| {
        plans(
            engine,
            RetryPlan::new(RetryStage {
                rate: SINGLE,
                transmissions: NonZeroU8::new(40).unwrap(),
            }),
        );
        // Every exchange lasts longer than 32 us, so each begins with an RTS.
        engine.parts.0.plane.protects(
            BssProtection {
                he_txop_rts_threshold: TxopRtsThreshold::At(
                    HeTxopDurationRtsThreshold::new(1).unwrap(),
                ),
                ..BssProtection::UNPROTECTED
            },
            &mut around.port,
        );
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..3);
        offer(engine, &mut around, CLIENT_A, 100..110);
        for _ in 0..30 {
            let of_station = went(&around).last().is_some_and(|id| *id < 100);
            let air = if of_station { Air::NoCts } else { Air::Ack };
            ends(engine, &mut around, air);
        }
        let went = went(&around);
        let of_client = went.iter().filter(|id| **id >= 100).count();
        assert_eq!(of_client, 10, "all of them went: {went:?}");
        let published = around.port.published().iter();
        for one in published.filter(|one| one.frames[0][4..10] == ACCESS_POINT_ADDRESS) {
            assert!(matches!(one.protection, Protection::RtsCts { .. }));
        }
    });
}

/// The last run ended with a widened window. The next begins at the least, as the first did.
#[test]
fn a_run_begins_with_the_least_contention_window() {
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<BothEngine<'_, '_>>>::uninit();
        let (engine, mut around, mut right) = both(run, &mut slot);
        super::lists::transmissions(engine, 8);
        offer(engine, &mut around, CLIENT_A, 100..101);
        for _ in 0..3 {
            ends(engine, &mut around, Air::NoAck);
        }
        let backoffs = |around: &Around<'_, Layout>| -> Vec<u16> {
            let published = around.port.published().iter();
            published.map(|went| went.backoff.get()).collect()
        };
        assert_eq!(backoffs(&around), [15, 31, 63, 127]);
        let _ = stop_data!(engine, &mut around.turn());
        let mut seen = Seen::default();
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, &mut seen);
            },
        );
        around.live = Some(live);
        super::both::start_data(engine, &mut around);
        super::both::start_access_point(engine, &mut around);
        {
            let mut data = flowing!(engine, access_point);
            let _ = open_gate!(data, around);
        }
        offer(engine, &mut around, CLIENT_A, 101..102);
        assert_eq!(backoffs(&around).last(), Some(&15));
    });
}

/// Every buffer has a frame of a client that sleeps. While its poll is open none is given up
/// for the station's MSDU, which waits for the buffer that the poll's frees.
#[test]
fn a_polls_msdu_is_not_given_up_for_its_buffer() {
    on_both(|engine, mut around| {
        asleep_on_every_buffer(engine, &mut around);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        assert_eq!(held_too_long(&around), 1, "asleep it gives a buffer");
        polls(engine, &mut around);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 2..3);
        assert_eq!(held_too_long(&around), 1, "its poll is open");
        assert!(around.net.offered().contains(&2));
        for _ in 0..4 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = went(&around);
        let polled: Vec<u32> = went.iter().copied().filter(|id| *id >= 100).collect();
        assert_eq!(polled, [101], "one for the poll: {went:?}");
        assert!(went.contains(&2));
    });
}

/// Every buffer has a frame of a client that sleeps, and voice waits for it at the network. Its
/// poll asks for the voice, which takes a buffer of the client's own best effort, and the
/// station gets one beside it.
#[test]
fn a_poll_whose_answer_needs_a_buffer_shuts_nobody_out() {
    on_both(|engine, mut around| {
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        asleep_on_every_buffer(engine, &mut around);
        around.net.offer(50, WmmUserPriority::UP6, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(went(&around), [90], "it sleeps");
        polls(engine, &mut around);
        assert_eq!(went(&around), [90, 50]);
        assert_eq!(held_too_long(&around), 1);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        assert_eq!(held_too_long(&around), 2);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around), [90, 50, 1]);
    });
}

/// A BlockAckReq of the station's contends in best effort, where the group goes first behind a DTIM
/// beacon: it waits for the window's end as the station's data does.
#[test]
fn the_stations_own_frame_waits_for_the_groups_window() {
    on_both(|engine, mut around| {
        super::lists::transmissions(engine, 1);
        linked!(engine, up, |mut peer| agrees!(peer, 8, around));
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        super::both::group_before_a_sleeper(engine, &mut around);
        super::both::offer_of(
            engine,
            &mut around,
            (super::both::TO_ALL, WmmUserPriority::UP0),
            21..24,
        );
        super::both::beacon_went(engine, &mut around);
        // Its frame is given up, and its access point is owed the request.
        ends(engine, &mut around, Air::NoAck);
        for _ in 0..3 {
            assert!(take_own(&mut around).is_empty(), "the group goes first");
            ends(engine, &mut around, Air::Ack);
        }
        assert_eq!(went(&around), [1, 21, 22, 23]);
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(0, 1))]
        );
    });
}

/// Every buffer that the network may have is taken, and both interfaces are asked for an agreement:
/// each answers from its own.
#[test]
fn neither_interface_waits_for_the_others_buffer() {
    on_both(|engine, mut around| {
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        asleep_on_every_buffer(engine, &mut around);
        let request = super::receive::addba(100);
        around.port.land(&request, super::receive::meta());
        let request = super::both::to_own(CLIENT_B, request);
        around.port.land(&request, super::receive::meta());
        while engine.received(&mut around.turn()) == Rest::Round {}
        let _ = engine.round(&mut around.turn());
        // The two that are left are for a beacon and a Probe Response.
        assert_eq!(around.port.buffers_free().get(), 2, "both are written");
        assert_eq!(held_too_long(&around), 0);
    });
}
