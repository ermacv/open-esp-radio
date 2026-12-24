//! The order in every order of events, against the walker that follows links
//! ([`crate::model`]).

use oer_portable_values_bounded::Index;
use static_assertions::assert_not_impl_any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::vec::Vec;

use crate::model::{Air, Buffer, Doorbell, FLOOR, Fate, Model, SIZE};
use crate::{
    Anomaly, CopyRefused, Cursor, LastLost, Offered, Pointer, RebindBlocked, ReceiveList, Stray,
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
/// they last, then stop; every chain joined, or with `NoPlace` every chain
/// left (the keeper with no long place), singles served without limit.
#[derive(Clone, Copy, Debug)]
enum Keep {
    Spares(usize),
    NoPlace,
}

/// The longest chain the tests join.
const PLACE: usize = 4096;

/// The unit of a frame of 600 bytes, from its header's first octet.
const UNIT: usize = FLOOR + 600;

/// The keeper's spares at rest, in the order in which they were given.
#[derive(Default)]
struct Pool(RefCell<VecDeque<Buffer>>);

impl oer_soc_espressif_family_radio_ieee80211_receive_keeper::Spares for Pool {
    type Buffer = Buffer;

    fn put(&self, buffer: Buffer) {
        self.0.borrow_mut().push_back(buffer);
    }

    fn pick(&self) -> Option<Buffer> {
        self.0.borrow_mut().pop_front()
    }
}

/// A spare buffer.
const fn spare(id: u32) -> Buffer {
    Buffer { id, frame: None }
}

fn serial(buffer: &Buffer) -> u32 {
    buffer.frame.map_or(0, |frame| frame.serial)
}

/// One service: the units as `keep` says, then the doorbell.
fn serve<const M: usize>(
    list: &mut ReceiveList<M>,
    model: &mut Model<M>,
    keep: Keep,
    next_spare: &mut u32,
) -> (Served, Ended) {
    let mut served = Served::default();
    let (mut spares, places) = match keep {
        Keep::Spares(spares) => (spares, true),
        Keep::NoPlace => (usize::MAX, false),
    };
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
            Offered::Chain(_) if !places => break,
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

/// The property: every armed descriptor is on the walker's way on but the
/// one the order holds, `tail + 1` exactly when `start` is `tail + 2`.
fn fenced<const M: usize>(model: &Model<M>, list: &ReceiveList<M>) -> bool {
    let held = list.tail().advance(1);
    let expected: Vec<usize> = if list.start() == list.tail().advance(2) {
        std::vec![held.get()]
    } else {
        Vec::new()
    };
    model.armed_off_the_way() == expected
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
    assert!(fenced(&model, &list));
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
    // N − 2 stored: the walker's list has N − 1, and its tail refuses an
    // addressed frame.
    assert_eq!(stored(&model).len(), N - 2);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(ended, Ok(()));
    assert_eq!(served.rebound, (1..=6).collect::<Vec<_>>());
    assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
}

#[test]
fn the_unit_at_last_with_next_zero_is_withheld_until_the_walker_leaves_it() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    // The walker's list written whole, the tail by a group frame: NEXT zero
    // at LAST; the held descriptor is not written.
    for _ in 0..N {
        model.air(100, Air::Unacknowledged);
    }
    assert_eq!(stored(&model).len(), N - 1);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(ended, Ok(()));
    // Every unit given: LAST's after the doorbell sent the walker on.
    assert_eq!(served.rebound, (1..=7).collect::<Vec<_>>());
    assert!(fenced(&model, &list));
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
        [(u32::from(chain as u8), (FLOOR + 600).div_ceil(SIZE))]
    );
    assert_eq!(served.rebound, [single]);
    assert_eq!(model.armed(), N);
    assert!(fenced(&model, &list));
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
    for _ in 0..N - 2 {
        model.air(100, Air::Addressed);
    }
    model.air(100, Air::Unacknowledged);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.rebound.len(), ended), (N - 1, Ok(())));
    for _ in 0..3 * N {
        assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
        let (served, _) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
        assert_eq!(served.rebound.len(), 1);
        assert!(fenced(&model, &list));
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
    // The held descriptor linked behind the old tail, the single's held.
    assert_eq!((list.tail().get(), list.start().get()), (N - 1, 1));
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
    assert_eq!(served.rebound, (1..=6).collect::<Vec<_>>());
    model.doorbell = Doorbell::Taken;
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(16), &mut spare);
    assert_eq!(served.rebound, [7]);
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
    assert_eq!(refused, CopyRefused::Short { needed: UNIT });
    let Ok(fit) = chain.fit::<PLACE>() else {
        panic!("fits");
    };
    assert_eq!(fit.join(&mut [0_u8; PLACE]), UNIT);
    assert_eq!(walk.end(), Ok(()));
}

