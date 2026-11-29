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
    copied: Vec<u32>,
    joined: Vec<(u32, usize)>,
}

/// How a service treats its units.
#[derive(Clone, Copy)]
enum Keep {
    /// Every single for one of `spares` while they last, then stop.
    Spares(usize),
    /// Every single and chain copied.
    Copy,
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
    let mut spares = match keep {
        Keep::Spares(spares) => spares,
        Keep::Copy => 0,
    };
    let mut walk = list.walk(model);
    while let Some(unit) = walk.next_unit() {
        match (unit, keep) {
            (Offered::Single(single), Keep::Spares(_)) => {
                if spares == 0 {
                    break;
                }
                let Ok(exchange) = single.exchange() else {
                    break;
                };
                spares -= 1;
                *next_spare += 1;
                let out = exchange.rebind(Buffer {
                    id: 1000 + *next_spare,
                    frame: None,
                });
                served.rebound.push(serial(&out));
            }
            (Offered::Single(single), Keep::Copy) => {
                let mut place = [0_u8; 4096];
                let Ok(copied) = single.copy(&mut place) else {
                    break;
                };
                served
                    .copied
                    .push(u32::from(place[0]) * u32::from(copied > 0));
            }
            (Offered::Chain(chain), _) => {
                let mut place = [0_u8; 4096];
                let count = chain.count();
                let Ok(_) = chain.join(&mut place) else {
                    break;
                };
                served.joined.push((u32::from(place[0]), count));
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
    let mut spare = 0;
    let (chain, _) = model.air(600, Air::Addressed);
    let (single, _) = model.air(100, Air::Addressed);
    let (served, ended) = serve(&mut list, &mut model, Keep::Copy, &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(
        served.joined,
        [(chain as u8 as u32, (FLOOR + 600).div_ceil(SIZE))]
    );
    assert_eq!(served.copied, [single as u8 as u32]);
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
}

#[test]
fn the_first_frame_after_a_publication_is_a_chain_from_the_first_descriptor() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
    let mut spare = 0;
    model.air(700, Air::Addressed);
    let (served, _) = serve(&mut list, &mut model, Keep::Copy, &mut spare);
    assert_eq!(served.joined.len(), 1);
    assert_eq!(list.start().get(), (FLOOR + 700).div_ceil(SIZE));
}

#[test]
fn a_walk_let_go_mid_way_keeps_the_rest_for_the_next_service() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
fn a_copy_into_a_place_too_short_gives_the_unit_back() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
    model.air(100, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Single(single)) = walk.next_unit() else {
        panic!("a single unit");
    };
    let mut short = [0_u8; 50];
    let Err((refused, single)) = single.copy(&mut short) else {
        panic!("refused");
    };
    assert_eq!(refused, CopyRefused::Short { needed: 100 });
    let mut place = [0_u8; 200];
    assert_eq!(
        single.copy(&mut place).map_err(|(refused, _)| refused),
        Ok(100)
    );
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
        let mut list = ReceiveList::<N>::PUBLISHED;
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
                    given.extend(served.rebound);
                }
                _ => {
                    let (served, ended) = serve(&mut list, &mut model, Keep::Copy, &mut spare);
                    assert_eq!(ended, Ok(()), "seed {seed}");
                    given.extend(served.copied);
                    given.extend(served.joined.iter().map(|(serial, _)| *serial));
                }
            }
            assert!(model.way_on_reaches_every_armed(), "seed {seed}");
        }
        let (served, ended) = serve(&mut list, &mut model, Keep::Copy, &mut spare);
        assert_eq!(ended, Ok(()), "seed {seed}");
        assert_eq!(model.armed(), N, "seed {seed}: every unit given at the end");
        let _ = served;
        let _ = given;
    }
}

