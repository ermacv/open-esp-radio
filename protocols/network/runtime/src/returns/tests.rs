extern crate std;

use std::boxed::Box;

use oer_protocols_network_core::{
    Block, BlockPlace, Brand, NetworkClaim, Pool, claim, with_local_network,
};

use super::{ReturnEnd, ReturnLane, Returner};

const SIZE: usize = 8;
const BLOCKS: usize = 3;

type Blocks<'n, B> = Pool<'n, B, SIZE, BLOCKS>;
type Sides<'n, B> = (
    Blocks<'n, B>,
    Returner<'n, 'n, B, SIZE, BLOCKS>,
    ReturnEnd<'n, 'n, B, SIZE, BLOCKS>,
);

fn sides<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Sides<'n, B> {
    let memory = Box::leak(Box::new([const { BlockPlace::<SIZE>::new() }; BLOCKS]));
    let (pool, _) = claim(right, memory);
    let lane = ReturnLane::place(Box::leak(Box::new_uninit()));
    let (returner, end) = lane.split();
    (pool, returner, end)
}

fn marked<'n, B: 'n>(pool: &mut Blocks<'n, B>, mark: u8) -> Block<'n, B, SIZE> {
    let mut block = pool.take().unwrap();
    block.fill(&[mark]).unwrap();
    block
}

#[test]
fn a_block_given_before_the_close_comes_home_and_one_after_is_refused() {
    with_local_network(|right| {
        let (mut pool, returner, end) = sides(right);
        let first = marked(&mut pool, 1);
        let second = marked(&mut pool, 2);
        assert!(returner.give(first).is_ok());
        end.close(&mut pool);
        assert_eq!(pool.outstanding(), 1, "the first came home");
        let refused = returner.give(second).err().unwrap();
        assert_eq!(refused.0.octets(), [2]);
    });
}

#[test]
fn a_block_in_the_lane_when_its_end_is_dropped_stays_within_reach() {
    with_local_network(|right| {
        let (mut pool, returner, end) = sides(right);
        let block = marked(&mut pool, 1);
        assert!(returner.reclaim().is_none());
        returner.give(block).ok().unwrap();
        assert!(returner.reclaim().is_none(), "open, it is the end's");
        drop(end);
        let block = returner.reclaim().unwrap();
        assert_eq!(block.octets(), [1]);
        assert!(returner.reclaim().is_none());
        pool.give(block);
    });
}

#[test]
fn moving_the_end_closes_nothing() {
    with_local_network(|right| {
        let (mut pool, returner, end) = sides(right);
        let block = marked(&mut pool, 1);
        let end = core::convert::identity(end);
        returner.give(block).ok().unwrap();
        assert!(end.take_home(&mut pool));
        assert_eq!(pool.outstanding(), 0);
    });
}

#[test]
fn copies_of_a_returner_share_the_lane() {
    with_local_network(|right| {
        let (mut pool, returner, end) = sides(right);
        let (one, two) = (marked(&mut pool, 1), marked(&mut pool, 2));
        let copy = returner;
        returner.give(one).ok().unwrap();
        copy.give(two).ok().unwrap();
        assert!(end.take_home(&mut pool));
        assert_eq!(pool.outstanding(), 0);
    });
}

#[test]
fn the_lane_holds_every_block_of_its_pool() {
    with_local_network(|right| {
        let (mut pool, returner, end) = sides(right);
        let blocks = [1, 2, 3].map(|mark| marked(&mut pool, mark));
        for block in blocks {
            returner.give(block).ok().unwrap();
        }
        end.close(&mut pool);
        assert_eq!(pool.outstanding(), 0);
    });
}