#[test]
fn a_rebind_is_blocked_at_next_and_at_last_with_nothing_armed_ahead() {
    let at = |index| Index::<N>::new(index).unwrap();
    let zero = Cursor {
        last: Pointer::At(at(3)),
        next: Pointer::Zero,
    };
    assert_eq!(zero.blocks(at(3)), Some(RebindBlocked::NothingArmedAhead));
    assert_eq!(zero.blocks(at(2)), None);
    let moving = Cursor {
        last: Pointer::At(at(3)),
        next: Pointer::At(at(4)),
    };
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
            assert!(fenced(&model, &list), "seed {seed}");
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
    assert!(fenced(&model, &list));
}

#[test]
fn a_list_of_three_descriptors_is_published_with_its_last_held() {
    let list = ReceiveList::<3>::published::<Model<3>, 0>();
    assert_eq!((list.start().get(), list.tail().get()), (0, 1));
    assert!(fenced(&Model::<3>::published(), &list));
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
    for id in 0..N - 2 {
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
    assert!(fenced(&model, &list));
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
    assert_eq!((chain.len(), chain.is_empty()), (UNIT, false));
    let Err((refused, chain)) = chain.fit::<{ UNIT - 1 }>() else {
        panic!("refused");
    };
    assert_eq!(refused, CopyRefused::Short { needed: UNIT });
    let Ok(fit) = chain.fit::<UNIT>() else {
        panic!("fits");
    };
    assert_eq!(fit.join(&mut [0_u8; UNIT]), UNIT);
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
    assert!(fenced(&model, &list));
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
    use oer_portable_memory_hand_over::AffineSpscQueue;
    use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place, Stop};

    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; PLACE]; 2];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, PLACE>, N>::new();
    let spares = Pool::default();
    let mut places = AffineSpscQueue::<Place<'_, PLACE>, 2>::new();
    let (down_tx, down_rx) = down.split();
    let (places_tx, places_rx) = places.split();
    for place in &mut store {
        places_tx.try_send(place).unwrap();
    }
    spares.0.borrow_mut().push_back(spare(1000));
    let mut ends = Ends::<'_, '_, Pool, PLACE, PLACE, N, 2> {
        down: down_tx,
        spares: &spares,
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
                    assert_eq!(len.get(), 100);
                    given.push(serial(&buffer));
                    spares.0.borrow_mut().push_back(buffer);
                }
                Down::Joined { place, len } => {
                    assert_eq!(len.get(), UNIT);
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
    assert_eq!(given, [a, u32::from(b as u8), c, d]);
    assert_eq!(model.armed(), N);
    assert!(fenced(&model, &list));
}

#[test]
fn the_keeper_over_the_order_discards_a_chain_longer_than_its_places() {
    use oer_portable_memory_hand_over::AffineSpscQueue;
    use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place, Stop};

    const SHORT: usize = 300;
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; SHORT]; 1];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, SHORT>, N>::new();
    let spares = Pool::default();
    let mut places = AffineSpscQueue::<Place<'_, SHORT>, 1>::new();
    let (down_tx, down_rx) = down.split();
    let (places_tx, places_rx) = places.split();
    places_tx.try_send(&mut store[0]).unwrap();
    spares.0.borrow_mut().push_back(spare(1000));
    let mut ends = Ends::<'_, '_, Pool, SHORT, SHORT, N, 1> {
        down: down_tx,
        spares: &spares,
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
    assert!(fenced(&model, &list));
}

