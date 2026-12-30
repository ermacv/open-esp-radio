//! A pool's blocks: each has its place while out and while free.

extern crate std;

use std::vec::Vec;

use super::{
    BLOCKS, Port, SIZE, Stack, at, best_effort, claimed, filled, grouped, interface, peer,
};
use crate::tests::ported::NetworkOwner;
use crate::{Block, BlockLane, BlockRefused, BlockTooShort, Group, with_local_network};

#[test]
fn every_block_is_taken_once_and_given_back() {
    with_local_network(|right| {
        let (mut pool, _brand) = claimed(right);
        for round in 0..3_u8 {
            let mut held = Vec::new();
            for out in 0..BLOCKS {
                assert_eq!((pool.free(), pool.outstanding()), (BLOCKS - out, out));
                let mut block = pool.take().expect("one is free");
                assert!(block.octets().is_empty(), "it comes emptied");
                let mark = round * 16 + u8::try_from(out).unwrap();
                block.fill(&[mark]).unwrap();
                held.push((block, mark));
            }
            assert!(pool.take().is_err(), "none is left");
            assert_eq!((pool.free(), pool.outstanding()), (0, BLOCKS));
            // Each is a place of its own: none wrote over another.
            for (block, mark) in &held {
                assert_eq!(block.octets(), [*mark]);
            }
            for (block, _) in held {
                pool.give(block);
            }
            assert_eq!((pool.free(), pool.outstanding()), (BLOCKS, 0));
        }
    });
}

/// The order is stated: the last given back is the next taken.
#[test]
fn the_last_block_given_back_is_the_next_taken() {
    with_local_network(|right| {
        let (mut pool, _brand) = claimed(right);
        let place = |block: &mut Block<'_, _, SIZE>| block.space().as_ptr().addr();
        let mut first = pool.take().unwrap();
        let mut second = pool.take().unwrap();
        let (one, two) = (place(&mut first), place(&mut second));
        assert_ne!(one, two);
        pool.give(second);
        pool.give(first);
        assert_eq!(place(&mut pool.take().unwrap()), one);
        assert_eq!(place(&mut pool.take().unwrap()), two);
    });
}

#[test]
fn a_block_holds_up_to_its_whole_space() {
    with_local_network(|right| {
        let (mut pool, _brand) = claimed(right);
        let mut block = pool.take().unwrap();
        block.space().fill(7);
        block.set_length(SIZE).unwrap();
        assert_eq!(block.octets(), [7; SIZE]);
        assert_eq!(block.set_length(SIZE + 1), Err(BlockTooShort));
        assert_eq!(block.fill(&[1; SIZE + 1]), Err(BlockTooShort));
        assert_eq!(block.octets(), [7; SIZE], "a refusal changed nothing");
        pool.give(block);
        assert!(
            pool.take().unwrap().octets().is_empty(),
            "taken anew, empty"
        );
    });
}

#[test]
fn a_block_counts_toward_the_group_it_was_taken_for() {
    with_local_network(|right| {
        let (mut pool, _brand, [group]) = grouped(right, [2]);
        assert_eq!(pool.heaviest(), None);
        let first = pool.take_as(group).unwrap();
        let second = pool.take_as(group).unwrap();
        assert_eq!(pool.take_as(group).err(), Some(BlockRefused::GroupLimit));
        assert_eq!(pool.free(), BLOCKS - 2, "with blocks free");
        let shared = pool.take().unwrap();
        assert!(first.group() == group && shared.group() == Group::shared());
        assert_eq!((pool.held(group), pool.held(Group::shared())), (2, 1));
        assert_eq!(pool.heaviest().map(|(_, held)| held), Some(2));
        pool.give(second);
        assert_eq!((pool.held(group), pool.held(Group::shared())), (1, 1));
        // The place it left counts toward whoever takes it next.
        let third = pool.take().unwrap();
        assert!(third.group() == Group::shared());
        assert_eq!((pool.held(group), pool.held(Group::shared())), (1, 2));
        for block in [first, shared, third] {
            pool.give(block);
        }
        assert_eq!((pool.held(group), pool.held(Group::shared())), (0, 0));
        assert_eq!(pool.outstanding(), 0);
    });
}

