extern crate std;

use std::{vec, vec::Vec};

use heapless::Deque;

use oer_protocols_network_wire::checksum::Checksum;

use super::{GiveRefusal, NotHeld, SendStore};
use oer_protocols_network_wire::tcp::SequenceNumber;

use crate::tcp::flight::Flight;
use crate::tcp::tests::{Chance, number, octets, pool, span};
use crate::{Brand, Pool, with_local_network};

/// Give the store the stream's octets `from..to` in one block.
fn give<'m, B: Brand, const SIZE: usize, const N: usize>(
    store: &mut SendStore<'_, 'm, B, SIZE>,
    pool: &mut Pool<'m, B, SIZE, N>,
    from: usize,
    to: usize,
) {
    let mut block = pool.take().unwrap();
    block.fill(&octets(from, to)).unwrap();
    store.give(block).unwrap();
}

/// What a cut gives: its octets, with a sum that is theirs and what came
/// before them.
fn cut<B, const SIZE: usize>(
    store: &SendStore<'_, '_, B, SIZE>,
    at: usize,
    length: usize,
) -> Result<Vec<u8>, NotHeld> {
    let mut room = vec![0xEE; length];
    let before = Checksum::new().with(b"odd");
    let sum = store.cut(number(at), &mut room, before);
    match sum {
        Ok(sum) => assert_eq!(sum.finish(), before.with(&room).finish()),
        Err(NotHeld) => assert!(room.iter().all(|octet| *octet == 0xEE)),
    }
    sum.map(|_| room)
}

/// The peer has everything before `to`, all of it sent.
fn acknowledge<'m, B, const SIZE: usize, const N: usize>(
    store: &mut SendStore<'_, 'm, B, SIZE>,
    to: SequenceNumber,
    pool: &mut Pool<'m, B, SIZE, N>,
) {
    store.parts().1.acknowledge(to, &[], |_| {});
    store.frees(pool);
}

/// Any blocks, any acknowledgements: every octet owed can be cut again from
/// anywhere at any length, none other can, and the blocks held are those with
/// an octet owed.
fn any_order<const SIZE: usize, const BLOCKS: usize>(seeds: u64) {
    for seed in 0..seeds {
        with_local_network(|right| {
            let mut chance = Chance(seed);
            let mut pool: Pool<'_, _, SIZE, 5> = pool(right);
            let mut places = Deque::<_, BLOCKS>::new();
            let mut flight = Flight::<4>::new();
            let mut store: SendStore<'_, '_, _, SIZE> =
                SendStore::new(places.as_mut_view(), flight.view_mut());
            store.begin(number(0), &mut pool);
            let (mut una, mut ends) = (0, vec![0]);
            for _ in 0..40 {
                let end = *ends.last().unwrap();
                let owed = ends.iter().filter(|end| **end > una).count();
                if chance.below(2) == 0 {
                    let length = 1 + chance.below(SIZE);
                    if owed < BLOCKS {
                        give(&mut store, &mut pool, end, end + length);
                        ends.push(end + length);
                    }
                } else {
                    una += chance.below(end - una + 1);
                    acknowledge(&mut store, number(una), &mut pool);
                }
                let end = *ends.last().unwrap();
                assert_eq!((store.start(), store.end()), (number(una), number(end)));
                let owed = ends.iter().filter(|end| **end > una).count();
                assert_eq!((store.blocks(), pool.free()), (owed, 5 - owed));
                for at in una..=end {
                    for length in 0..=end - at {
                        assert_eq!(cut(&store, at, length), Ok(octets(at, at + length)));
                    }
                    assert_eq!(cut(&store, at, end - at + 1), Err(NotHeld));
                }
                assert_eq!(cut(&store, una.wrapping_sub(1), 1), Err(NotHeld));
                assert_eq!(cut(&store, end + 1, 0), Err(NotHeld));
            }
            store.release(&mut pool);
            assert_eq!((store.blocks(), pool.free()), (0, 5));
        });
    }
}