/// A frame nobody acknowledges whose descriptors span the walker's whole
/// list of `N − 1`: `(64 + bytes).div_ceil(256) == N − 1`.
const WHOLE: usize = 1_650;

#[test]
fn the_whole_list_chain_is_given_with_the_held_descriptor_appended_and_receive_goes_on() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    assert_eq!(model.air(WHOLE, Air::Unacknowledged).1, Fate::Stored);
    // The walker stands at the tail: nothing more is stored, and the held
    // descriptor was never written.
    assert_eq!(model.air(100, Air::Unacknowledged).1, Fate::Lost);
    assert!(fenced(&model, &list));
    let mut walk = list.walk(&mut model);
    let Some(Offered::Chain(chain)) = walk.next_unit() else {
        panic!("the whole-list chain is offered");
    };
    assert_eq!(chain.count(), N - 1);
    assert!(chain.discard().is_ok());
    assert_eq!(walk.end(), Ok(()));
    assert!(fenced(&model, &list));
    assert!(model.can_store());
    let (serial, fate) = model.air(100, Air::Addressed);
    assert_eq!(fate, Fate::Stored);
    let mut spare = 0;
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!(served.rebound, [serial]);
    assert!(fenced(&model, &list));
}

#[test]
fn the_whole_list_chain_joined_then_frames_are_stored_in_order() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(WHOLE, Air::Unacknowledged);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.joined.len(), ended), (1, Ok(())));
    assert_eq!(served.joined[0].1, N - 1);
    let serials: Vec<u32> = (0..3)
        .map(|_| model.air(100, Air::Addressed))
        .map(|(serial, fate)| {
            assert_eq!(fate, Fate::Stored);
            serial
        })
        .collect();
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.rebound, ended), (serials, Ok(())));
    assert!(fenced(&model, &list));
}

#[test]
fn the_whole_list_chain_reached_again_and_again_in_one_life_of_the_list() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for time in 0..40 {
        assert_eq!(
            model.air(WHOLE, Air::Unacknowledged).1,
            Fate::Stored,
            "time {time}"
        );
        let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
        assert_eq!((served.joined.len(), ended), (1, Ok(())), "time {time}");
        for _ in 0..3 {
            assert_eq!(
                model.air(100, Air::Addressed).1,
                Fate::Stored,
                "time {time}"
            );
        }
        let (served, _) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
        assert_eq!(served.rebound.len(), 3, "time {time}");
        assert!(fenced(&model, &list), "time {time}");
    }
}

#[test]
fn a_chain_ending_in_the_tail_is_given_once_the_walker_leaves_it() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    for _ in 0..3 {
        model.air(100, Air::Unacknowledged);
    }
    // Four descriptors, d3 to d6, the tail.
    let (chain, fate) = model.air(800, Air::Unacknowledged);
    assert_eq!(fate, Fate::Stored);
    // The singles leave; the walker does not move at the doorbell: the chain
    // at LAST is not offered yet.
    model.doorbell = Doorbell::Inert;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(3), &mut spare);
    assert_eq!(
        (served.rebound.len(), served.joined.len(), ended),
        (3, 0, Ok(()))
    );
    assert!(fenced(&model, &list));
    model.doorbell = Doorbell::Taken;
    let (served, _) = serve(&mut list, &mut model, Keep::Spares(3), &mut spare);
    assert_eq!(served.joined, [(u32::from(chain as u8), 4)]);
    assert!(fenced(&model, &list));
    assert!(model.can_store());
}

