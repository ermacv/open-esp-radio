//! The order in every order of events, against the walker that follows links
//! ([`crate::model`]).

use std::vec::Vec;

use crate::model::{Air, Buffer, Doorbell, FLOOR, Fate, Model, SIZE};
use crate::{
    Anomaly, CopyRefused, Cursor, Index, Next, Offered, Raw, RawNext, RebindBlocked, ReceiveList,
};

const N: usize = 8;

/// A walk's end over the model.
type Ended = Result<(), Anomaly<(bool, Option<u16>)>>;

/// What one service gave.
#[derive(Debug, Default, PartialEq)]
struct Served {
    rebound: Vec<u32>,
    joined: Vec<(u32, usize)>,
    /// Every frame given, in the order given.
    given: Vec<u32>,
}

/// How a service treats its units: every single for one of `spares` while
/// they last, then stop; every chain joined.
#[derive(Clone, Copy)]
enum Keep {
    Spares(usize),
}

/// The longest chain the tests join.
const PLACE: usize = 4096;

/// A spare buffer.
const fn spare(id: u32) -> Buffer {
    Buffer { id, frame: None }
}

fn serial(buffer: &Buffer) -> u32 {
    buffer.frame.map_or(0, |frame| frame.serial)
}

/// One service: the units as `keep` says, then the doorbell.
fn serve(
    list: &mut ReceiveList<N>,
    model: &mut Model<N>,
    keep: Keep,
    next_spare: &mut u32,
) -> (Served, Ended) {
    let mut served = Served::default();
    let Keep::Spares(mut spares) = keep;
    let mut walk = list.walk(model);
    while let Some(unit) = walk.next_unit() {
        match unit {
            Offered::Single(single) => {
                if spares == 0 {
                    break;
                }
                let Ok(exchange) = single.exchange() else {
                    break;
                };
                spares -= 1;
                *next_spare += 1;
                let out = exchange.rebind(spare(1000 + *next_spare));
                served.rebound.push(serial(&out));
                served.given.push(serial(&out));
            }
            Offered::Chain(chain) => {
                let mut place = [0_u8; PLACE];
                let count = chain.count();
                let Ok(fit) = chain.fit::<PLACE>() else {
                    break;
                };
                fit.join(&mut place);
                served.joined.push((u32::from(place[0]), count));
                served.given.push(u32::from(place[0]));
            }
        }
    }
    let ended = walk.end();
    (served, ended)
}

fn stored(model: &Model<N>) -> Vec<u32> {
    model
        .fates
        .iter()
        .filter(|(_, fate)| *fate == Fate::Stored)
        .map(|(serial, _)| *serial)
        .collect()
}

#[test]
fn completed_singles_are_exchanged_in_order_and_the_list_stays_whole() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..5 {
        model.air(100, Air::Addressed);
    }
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(8), &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(served.rebound, [1, 2, 3, 4, 5]);
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
    for _ in 0..20 {
        assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
        let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
        assert_eq!((served.rebound.len(), ended), (1, Ok(())));
    }
}

#[test]
fn without_a_spare_the_units_stay_and_a_returned_spare_takes_them_in_order() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..3 {
        model.air(100, Air::Addressed);
    }
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(0), &mut spare);
    assert_eq!((served, ended), (Served::default(), Ok(())));
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(served.rebound, [1]);
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(8), &mut spare);
    assert_eq!(served.rebound, [2, 3]);
}

#[test]
fn a_list_left_full_drops_nothing_and_acknowledges_nothing_after() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..12 {
        model.air(100, Air::Addressed);
    }
    // N − 1 stored: the tail refuses an addressed frame.
    assert_eq!(stored(&model).len(), N - 1);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(served.rebound, (1..=7).collect::<Vec<_>>());
    assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
}

#[test]
fn the_unit_at_last_with_next_zero_is_withheld_until_the_walker_leaves_it() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    // The whole list written, the tail by a group frame: NEXT zero at LAST.
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    assert_eq!(stored(&model).len(), N);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(ended, Ok(()));
    // Every unit given: LAST's after the doorbell sent the walker on.
    assert_eq!(served.rebound, (1..=8).collect::<Vec<_>>());
    assert!(model.way_on_reaches_every_armed());
    assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
}

