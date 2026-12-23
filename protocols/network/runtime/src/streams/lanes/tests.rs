//! What a service says while its application runs above it: between the
//! application's last look at a lane and the word that it left.

extern crate std;

use std::boxed::Box;

use oer_protocols_network_core::{
    Block, BlockPlace, Brand, LocalNetwork, Pool, claim, with_local_network,
};

use super::super::seat::Seat;
use super::{Ears, Grant, Life, Mouth, StreamLanes, Unread, Up, down_lane, split, up_lane};
use crate::boundary::put;

const SIZE: usize = 16;
const UP: usize = up_lane(2);
const DOWN: usize = down_lane(1);

struct Ends<'n, B> {
    seat: Seat<'n, 'n, B, SIZE, UP, DOWN, 1>,
    ears: Ears<'n, 'n, B, SIZE, UP, DOWN, 1>,
    mouth: Mouth<'n, 'n, B, SIZE, UP, DOWN>,
    pool: Pool<'n, B, SIZE, 4>,
}

fn with_ends(test: impl for<'n> FnOnce(Ends<'n, LocalNetwork<'n>>)) {
    fn make<'n, B: Brand + 'n>(right: oer_protocols_network_core::NetworkClaim<B>) -> Ends<'n, B> {
        let places = Box::leak(Box::new([const { BlockPlace::<SIZE>::uninit() }; 4]));
        let (pool, _) = claim(right, places);
        let (seat, ears, mouth) = split(Box::leak(Box::new(StreamLanes::empty())));
        Ends {
            seat,
            ears,
            mouth,
            pool,
        }
    }
    with_local_network(|right| test(make(right)));
}

fn unused<'m, B>(up: Option<Up<'m, B, SIZE>>) -> Block<'m, B, SIZE> {
    match up {
        Some(Up::Unused(block)) => block,
        _ => panic!("a block comes home"),
    }
}

/// A room granted after the seat was drained goes home with its side.
#[test]
fn a_dropped_seat_brings_what_came_too_late() {
    with_ends(|mut ends| {
        let room = ends.pool.take().unwrap();
        put(&ends.mouth.grants, Grant::Room(room));
        drop(ends.seat);
        let side = ends.ears.last.try_receive().expect("its side");
        side.empties(|block| ends.pool.give(block));
        assert_eq!(ends.pool.free(), 4);
    });
}

/// A seat rests once it read the last word in both lanes, in either order,
/// and not before: a block behind one of them goes home first.
#[test]
fn a_seat_rests_after_both_last_words() {
    with_ends(|mut ends| {
        let mut seat = ends.seat;
        let side = seat.side_for_test();
        for (first, unread) in [(0, Unread::Down), (1, Unread::Grants)] {
            side.life = Life::Connected;
            side.leaves();
            assert!(matches!(ends.ears.up.try_receive(), Some(Up::Left)));
            let room = ends.pool.take().unwrap();
            put(&ends.mouth.grants, Grant::Room(room));
            side.clears();
            ends.pool.give(unused(ends.ears.up.try_receive()));
            let grants = |mouth: &Mouth<'_, '_, _, SIZE, UP, DOWN>| {
                put(&mouth.grants, Grant::Rested);
            };
            let down = |mouth: &Mouth<'_, '_, _, SIZE, UP, DOWN>| {
                put(&mouth.down, super::Down::Rested);
            };
            if first == 0 {
                grants(&ends.mouth);
            } else {
                down(&ends.mouth);
            }
            side.clears();
            assert_eq!(side.life, Life::Leaves(unread));
            if first == 0 {
                down(&ends.mouth);
            } else {
                let room = ends.pool.take().unwrap();
                put(&ends.mouth.grants, Grant::Room(room));
                grants(&ends.mouth);
            }
            side.clears();
            assert_eq!(side.life, Life::Rests);
            if first == 1 {
                ends.pool.give(unused(ends.ears.up.try_receive()));
            }
        }
        assert_eq!(ends.pool.free(), 4);
    });
}