#[test]
fn the_keeper_over_the_order_counts_the_whole_list_chain_and_goes_on() {
    use oer_portable_memory_hand_over::AffineSpscQueue;
    use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place, Stop};

    const SHORT: usize = 300;
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut store = [[0_u8; SHORT]; 1];
    let mut down = AffineSpscQueue::<Down<'_, Buffer, SHORT>, N>::new();
    let spares = Pool::default();
    let mut places = AffineSpscQueue::<Place<'_, SHORT>, 1>::new();
    let (down_tx, down_rx) = down.split();
    let (places_tx, places_rx) = places.split();
    places_tx.try_send(&mut store[0]).unwrap();
    spares.0.borrow_mut().push_back(spare(1000));
    let mut ends = Ends::<'_, '_, Pool, SHORT, SHORT, N, 1> {
        down: down_tx,
        spares: &spares,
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

/// One event of an exhaustive sequence.
#[derive(Clone, Copy, Debug)]
enum Event {
    /// A frame of `descriptors` from the walker's way on.
    Frame { descriptors: usize, air: Air },
    /// A service with the keeper as `keep` says.
    Serve(Keep),
}

/// The ring of the exhaustive search: four descriptors, the walker's list
/// three.
const SMALL: usize = 4;

/// The bytes after the header of a frame of `descriptors` in the model's
/// buffers: `(64 + bytes).div_ceil(256) == descriptors`.
const fn bytes_of(descriptors: usize) -> usize {
    match descriptors {
        1 => 100,
        2 => 300,
        _ => 600,
    }
}

/// Every event of the alphabet: a frame of one, two or three descriptors
/// (three: the walker's whole list), addressed or not; a service with no
/// spare, one spare, every spare, or no long place.
fn alphabet() -> Vec<Event> {
    let mut events = Vec::new();
    for descriptors in 1..SMALL {
        for air in [Air::Addressed, Air::Unacknowledged] {
            events.push(Event::Frame { descriptors, air });
        }
    }
    for keep in [
        Keep::Spares(0),
        Keep::Spares(1),
        Keep::Spares(SMALL),
        Keep::NoPlace,
    ] {
        events.push(Event::Serve(keep));
    }
    events
}

/// The state of one sequence so far.
#[derive(Clone)]
struct Run {
    model: Model<SMALL>,
    list: ReceiveList<SMALL>,
    spare: u32,
    given: Vec<u8>,
}

/// Step `run` by `event`, checking after every service that every descriptor
/// is in the walker's list, held or completed, and that after a service that
/// left nothing to give the walker can store a frame.
fn step(run: &mut Run, event: Event, path: &[Event]) {
    match event {
        Event::Frame { descriptors, air } => {
            run.model.air(bytes_of(descriptors), air);
        }
        Event::Serve(keep) => {
            let (served, ended) = serve(&mut run.list, &mut run.model, keep, &mut run.spare);
            assert_eq!(ended, Ok(()), "{path:?}");
            run.given
                .extend(served.given.iter().map(|serial| *serial as u8));
            assert!(fenced(&run.model, &run.list), "{path:?}");
            if let Keep::Spares(SMALL) = keep {
                assert!(run.model.can_store(), "the walker stopped: {path:?}");
            }
        }
    }
}

/// Every sequence of up to `depth` events from `run`; each ends drained, and
/// every frame the walker stored was given once, in the order stored.
fn search(run: &Run, depth: usize, path: &mut Vec<Event>, events: &[Event], count: &mut u64) {
    // Drained: everything stored is given, in order.
    let mut drained = run.clone();
    step(&mut drained, Event::Serve(Keep::Spares(SMALL)), path);
    let stored: Vec<u8> = drained
        .model
        .fates
        .iter()
        .filter(|(_, fate)| *fate == Fate::Stored)
        .map(|(serial, _)| *serial as u8)
        .collect();
    assert_eq!(drained.given, stored, "{path:?}");
    *count += 1;
    if depth == 0 {
        return;
    }
    for &event in events {
        let mut next = run.clone();
        path.push(event);
        step(&mut next, event, path);
        search(&next, depth - 1, path, events, count);
        path.pop();
    }
}

#[test]
fn no_sequence_of_frames_and_services_stops_the_walker_or_loses_a_frame() {
    let events = alphabet();
    let run = Run {
        model: Model::<SMALL>::published(),
        list: ReceiveList::<SMALL>::published::<Model<SMALL>, 0>(),
        spare: 0,
        given: Vec::new(),
    };
    let mut count = 0;
    // Every sequence of up to six events over the ten: 1 111 111 of them.
    search(&run, 6, &mut Vec::new(), &events, &mut count);
    assert_eq!(count, 1_111_111);
}

#[test]
fn a_unit_longer_than_the_walker_s_list_is_a_length_anomaly() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    // The chain over the whole list; the doorbell after the append taken
    // without moving the walker: the held one is appended, nothing is held.
    model.air(WHOLE, Air::Unacknowledged);
    model.doorbell = Doorbell::Inert;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.joined.len(), ended), (0, Ok(())));
    assert_eq!(list.tail().get(), N - 1);
    // The walker writes on into the appended descriptor as if the chain went
    // on: one unit of N descriptors from `start`, ending at the tail.
    model.extend_past_its_list(N - 2, N - 1, 40);
    let mut walk = list.walk(&mut model);
    assert!(walk.next_unit().is_none());
    assert_eq!(
        walk.end(),
        Err(Anomaly::Length {
            word: (false, Some(40))
        })
    );
}