#[test]
fn last_still_the_tail_waits_without_a_doorbell() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    // No spare for the first unit: nothing is re-armed, so LAST stays the
    // tail with nothing behind it.
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(0), &mut spare);
    assert_eq!((served.rebound.len(), ended), (0, Ok(())));
    assert_eq!(model.rings, 0);
}

#[test]
fn a_chain_is_joined_and_its_descriptors_re_armed_in_order() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    let (chain, _) = model.air(600, Air::Addressed);
    let (single, _) = model.air(100, Air::Addressed);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(
        served.joined,
        [(chain as u8 as u32, (FLOOR + 600).div_ceil(SIZE))]
    );
    assert_eq!(served.rebound, [single]);
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn the_first_frame_after_a_publication_is_a_chain_from_the_first_descriptor() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(700, Air::Addressed);
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(0), &mut spare);
    assert_eq!(served.joined.len(), 1);
    assert_eq!(list.start().get(), (FLOOR + 700).div_ceil(SIZE));
}

#[test]
fn a_walk_let_go_mid_way_keeps_the_rest_for_the_next_service() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..4 {
        model.air(100, Air::Addressed);
    }
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(2), &mut spare);
    assert_eq!(served.rebound, [1, 2]);
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(2), &mut spare);
    assert_eq!(served.rebound, [3, 4]);
}

#[test]
fn a_list_written_whole_before_its_first_service_is_given_whole_and_goes_on() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..N - 1 {
        model.air(100, Air::Addressed);
    }
    model.air(100, Air::Unacknowledged);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.rebound.len(), ended), (N, Ok(())));
    for _ in 0..3 * N {
        assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
        let (served, _) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
        assert_eq!(served.rebound.len(), 1);
        assert!(model.way_on_reaches_every_armed());
    }
}

#[test]
fn a_length_the_walker_must_not_write_stops_the_walk_as_an_anomaly() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(100, Air::Addressed);
    model.air(100, Air::Addressed);
    // A single unit's LENGTH below the floor.
    model.corrupt_length(1, 10);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(4), &mut spare);
    assert_eq!(served.rebound, [1]);
    assert_eq!(
        ended,
        Err(Anomaly::Length {
            word: (false, Some(10))
        })
    );
}

#[test]
fn a_doorbell_the_walker_does_not_take_is_an_anomaly_and_what_was_re_armed_stays_linked() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(100, Air::Addressed);
    model.doorbell = Doorbell::Stuck;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(4), &mut spare);
    assert_eq!(served.rebound, [1]);
    assert_eq!(ended, Err(Anomaly::DoorbellPending));
    assert_eq!(list.tail().get(), 0);
}

#[test]
fn a_doorbell_that_leaves_next_zero_withholds_last() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    model.doorbell = Doorbell::Inert;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(served.rebound, (1..=7).collect::<Vec<_>>());
    model.doorbell = Doorbell::Taken;
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(served.rebound, [8]);
}

#[test]
fn a_chain_longer_than_a_place_is_refused_with_the_unit_back() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(600, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("a chain");
    };
    let Err((refused, chain)) = chain.fit::<50>() else {
        panic!("refused");
    };
    assert_eq!(refused, CopyRefused::Short { needed: 600 });
    let Ok(fit) = chain.fit::<PLACE>() else {
        panic!("fits");
    };
    assert_eq!(fit.join(&mut [0_u8; PLACE]), 600);
    assert_eq!(walk.end(), Ok(()));
}

#[test]
fn a_rebind_is_blocked_at_next_and_at_last_with_nothing_armed_ahead() {
    let at = |index| Index::<N>::checked(index).unwrap();
    let zero = Cursor::<N>::placed(Raw {
        last: Some(3),
        next: RawNext::Zero,
    });
    assert_eq!(zero.blocks(at(3)), Some(RebindBlocked::NothingArmedAhead));
    assert_eq!(zero.blocks(at(2)), None);
    let moving = Cursor::<N>::placed(Raw {
        last: Some(3),
        next: RawNext::At(4),
    });
    assert_eq!(moving.next, Next::At(at(4)));
    assert_eq!(moving.blocks(at(4)), Some(RebindBlocked::AtNext));
    assert_eq!(moving.blocks(at(3)), None);
}

