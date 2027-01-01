//! One role of two carries data at every turn, and the other says nothing. What comes of the silent one is late by no turn:
//! its deadline, a client that comes, its beacon.

use super::both::{BothEngine, Layout, both, ends, flowing, linked, offer, on_both, to_own, went};
use super::both::{own_client, stop_one};
use super::clients_commanded::{facts, tickets};
use super::receive::{addba, meta, qos_data, tags};
use super::*;

/// A chain of the station's takes so long.
const CHAIN: u64 = 1_000;

/// The station's next turn, one `CHAIN` later: its chain ends, its network has the MSDU `id`, and what the engine says is
/// due is done.
fn speaks<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>, id: u32) {
    around.micros += CHAIN;
    offer(engine, around, ACCESS_POINT_ADDRESS, id..id + 1);
    ends(engine, around, Air::Ack);
    let now = Instant::from_micros(around.micros);
    if engine.deadline().is_some_and(|at| at <= now) {
        let _ = engine.due(&mut around.turn());
    }
}

/// A client's hole is open. The engine says its time at every turn of the station's, and what stood behind it goes in the
/// turn in which the time has come.
#[test]
fn a_deadline_of_the_silent_role_is_met() {
    on_both(|engine, mut around| {
        around.port.land(&to_own(CLIENT_A, addba(0)), meta());
        let _ = engine.received(&mut around.turn());
        around
            .port
            .land(&to_own(CLIENT_A, qos_data(1, 101)), meta());
        let _ = engine.received(&mut around.turn());
        let at = engine.deadline().expect("the hole has a time");
        // The answer to its request leaves the air.
        around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        for id in 1.. {
            assert_eq!(engine.deadline(), Some(at));
            speaks(engine, &mut around, id);
            if around.micros >= at.as_micros() {
                assert!(id > 1, "the station had the air meanwhile");
                break;
            }
            assert!(tags(&around).is_empty());
        }
        assert_eq!(tags(&around), [101]);
    });
}

/// A client links while the station's chains go: what it sent before and sends now is read, and what waits for it has its
/// turn of the air among the station's.
#[test]
fn a_client_that_comes_is_served_at_once() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |client| {
            let _ = client.unlink(&mut around.turn());
        });
        for id in 1..10 {
            speaks(engine, &mut around, id);
        }
        around.port.land(&to_own(CLIENT_A, qos_data(0, 70)), meta());
        speaks(engine, &mut around, 10);
        assert!(tags(&around).is_empty(), "it waits for the link");
        {
            let mut data = flowing!(engine, access_point);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the client left");
            };
            let _ = free.link(own_client(CLIENT_A), Carrying::Carrying, &mut around.turn());
        }
        around.port.land(&to_own(CLIENT_A, qos_data(1, 71)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [70, 71]);
        offer(engine, &mut around, CLIENT_A, 100..101);
        for id in 11..14 {
            speaks(engine, &mut around, id);
        }
        let went = went(&around);
        assert!(went.contains(&100), "{went:?}");
        assert!(
            went.iter().filter(|id| **id < 100).count() >= 11,
            "{went:?}"
        );
    });
}

/// The access point has nothing but its beacons. Each goes in the first turn of the station's behind its time, and the engine
/// says that time while the station speaks.
#[test]
fn the_silent_access_points_beacons_go_at_their_times() {
    const INTERVAL: u64 = 102_400;
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, mut around, ..) = both(run, &mut slot);
        around.port.set_air_of(TxContender::Beacon, Air::Ack);
        let _ = stop_one!(engine, around, access_point);
        while engine.bss_ended(&mut around.port).is_some() {}
        let start = BssCommand::Start(tickets().start, facts(), BssKeys::Open);
        let _ = engine.bss(start, &mut around.turn());
        let beacons = |around: &Around<'_, Layout>| {
            let frames = around.port.published().iter().flat_map(|went| &went.frames);
            frames.filter(|frame| frame[0] == 0x80).count()
        };
        let mut at = Vec::new();
        for id in 1..350 {
            let before = beacons(&around);
            speaks(engine, &mut around, id);
            if beacons(&around) != before {
                at.push(around.micros);
            }
            let next = engine
                .deadline()
                .expect("a beacon has its time")
                .as_micros();
            assert!(
                next > around.micros && next <= around.micros + INTERVAL,
                "{next}"
            );
        }
        assert!(at.len() >= 3, "{at:?}");
        for two in at.windows(2) {
            let apart = two[1] - two[0];
            assert!(apart.abs_diff(INTERVAL) < CHAIN, "{at:?}");
        }
    });
}