#[test]
fn a_unit_discarded_or_given_back_from_its_exchange_keeps_the_list_whole() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
    model.air(100, Air::Addressed);
    let (chain, _) = model.air(600, Air::Addressed);
    let (single, _) = model.air(100, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Single(first)) = walk.next_unit() else {
        panic!("a single unit");
    };
    // No spare: the exchange's unit back, then discarded.
    let Ok(exchange) = first.exchange() else {
        panic!("exchangeable");
    };
    assert!(exchange.back().discard().is_ok());
    let Some(Offered::Chain(long)) = walk.next_unit() else {
        panic!("a chain");
    };
    assert!(long.discard().is_ok());
    let Some(Offered::Single(last)) = walk.next_unit() else {
        panic!("a single unit");
    };
    let mut place = [0_u8; 200];
    assert!(last.copy(&mut place).is_ok());
    assert_eq!(place[0], single as u8);
    assert_eq!(walk.end(), Ok(()));
    assert_eq!(model.armed(), N);
    assert!(model.way_on_reaches_every_armed());
    let _ = chain;
}

#[test]
fn a_list_of_two_descriptors_is_published() {
    let list = ReceiveList::<2>::PUBLISHED;
    assert_eq!((list.start().get(), list.tail().get()), (0, 1));
}

#[test]
fn after_a_doorbell_pending_at_last_the_walk_offers_nothing_more() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    let mut walk = list.walk(&mut model);
    // The first unit copied: LAST is no longer the tail.
    let Some(Offered::Single(first)) = walk.next_unit() else {
        panic!("a single unit");
    };
    let mut place = [0_u8; 200];
    assert!(first.copy(&mut place).is_ok());
    // Every unit but LAST's copied; at LAST the doorbell is never taken.
    for _ in 1..N - 1 {
        let Some(Offered::Single(unit)) = walk.next_unit() else {
            panic!("a single unit");
        };
        assert!(unit.copy(&mut place).is_ok());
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
    let mut list = ReceiveList::<N>::PUBLISHED;
    let (served, ended) = serve(&mut list, &mut idle, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), ended, idle.rings), (0, Ok(()), 0));
    // Re-armed with the walker going on, LAST short of the tail: rung once.
    idle.air(100, Air::Addressed);
    idle.air(100, Air::Addressed);
    let (served, _) = serve(&mut list, &mut idle, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), idle.rings), (1, 1));
}

#[test]
fn a_copy_or_a_join_takes_a_place_of_exactly_the_unit_s_bytes() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
    model.air(100, Air::Addressed);
    model.air(600, Air::Addressed);
    model.air(0, Air::Addressed);
    let mut walk = list.walk(&mut model);
    let Some(Offered::Single(single)) = walk.next_unit() else {
        panic!("a single unit");
    };
    assert!(!single.is_empty());
    let mut exact = [0_u8; 100];
    assert_eq!(
        single.copy(&mut exact).map_err(|(refused, _)| refused),
        Ok(100)
    );
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("a chain");
    };
    assert_eq!((chain.len(), chain.is_empty()), (600, false));
    let mut short = [0_u8; 599];
    let Err((refused, chain)) = chain.join(&mut short) else {
        panic!("refused");
    };
    assert_eq!(refused, CopyRefused::Short { needed: 600 });
    let mut exact = [0_u8; 600];
    assert_eq!(
        chain.join(&mut exact).map_err(|(refused, _)| refused),
        Ok(600)
    );
    let Some(Offered::Single(empty)) = walk.next_unit() else {
        panic!("a single unit");
    };
    assert!(empty.is_empty());
    assert!(empty.discard().is_ok());
    assert_eq!(walk.end(), Ok(()));
}

#[test]
fn a_walk_let_go_after_a_rebind_rings_for_it_and_the_walker_goes_on() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::PUBLISHED;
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
        let _out = exchange.rebind(Buffer {
            id: 1000,
            frame: None,
        });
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
    let mut list = ReceiveList::<N>::PUBLISHED;
    model.air(100, Air::Addressed);
    model.air(100, Air::Addressed);
    model.doorbell = Doorbell::Stuck;
    {
        let mut walk = list.walk(&mut model);
        let Some(Offered::Single(first)) = walk.next_unit() else {
            panic!("a single unit");
        };
        assert!(first.copy(&mut [0_u8; 200]).is_ok());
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
    let mut list = ReceiveList::<N>::PUBLISHED;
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