// The HAL gives the unit's buffer out for each of these: a second one would
// give one buffer twice.
assert_not_impl_any!(crate::Exchangeable<2, ()>: Clone, Copy, Default);

// The HAL gives the walker the unit's buffers for each of these: a second one
// would give them while the processor holds them.
assert_not_impl_any!(crate::Rearmable<2>: Clone, Copy, Default);

/// An address of no descriptor.
const STRAY: Stray = Stray::new(0x5_4321);
const FOREIGN: Pointer<N> = Pointer::Elsewhere(STRAY);
const LOST: Ended = Err(Anomaly::Last(LastLost::Elsewhere(STRAY)));
const LEFT: Ended = Err(Anomaly::Next(STRAY));

/// Nothing more is offered and no doorbell is rung after the cursor failed, and
/// every later walk's end says so, with a cursor that reads well again too.
fn stays(list: &mut ReceiveList<N>, model: &mut Model<N>, anomaly: Ended) {
    let rings = model.rings;
    for (last, next) in [(model.reads_last, model.reads_next), (None, None)] {
        (model.reads_last, model.reads_next) = (last, next);
        let mut walk = list.walk(model);
        assert!(walk.next_unit().is_none());
        assert_eq!(walk.end(), anomaly);
    }
    assert_eq!(model.rings, rings);
}

#[test]
fn a_last_at_zero_is_the_walker_s_own_until_a_service_reads_it_at_a_descriptor() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    // Nothing completed since the publication: a service finds nothing.
    let nothing = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!(nothing, (Served::default(), Ok(())));
    model.air(100, Air::Addressed);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!((served.rebound.len(), ended), (1, Ok(())));
    // After that the same zero is a cursor lost.
    model.air(100, Air::Addressed);
    model.reads_last = Some(Pointer::Zero);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
    assert_eq!(served, Served::default());
    let zero = Err(Anomaly::Last(LastLost::Zero));
    assert_eq!(ended, zero);
    stays(&mut list, &mut model, zero);
}