#[test]
fn every_octet_owed_can_be_cut_again_and_no_other() {
    any_order::<4, 3>(60);
    any_order::<1, 4>(20);
    any_order::<7, 5>(20);
}

/// 1 500 octets of a block of 4 096: the other 2 596 are owed, and the block
/// stays.
#[test]
fn a_block_goes_home_only_when_all_of_it_is_acknowledged() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 4096, 2> = pool(right);
        let mut places = Deque::<_, 2>::new();
        let mut flight = Flight::<4>::new();
        let mut store: SendStore<'_, '_, _, 4096> =
            SendStore::new(places.as_mut_view(), flight.view_mut());
        store.begin(number(0), &mut pool);
        give(&mut store, &mut pool, 0, 4096);
        acknowledge(&mut store, number(1500), &mut pool);
        assert_eq!((store.blocks(), pool.free()), (1, 1));
        assert_eq!(cut(&store, 1500, 2596), Ok(octets(1500, 4096)));
        acknowledge(&mut store, number(4095), &mut pool);
        assert_eq!(store.blocks(), 1);
        acknowledge(&mut store, number(4096), &mut pool);
        assert_eq!((store.blocks(), pool.free()), (0, 2));
    });
}

#[test]
fn an_acknowledgement_behind_the_first_octet_changes_nothing() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 8, 2> = pool(right);
        let mut places = Deque::<_, 2>::new();
        let mut flight = Flight::<4>::new();
        let mut store: SendStore<'_, '_, _, 8> =
            SendStore::new(places.as_mut_view(), flight.view_mut());
        store.begin(number(0), &mut pool);
        give(&mut store, &mut pool, 0, 8);
        acknowledge(&mut store, number(3), &mut pool);
        for to in [2, 0, 3] {
            acknowledge(&mut store, number(to), &mut pool);
            assert_eq!((store.start(), store.end()), (number(3), number(8)));
            assert_eq!(store.blocks(), 1);
        }
    });
}

#[test]
fn a_block_not_taken_comes_back() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 8, 3> = pool(right);
        let mut places = Deque::<_, 1>::new();
        let mut flight = Flight::<4>::new();
        let mut store: SendStore<'_, '_, _, 8> =
            SendStore::new(places.as_mut_view(), flight.view_mut());
        store.begin(number(0), &mut pool);
        let refused = store.give(pool.take().unwrap()).unwrap_err();
        assert_eq!(refused.reason, GiveRefusal::Empty);
        pool.give(refused.block);
        give(&mut store, &mut pool, 0, 8);
        let mut block = pool.take().unwrap();
        block.fill(b"more").unwrap();
        let refused = store.give(block).unwrap_err();
        assert_eq!(refused.reason, GiveRefusal::Full);
        assert_eq!(refused.block.octets(), b"more");
        assert_eq!(cut(&store, 0, 8), Ok(octets(0, 8)));
    });
}

/// A store is used again from its place: nothing of the stream before is in
/// the next.
#[test]
fn a_store_begins_again_empty() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 8, 2> = pool(right);
        let mut places = Deque::<_, 2>::new();
        let mut flight = Flight::<4>::new();
        let mut store: SendStore<'_, '_, _, 8> =
            SendStore::new(places.as_mut_view(), flight.view_mut());
        store.begin(number(0), &mut pool);
        give(&mut store, &mut pool, 0, 8);
        give(&mut store, &mut pool, 8, 12);
        store.release(&mut pool);
        assert_eq!((store.start(), store.end()), (number(12), number(12)));
        store.begin(number(100), &mut pool);
        assert_eq!((store.start(), store.end()), (number(100), number(100)));
        assert_eq!(store.start().to(store.end()), super::Way::Ahead(span(0)));
        give(&mut store, &mut pool, 100, 104);
        store.begin(number(7), &mut pool);
        assert_eq!((store.end(), pool.free()), (number(7), 2));
    });
}
