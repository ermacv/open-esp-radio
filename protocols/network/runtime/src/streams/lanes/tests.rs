//! What a seat's lanes hold once its application is gone from them, whichever side wrote last.

extern crate std;

use std::boxed::Box;

use oer_protocols_network_core::{BlockStorage, LocalNetwork, Pool, claim, with_local_network};

use super::super::seat::Seat;
use super::{Fares, Lanes, Life, StreamLanes, Told, Wants};

const SIZE: usize = 16;

struct Ends<'n, B> {
    seat: Seat<'n, 'n, B, SIZE>,
    lanes: &'n Lanes<'n, 'n, B, SIZE>,
    pool: Pool<'n, B, SIZE, 4>,
}

fn with_ends(test: impl for<'n> FnOnce(Ends<'n, LocalNetwork<'n>>)) {
    with_local_network(|right| {
        let places = Box::leak(Box::new(BlockStorage::<SIZE, 4>::uninit()));
        let (pool, _) = claim(right, places);
        let (seat, lanes) = Box::leak(Box::new(StreamLanes::empty())).split();
        test(Ends {
            seat,
            lanes,
            pool: pool.plain(),
        });
    });
}

/// A room granted, or a text given, after the seat was dropped goes home as its lanes are given
/// again, and the next seat finds nothing of it.
#[test]
fn what_comes_after_a_dropped_seat_is_not_the_next_ones() {
    with_ends(|mut ends| {
        drop(ends.seat);
        let side = ends.lanes.last.take().expect("its side");
        ends.lanes.grants.put(ends.pool.take().unwrap());
        ends.lanes.received.put(ends.pool.take().unwrap());
        side.rests();
        ends.lanes.again();
        assert_eq!(ends.pool.take_home(), 2);
        assert_eq!((ends.lanes.rooms.count(), ends.lanes.read.count()), (0, 0));
    });
}

/// Leaving a connection takes all of it out of the lanes in that call: its blocks are home and
/// counted back, and the last thing that the service hears is that it was left.
#[test]
fn a_connection_that_is_left_leaves_nothing_in_the_lanes() {
    with_ends(|mut ends| {
        let mut seat = ends.seat;
        let side = seat.side_for_test();
        for _ in 0..2 {
            side.life = Life::Connected;
            ends.lanes.sends(ends.pool.take().unwrap());
            ends.lanes.says(Wants::Finishes);
            ends.lanes.asks();
            ends.lanes.grants.put(ends.pool.take().unwrap());
            ends.lanes.received.put(ends.pool.take().unwrap());
            side.leaves();
            assert_eq!(ends.pool.take_home(), 3, "they go home");
            assert_eq!((ends.lanes.rooms.take(), ends.lanes.read.take()), (1, 1));
            assert!(matches!(ends.lanes.fares.get(), Fares::Untold));
            assert!(matches!(ends.lanes.told.get(), Told::Nothing));
            assert!(matches!(
                ends.lanes.wants.replace(Wants::Nothing),
                Wants::Leaves
            ));
            side.leaves();
            assert!(matches!(ends.lanes.wants.get(), Wants::Nothing), "once");
        }
    });
}