#[test]
fn a_cursor_word_outside_the_list_is_an_anomaly_at_any_time_with_its_word() {
    // LAST, NEXT, and both: told once, by the first word read.
    for (last, next, anomaly) in [
        (Some(FOREIGN), None, LOST),
        (None, Some(FOREIGN), LEFT),
        (Some(FOREIGN), Some(Pointer::Elsewhere(Stray::new(1))), LOST),
    ] {
        for completed in [0, 1] {
            let mut model = Model::<N>::published();
            let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
            let mut spare = 0;
            for _ in 0..completed {
                model.air(100, Air::Addressed);
                let (_, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
                assert_eq!(ended, Ok(()));
            }
            model.air(100, Air::Addressed);
            (model.reads_last, model.reads_next) = (last, next);
            let (served, ended) = serve(&mut list, &mut model, Keep::Spares(N), &mut spare);
            assert_eq!(served, Served::default(), "{anomaly:?} after {completed}");
            assert_eq!(ended, anomaly);
            stays(&mut list, &mut model, anomaly);
        }
    }
    // Nothing was ever completed: LAST zero is the walker's own, NEXT is not.
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.reads_next = Some(FOREIGN);
    stays(&mut list, &mut model, LEFT);
}

#[test]
fn a_cursor_lost_during_a_service_ends_it_with_what_it_gave() {
    // At the end's doorbell: what was given stays given, and the end answers.
    for (last, next, anomaly) in [(Some(FOREIGN), None, LOST), (None, Some(FOREIGN), LEFT)] {
        let mut model = Model::<N>::published();
        let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
        model.air(100, Air::Addressed);
        let mut walk = list.walk(&mut model);
        let Some(Offered::Single(first)) = walk.next_unit() else {
            panic!("a single unit");
        };
        let Ok(exchange) = first.exchange() else {
            panic!("exchangeable");
        };
        assert_eq!(serial(&exchange.rebind(spare(1000))), 1);
        let port = walk.port_for_tests();
        (port.reads_last, port.reads_next) = (last, next);
        assert_eq!(walk.end(), anomaly);
        stays(&mut list, &mut model, anomaly);
    }
    // At the doorbell that sends the walker on from the unit at `LAST`: the
    // unit is not given.
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    model.air(WHOLE, Air::Unacknowledged);
    let mut walk = list.walk(&mut model);
    walk.port_for_tests().reads_last = Some(Pointer::Zero);
    assert!(walk.next_unit().is_none());
    let zero = Err(Anomaly::Last(LastLost::Zero));
    assert_eq!(walk.end(), zero);
    stays(&mut list, &mut model, zero);
}

#[test]
fn the_first_anomaly_of_a_walk_is_the_one_its_end_answers() {
    let mut model = Model::<N>::published();
    let mut list = ReceiveList::<N>::published::<Model<N>, 0>();
    let mut spare = 0;
    model.air(100, Air::Addressed);
    model.air(100, Air::Addressed);
    // The second unit's length is wrong; the doorbell for the first, after it,
    // is not taken.
    model.corrupt_length(1, 10);
    model.doorbell = Doorbell::Stuck;
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(4), &mut spare);
    assert_eq!(served.rebound, [1]);
    let word = (false, Some(10));
    assert_eq!(ended, Err(Anomaly::Length { word }));
    // What the list keeps for the walks after it is the walker's own.
    stays(&mut list, &mut model, Err(Anomaly::DoorbellPending));
}

/// On a list of four a chain of three is the walker's whole list. It ends
/// between the two reads of a service: `LAST` still names the descriptor before
/// `start`, `NEXT` is zero already.
#[test]
fn a_chain_over_the_whole_list_between_the_two_reads_is_the_next_service_s() {
    let mut model = Model::<4>::published();
    let mut list = ReceiveList::<4>::published::<Model<4>, 0>();
    let mut spare = 0;
    model.air(100, Air::Addressed);
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
    assert_eq!((served.rebound.len(), ended, model.rings), (1, Ok(()), 1));
    assert_eq!((list.start().get(), list.tail().get()), (1, 3));
    model.between = Some((3 * SIZE - FLOOR, Air::Unacknowledged));
    let torn = serve(&mut list, &mut model, Keep::Spares(4), &mut spare);
    assert_eq!(model.fates.last(), Some(&(2, Fate::Stored)));
    assert_eq!(
        torn,
        (Served::default(), Ok(())),
        "nothing, as far as it tells"
    );
    assert_eq!(model.rings, 1, "and nothing re-armed");
    // Its completion pends the service that reads the pair whole.
    let (served, ended) = serve(&mut list, &mut model, Keep::Spares(4), &mut spare);
    assert_eq!((served.joined, ended), (std::vec![(2, 3)], Ok(())));
    assert!(fenced(&model, &list));
    for _ in 0..8 {
        assert_eq!(model.air(100, Air::Addressed).1, Fate::Stored);
        let (served, ended) = serve(&mut list, &mut model, Keep::Spares(1), &mut spare);
        assert_eq!((served.rebound.len(), ended), (1, Ok(())));
    }
}