#[test]
fn every_interleaving_of_frames_services_and_spares_keeps_the_way_on_whole() {
    // A deterministic walk over short sequences of the three events.
    for seed in 0..400_u32 {
        let mut model = Model::<N>::published();
        let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
        let mut spare = 0;
        let mut given = Vec::new();
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        for _ in 0..60 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            match state % 7 {
                0 | 1 => {
                    model.air(100, Air::Addressed);
                }
                2 => {
                    model.air(100, Air::Unacknowledged);
                }
                3 => {
                    model.air(500, Air::Addressed);
                }
                4 => {
                    let (served, ended) = serve(
                        &mut list,
                        &mut model,
                        Keep::Spares((state % 3) as usize),
                        &mut spare,
                    );
                    assert_eq!(ended, Ok(()), "seed {seed}");
                    given.extend(served.given);
                }
                _ => {
                    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
                    assert_eq!(ended, Ok(()), "seed {seed}");
                    given.extend(served.given);
                }
            }
            assert!(model.way_on_reaches_every_armed(), "seed {seed}");
        }
        let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
        assert_eq!(ended, Ok(()), "seed {seed}");
        assert_eq!(model.armed(), N, "seed {seed}: every unit given at the end");
        given.extend(served.given);
        // Every frame stored was given once, in the order it was stored.
        let stored: Vec<u32> = stored(&model)
            .iter()
            .map(|&each| u32::from(each as u8))
            .collect();
        let given: Vec<u32> = given.iter().map(|&each| u32::from(each as u8)).collect();
        assert_eq!(given, stored, "seed {seed}");
    }
}

#[test]
fn a_chain_discarded_keeps_the_list_whole() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(100, Air::Addressed);
    model.air(600, Air::Addressed);
    let (single, _) = model.air(100, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Single(first)) = walk.next_unit() else {
        panic!("a single unit");
    };
    let Ok(exchange) = first.exchange() else {
        panic!("exchangeable");
    };
    exchange.rebind(spare(1000));
    let Some(Offered::Chain(long)) = walk.next_unit() else {
        panic!("a chain");
    };
    assert!(long.discard().is_ok());
    let Some(Offered::Single(last)) = walk.next_unit() else {
        panic!("a single unit");
    };
    let Ok(exchange) = last.exchange() else {
        panic!("exchangeable");
    };
    assert_eq!(serial(&exchange.rebind(spare(1001))), single);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn a_list_of_two_descriptors_is_published() {
    let list = ReceiveList::<2>::published::<Model<2>, 0>();
    assert_eq!((list.start().get(), list.tail().get()), (0, 1));
}

#[test]
fn after_a_doorbell_pending_at_last_the_walk_offers_nothing_more() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    let mut walk = list.walk(&mut model);
    // Every unit but LAST's rebound: LAST is no longer the tail; at LAST
    // the doorbell is never taken.
    for id in 0..N - 1 {
        let Some(Offered::Single(unit)) = walk.next_unit() else {
            panic!("a single unit");
        };
        let Ok(exchange) = unit.exchange() else {
            panic!("exchangeable");
        };
        exchange.rebind(spare(1000 + id as u32));
    }
    walk.port_for_tests().doorbell = Doorbell::Stuck;
    assert!(walk.next_unit().is_none());
    let rings = walk.port_for_tests().rings;
    assert!(walk.next_unit().is_none(), "nothing after the anomaly");
    assert_eq!(walk.port_for_tests().rings, rings, "and no doorbell");
    assert_eq!(walk.end(), Err(Anomaly::DoorbellPending));
}

#[test]
fn the_end_rings_again_only_when_the_walker_stayed_short_of_the_tail() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    // The tail written: the walker stands at LAST with NEXT zero.
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    // One unit taken, short of LAST: the end's first doorbell leaves the
    // walker standing, so it rings again with LAST short of the new tail.
    model.doorbell = Doorbell::InertOnce;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), ended, model.rings), (1, Ok(()), 2));
    // The walker went on to the one armed descriptor, the new tail, which
    // takes a frame nobody acknowledges.
    assert!(model.way_on_reaches_every_armed());
    assert_eq!(model.air(100, Air::Unacknowledged).1, Fate::Stored);
    // Nothing re-armed: no doorbell.
    let mut idle = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let (served, ended) = serve(&mut list, &mut idle, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), ended, idle.rings), (0, Ok(()), 0));
    // Re-armed with the walker going on, LAST short of the tail: rung once.
    idle.air(100, Air::Addressed);
    idle.air(100, Air::Addressed);
    let (served, _) = serve(&mut list, &mut idle, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), idle.rings), (1, 1));
}