/// Blocks outlive a core: those of a retired one count as out for the next,
/// until they are given back or for good if they never are.
#[test]
fn a_retired_core_s_blocks_count_for_the_next_over_the_same_pool() {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let mut stack: Stack<'_, _> = NetworkOwner::new(
            brand,
            interface([192, 0, 2, 1], 24, None),
            pool,
            Port::default(),
        );
        let socket = stack.open(5000, best_effort()).unwrap();
        let queued = filled(stack.pool(), b"queued");
        let _command = stack.send(at(0), &socket, peer(), queued).unwrap();
        let kept = filled(stack.pool(), b"kept");
        let _lost = filled(stack.pool(), b"lost");
        stack.again();
        let mut next = stack;
        // The core's own came back, the holders' did not.
        assert_eq!(
            (next.pool().free(), next.pool().outstanding()),
            (BLOCKS - 2, 2)
        );
        assert_eq!(kept.octets(), b"kept");
        next.pool().give(kept);
        assert_eq!(
            (next.pool().free(), next.pool().outstanding()),
            (BLOCKS - 1, 1)
        );
        let held: Vec<_> = core::iter::from_fn(|| next.pool().take().ok())
            .take(BLOCKS + 1)
            .collect();
        assert_eq!(held.len(), BLOCKS - 1, "a dropped block is not free");
    });
}

/// What is kept for the streams' group no other group takes, however it asks,
/// until the streams have taken it; past it they share.
#[test]
fn a_kept_block_is_the_streams_alone() {
    with_local_network(|right| {
        let (mut pool, _brand, [group]) = grouped(right, [BLOCKS]);
        let streams = Group::streams();
        pool.keep(2);
        assert_eq!(pool.free_for(streams), BLOCKS);
        for other in [group, Group::shared()] {
            assert_eq!(pool.free_for(other), BLOCKS - 2);
        }
        let mut others: Vec<_> = core::iter::from_fn(|| pool.take_as(group).ok()).collect();
        assert_eq!((others.len(), pool.free()), (BLOCKS - 2, 2));
        assert!(pool.take().is_err() && pool.free_for(group) == 0);
        assert_eq!(pool.below_limit(group), 2, "it is not its limit");
        let first = pool.take_as(streams).unwrap();
        // One is still the streams', and the group is not at its limit.
        assert_eq!(pool.take_as(group).err(), Some(BlockRefused::NoneFree));
        let second = pool.take_as(streams).unwrap();
        assert!(pool.take_as(streams).is_err());
        // One more than they keep is anybody's.
        pool.give(others.pop().unwrap());
        let third = pool.take_as(streams).unwrap();
        pool.give(third);
        others.push(pool.take_as(group).unwrap());
        // One of theirs that comes back is theirs again.
        pool.give(first);
        assert!(pool.take_as(group).is_err());
        assert!(pool.free_for(streams) != 0);
        // Their own is no pressure on the others.
        let one = others.pop().unwrap();
        while let Some(block) = others.pop() {
            pool.give(block);
        }
        let first = pool.take_as(streams).unwrap();
        assert_eq!(pool.held(streams), 2);
        assert_eq!(pool.heaviest(), Some((group, 1)));
        pool.give(first);
        pool.give(second);
        pool.give(one);
        assert_eq!((pool.free(), pool.free_for(group)), (BLOCKS, BLOCKS - 2));
    });
}

/// Blocks leave a lane in the order they came, however puts and takes follow each other, and what
/// is in it as it goes comes home.
#[test]
fn a_lane_keeps_the_order_and_refuses_nothing() {
    with_local_network(|right| {
        let (mut pool, _brand, []) = grouped(right, []);
        let lane = BlockLane::new();
        assert!(lane.take().is_none());
        let (mut put, mut taken) = (0_u8, 0_u8);
        for (puts, takes) in [(1, 1), (3, 1), (2, 3), (BLOCKS - 1, 2), (2, 1)] {
            for _ in 0..puts {
                let mut block = pool.take().unwrap();
                block.fill(&[put]).unwrap();
                lane.put(block);
                put += 1;
            }
            for _ in 0..takes {
                assert_eq!(lane.take().unwrap().octets(), [taken]);
                taken += 1;
            }
            pool.take_home();
        }
        assert_eq!(pool.outstanding(), usize::from(put - taken));
        drop(lane);
        pool.take_home();
        assert_eq!(pool.free(), BLOCKS);
    });
}