#[test]
fn a_join_takes_a_place_of_exactly_the_chain_s_bytes() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(100, Air::Addressed);
    model.air(600, Air::Addressed);
    model.air(0, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Single(single)) = walk.next_unit() else {
        panic!("a single unit");
    };
    assert_eq!((single.len(), single.is_empty()), (100, false));
    let Ok(exchange) = single.exchange() else {
        panic!("exchangeable");
    };
    exchange.rebind(spare(1000));
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("a chain");
    };
    assert_eq!((chain.len(), chain.is_empty()), (600, false));
    let Err((refused, chain)) = chain.fit::<599>() else {
        panic!("refused");
    };
    assert_eq!(refused, CopyRefused::Short { needed: 600 });
    let Ok(fit) = chain.fit::<600>() else {
        panic!("fits");
    };
    assert_eq!(fit.join(&mut [0_u8; 600]), 600);
    let Some(Offered::Single(empty)) = walk.next_unit() else {
        panic!("a single unit");
    };
    assert!(empty.is_empty());
    assert!(empty.exchange().is_ok());
    assert_eq!(walk.end(), Ok(()));
}

#[test]
fn a_walk_let_go_after_a_rebind_rings_for_it_and_the_walker_goes_on() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    // The tail written: the walker stands at LAST with NEXT zero.
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    {
        let mut walk = list.walk(&mut model);
        let Some(Offered::Single(first)) = walk.next_unit() else {
            panic!("a single unit");
        };
        let Ok(exchange) = first.exchange() else {
            panic!("exchangeable");
        };
        let _out = exchange.rebind(spare(1000));
        // Let go without its end.
    }
    assert_eq!(model.rings, 1, "the destructor rang for the rebind");
    assert!(model.way_on_reaches_every_armed());
    assert_eq!(model.air(100, Air::Unacknowledged).1, Fate::Stored);
    // A walk ended does not ring again when it is dropped.
    let mut spare = 0;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), ended), (1, Ok(())));
    assert_eq!(model.rings, 2);
}

#[test]
fn a_doorbell_not_taken_in_a_walk_let_go_is_answered_by_the_next_walk_s_end() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(100, Air::Addressed);
    model.air(100, Air::Addressed);
    model.doorbell = Doorbell::Stuck;
    {
        let mut walk = list.walk(&mut model);
        let Some(Offered::Single(first)) = walk.next_unit() else {
            panic!("a single unit");
        };
        let Ok(exchange) = first.exchange() else {
            panic!("exchangeable");
        };
        exchange.rebind(spare(1000));
        // Let go without its end: the destructor rings and is not answered.
    }
    assert_eq!(model.rings, 1);
    // The walker took the doorbell again; the list still answers what the
    // destructor saw, and offers nothing until it is published anew.
    model.doorbell = Doorbell::Taken;
    for _ in 0..2 {
        let mut walk = list.walk(&mut model);
        assert!(walk.next_unit().is_none());
        assert_eq!(walk.end(), Err(Anomaly::DoorbellPending));
    }
    assert_eq!(model.rings, 1, "nothing re-armed, nothing rung");
    // A doorbell not taken by an end is kept the same way.
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(100, Air::Addressed);
    model.air(100, Air::Addressed);
    model.doorbell = Doorbell::Stuck;
    let mut spare = 0;
    let (_, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(ended, Err(Anomaly::DoorbellPending));
    model.doorbell = Doorbell::Taken;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(
        (served.rebound.len(), ended),
        (0, Err(Anomaly::DoorbellPending))
    );
}

#[test]
fn the_keeper_over_the_order_sends_every_frame_down_in_order_and_stops_without_a_spare() {
    use oer_portable_memory::AffineSpscQueue;
    use oer_portable_receive_keeper::{Down, Ends, Place, Stop};

    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; PLACE]; 2];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, PLACE>, N>::new();
    let mut spares = AffineSpscQueue::<Buffer, N>::new();
    let mut places = AffineSpscQueue::<Place<'_, PLACE>, 2>::new();
    let (down_tx, down_rx) = down.split();
    let (spares_tx, spares_rx) = spares.split();
    let (places_tx, places_rx) = places.split();
    for place in &mut store {
        places_tx.try_send(place).unwrap();
    }
    spares_tx.try_send(spare(1000)).unwrap();
    let mut ends = Ends::<'_, '_, Buffer, PLACE, PLACE, N, N, 2> {
        down: down_tx,
        spares: spares_rx,
        places: places_rx,
    };
    let (a, _) = model.air(100, Air::Addressed);
    let (b, _) = model.air(600, Air::Addressed);
    let (c, _) = model.air(100, Air::Addressed);
    let (d, _) = model.air(100, Air::Addressed);
    // One spare: a rebound, b joined, c rebound needs a second spare.
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(
        (served.rebound, served.joined, served.stop),
        (1, 1, Stop::NoSpare)
    );
    let mut given = Vec::new();
    let drain = |given: &mut Vec<u32>| {
        while let Ok(down) = down_rx.try_receive() {
            match down {
                Down::Rebound { buffer, len } => {
                    assert_eq!(len, 100);
                    given.push(serial(&buffer));
                    spares_tx.try_send(buffer).unwrap();
                }
                Down::Joined { place, len } => {
                    assert_eq!(len, 600);
                    given.push(u32::from(place[0]));
                    places_tx.try_send(place).unwrap();
                }
            }
        }
    };
    drain(&mut given);
    // The spare returned: the walk goes on from c.
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(served.stop, Stop::NoSpare);
    drain(&mut given);
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!((served.rebound, served.stop), (1, Stop::Walked));
    drain(&mut given);
    assert_eq!(given, [a, b as u8 as u32, c, d]);
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn the_keeper_over_the_order_discards_a_chain_longer_than_its_places() {
    use oer_portable_memory::AffineSpscQueue;
    use oer_portable_receive_keeper::{Down, Ends, Place, Stop};

    const SHORT: usize = 300;
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; SHORT]; 1];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, SHORT>, N>::new();
    let mut spares = AffineSpscQueue::<Buffer, N>::new();
    let mut places = AffineSpscQueue::<Place<'_, SHORT>, 1>::new();
    let (down_tx, down_rx) = down.split();
    let (spares_tx, spares_rx) = spares.split();
    let (places_tx, places_rx) = places.split();
    places_tx.try_send(&mut store[0]).unwrap();
    spares_tx.try_send(spare(1000)).unwrap();
    let mut ends = Ends::<'_, '_, Buffer, SHORT, SHORT, N, N, 1> {
        down: down_tx,
        spares: spares_rx,
        places: places_rx,
    };
    model.air(600, Air::Addressed);
    let (after, _) = model.air(100, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(
        (served.longer, served.rebound, served.stop),
        (1, 1, Stop::Walked)
    );
    // The chain's descriptors re-armed unread; the single after it given.
    let Ok(Down::Rebound { buffer, .. }) = down_rx.try_receive() else {
        panic!("the single");
    };
    assert_eq!(serial(&buffer), after);
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

/// A frame nobody acknowledges whose descriptors span the whole list of
/// [`N`]: `(64 + bytes).div_ceil(256) == N`.
const WHOLE: usize = 1_900;

#[test]
fn the_whole_list_chain_is_discarded_and_the_list_published_anew() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    assert_eq!(model.air(WHOLE, Air::Unacknowledged).1, Fate::Stored);
    // Nothing more is stored: the walker stands at the tail, NEXT zero.
    assert_eq!(model.air(100, Air::Unacknowledged).1, Fate::Lost);
    let rings = model.rings;
    let mut walk = list.walk(&mut model);
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("the whole-list chain is offered");
    };
    assert_eq!(chain.count(), N);
    assert!(chain.discard().is_ok());
    assert!(
        walk.next_unit().is_none(),
        "nothing after the republication"
    );
    assert_eq!(walk.end(), Ok(()));
    assert_eq!((list.start().get(), list.tail().get()), (0, N - 1));
    assert_eq!(model.rings, rings + 1, "the republication's doorbell alone");
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn after_the_republication_frames_are_stored_in_order_from_the_head() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(WHOLE, Air::Unacknowledged);
    // Joined into a place long enough: the frame is given, then the list is
    // published anew.
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.joined.len(), ended), (1, Ok(())));
    assert_eq!(served.joined[0].1, N);
    let serials: Vec<u32> = (0..3)
        .map(|_| model.air(100, Air::Addressed))
        .map(|(serial, fate)| {
            assert_eq!(fate, Fate::Stored);
            serial
        })
        .collect();
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.rebound, ended), (serials, Ok(())));
    assert_eq!(list.start().get(), 3, "stored from the head");
}

#[test]
fn the_whole_list_chain_reached_twice_in_one_life_of_the_list() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..2 {
        // Two singles first, so the second state starts away from d0.
        model.air(100, Air::Addressed);
        model.air(100, Air::Addressed);
        let (served, _) = serve(&mut list, &mut model, Keep::Spares(2), &mut spare);
        assert_eq!(served.rebound.len(), 2);
        assert_eq!(model.air(WHOLE, Air::Unacknowledged).1, Fate::Stored);
        let mut walk = list.walk(&mut model);
        let Some(Offered::Chain(chain)) = walk.next_unit() else {
            panic!("the whole-list chain is offered");
        };
        assert_eq!(chain.count(), N);
        assert!(chain.discard().is_ok());
        assert_eq!(walk.end(), Ok(()));
        assert_eq!((list.start().get(), list.tail().get()), (0, N - 1));
        assert!(model.way_on_reaches_every_armed());
    }
    let (serial, fate) = model.air(100, Air::Addressed);
    assert_eq!(fate, Fate::Stored);
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(served.rebound, [serial]);
}

#[test]
fn a_republication_not_taken_is_the_list_s_anomaly() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(WHOLE, Air::Unacknowledged);
    model.doorbell = Doorbell::Stuck;
    let mut walk = list.walk(&mut model);
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("the whole-list chain is offered");
    };
    assert!(chain.discard().is_ok());
    assert_eq!(walk.end(), Err(Anomaly::DoorbellPending));
    model.doorbell = Doorbell::Taken;
    let mut walk = list.walk(&mut model);
    assert!(walk.next_unit().is_none());
    assert_eq!(walk.end(), Err(Anomaly::DoorbellPending));
}

#[test]
fn a_chain_ending_in_the_tail_that_does_not_span_the_list_still_waits() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..3 {
        model.air(100, Air::Unacknowledged);
    }
    // Five descriptors, d3 to d7, the tail.
    let (chain, fate) = model.air(1_100, Air::Unacknowledged);
    assert_eq!(fate, Fate::Stored);
    // The singles leave; the walker does not move at the doorbell: the chain
    // at LAST is withheld and the list is not published anew.
    model.doorbell = Doorbell::Inert;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(3), &mut spare);
    assert_eq!(
        (served.rebound.len(), served.joined.len(), ended),
        (3, 0, Ok(()))
    );
    assert_eq!(list.start().get(), 3);
    // Taken at last: the chain is given and the list goes on as before.
    model.doorbell = Doorbell::Taken;
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(3), &mut spare);
    assert_eq!(served.joined, [(chain as u8 as u32, 5)]);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn the_keeper_over_the_order_counts_the_whole_list_chain_and_goes_on() {
    use oer_portable_memory::AffineSpscQueue;
    use oer_portable_receive_keeper::{Down, Ends, Place, Stop};

    const SHORT: usize = 300;
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; SHORT]; 1];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, SHORT>, N>::new();
    let mut spares = AffineSpscQueue::<Buffer, N>::new();
    let mut places = AffineSpscQueue::<Place<'_, SHORT>, 1>::new();
    let (down_tx, down_rx) = down.split();
    let (spares_tx, spares_rx) = spares.split();
    let (places_tx, places_rx) = places.split();
    places_tx.try_send(&mut store[0]).unwrap();
    spares_tx.try_send(spare(1000)).unwrap();
    let mut ends = Ends::<'_, '_, Buffer, SHORT, SHORT, N, N, 1> {
        down: down_tx,
        spares: spares_rx,
        places: places_rx,
    };
    model.air(WHOLE, Air::Unacknowledged);
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!((served.longer, served.stop), (1, Stop::Walked));
    let (after, fate) = model.air(100, Air::Addressed);
    assert_eq!(fate, Fate::Stored);
    let mut walk = list.walk(&mut model);
    let served = ends.serve(&mut walk);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(served.rebound, 1);
    let Ok(Down::Rebound { buffer, .. }) = down_rx.try_receive() else {
        panic!("the frame after the state");
    };
    assert_eq!(serial(&buffer), after);
}
