extern crate std;

use super::*;
use std::vec::Vec;

const BE: WmmUserPriority = WmmUserPriority::UP0;
/// Best effort's other TID.
const BE3: WmmUserPriority = WmmUserPriority::UP3;
const VI: WmmUserPriority = WmmUserPriority::UP5;
const VO: WmmUserPriority = WmmUserPriority::UP6;

type Station = TxQueues<1>;
type Access = TxQueues<3>;

fn q(tid: WmmUserPriority) -> QueueId<1> {
    QueueId::of_tid(tid)
}

fn peer<const PEERS: usize>(number: u8) -> Peer<PEERS> {
    Peer::new(number).unwrap()
}

fn of<const PEERS: usize>(number: u8, tid: WmmUserPriority) -> QueueId<PEERS> {
    QueueId::new(peer(number), tid)
}

fn set<const PEERS: usize, const N: usize>(queues: [QueueId<PEERS>; N]) -> QueueSet<PEERS> {
    let mut set = QueueSet::EMPTY;
    for queue in queues {
        set.insert(queue);
    }
    set
}

fn estimated(micros: u32) -> TxEstimate {
    TxEstimate::Estimated(oer_portable_time_values::Duration::from_micros(u64::from(
        micros,
    )))
}

/// A raise and an answer set a bit of a peer and a priority; a grant takes those of its
/// priorities and no other; a link's end takes its peer's.
#[test]
fn a_grant_takes_the_bits_of_its_priorities_and_a_links_end_its_peers() {
    let mut queues = Access::new();
    for (number, asked) in [(0, BE), (0, BE3), (0, VO), (1, BE)] {
        queues.wait(peer(number), asked);
    }
    queues.granted(peer(0), Priorities::EMPTY.with(BE).with(BE3).with(VI));
    assert_eq!(*queues.waits(), set([of(0, VO), of(1, BE)]));
    queues.wait(peer(0), BE);
    queues.left(peer(0));
    assert_eq!(*queues.waits(), set([of(1, BE)]));
}

/// A set names its queues in the order of their peers and TIDs, and which peers have one.
#[test]
fn a_set_names_its_queues_and_their_peers() {
    let queues = set([of::<3>(2, VO), of(0, BE3), of(0, BE)]);
    assert!(queues.each().eq([of(0, BE), of(0, BE3), of(2, VO)]));
    assert!(queues.of(peer(2)) && !queues.of(peer(1)));
    assert!(queues.has(of(2, VO)) && !queues.has(of(2, BE)));
}

/// Voice goes before best effort, and a queue that is not among those that may go is passed
/// over.
#[test]
fn the_highest_category_among_those_that_may_go_is_chosen() {
    let queues = Station::new();
    assert_eq!(queues.least_air(&set([q(BE)])), Some(q(BE)));
    assert_eq!(queues.least_air(&set([q(BE), q(VI)])), Some(q(VI)));
    assert_eq!(queues.least_air(&set([q(BE), q(VI), q(VO)])), Some(q(VO)));
    assert_eq!(queues.least_air(&QueueSet::EMPTY), None);
}

/// Within one access category the queue that had the least air goes next,
/// each attempt charged once; one of unknown cost is charged the dearest
/// known, never nothing.
#[test]
fn within_a_category_the_least_served_queue_goes_next() {
    let mut queues = Station::new();
    let both = set([q(BE), q(BE3)]);
    let mut served = Vec::new();
    for _ in 0..4 {
        let queue = queues.least_air(&both).unwrap();
        served.push(queue);
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(served, [q(BE), q(BE3), q(BE), q(BE3)]);
    queues.charge(q(BE), estimated(3000));
    queues.charge(q(BE3), estimated(5000));
    queues.charge(q(BE), TxEstimate::Unknown);
    assert_eq!(
        queues.least_air(&both),
        Some(q(BE3)),
        "BE took 3000 + 5000 more"
    );
}

/// Two peers share the air by what their attempts cost, and a peer's
/// several TIDs earn it no more than one: the peer with one TID goes as
/// often as the one with two.
#[test]
fn peers_share_the_air_and_several_tids_earn_a_peer_no_more() {
    let mut queues = Access::new();
    let among = set([of(0, BE), of(0, BE3), of(1, BE)]);
    let mut turns = [0_u32; 2];
    for _ in 0..12 {
        let queue = queues.least_air(&among).unwrap();
        turns[usize::from(queue.peer().to_u8())] += 1;
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(turns, [6, 6], "each peer half the air");
    // A dearer peer gets fewer attempts for the same air.
    let mut queues = Access::new();
    let among = set([of(0, BE), of(1, BE)]);
    let mut air = [0_u32; 2];
    for _ in 0..9 {
        let queue = queues.least_air(&among).unwrap();
        let cost = if queue.peer().to_u8() == 0 {
            2000
        } else {
            1000
        };
        air[usize::from(queue.peer().to_u8())] += cost;
        queues.charge(queue, estimated(cost));
    }
    assert!(air[0].abs_diff(air[1]) <= 2000, "{air:?}");
}

/// A queue that took the air alone for hours owes nothing for it: one of its category that
/// comes later shares the air with it, and the accounts are the differences alone.
#[test]
fn a_long_lone_queue_and_a_later_one_share_the_air() {
    for (lone, later) in [(of(0, BE), of(0, BE3)), (of(0, VO), of(1, VO))] {
        let mut queues = Access::new();
        let alone = set([lone]);
        for _ in 0..64 {
            queues.level(&alone);
            queues.charge(lone, estimated(u32::MAX / 8));
        }
        let both = set([lone, later]);
        let mut served = Vec::new();
        for _ in 0..6 {
            queues.level(&both);
            let queue = queues.least_air(&both).unwrap();
            served.push(queue);
            queues.charge(queue, estimated(1000));
        }
        let of_later = served.iter().filter(|queue| **queue == later);
        assert_eq!(of_later.count(), 3, "{served:?}");
    }
}

/// Each attempt is charged to its queue and to its peer; an attempt of
/// unknown cost is charged the dearest known one.
#[test]
fn an_attempt_is_charged_to_its_queue_and_its_peer_and_an_unknown_one_the_dearest() {
    let mut queues = Access::new();
    queues.charge(of(1, BE), estimated(100));
    queues.charge(of(1, BE), estimated(40));
    assert_eq!(queues.air(of(1, BE)).0, 140);
    queues.charge(of(1, VO), TxEstimate::Unknown);
    assert_eq!(queues.air(of(1, VO)).0, 100, "the dearest known");
    assert_eq!(
        queues.peer_served[1].map(|air| air.0),
        [140, 0, 0, 100],
        "each category's"
    );
    assert_eq!(
        [queues.peer_served[0], queues.peer_served[2]],
        [[AirTime::NONE; 4]; 2]
    );
    let mut fresh = Access::new();
    fresh.charge(of(0, BE), TxEstimate::Unknown);
    assert_eq!(fresh.air(of(0, BE)).0, 1, "never nothing");
}

/// Who comes among those that ask begins level with the least served of those that stayed,
/// and what it owes already is not forgiven; the accounts count from that least one.
#[test]
fn who_comes_begins_level_with_the_least_served_of_those_that_stayed() {
    let mut queues = Access::new();
    let two = set([of(0, BE), of(1, BE)]);
    queues.level(&two);
    queues.charge(of(0, BE), estimated(100));
    queues.charge(of(1, BE), estimated(70));
    queues.level(&set([of(0, BE), of(1, BE), of(2, BE)]));
    assert_eq!(accounts(&queues), [30, 0, 0], "2 had less: it is level");
    // 2 goes at once, and comes back owing its 50.
    queues.charge(of(2, BE), estimated(50));
    queues.level(&two);
    queues.charge(of(1, BE), estimated(40));
    queues.level(&set([of(0, BE), of(1, BE), of(2, BE)]));
    assert_eq!(accounts(&queues), [0, 10, 20], "0 stayed with 30");
}

/// When nobody stayed, every account begins anew: who had the air alone and was empty for a
/// moment owes nothing to who came in it.
#[test]
fn when_nobody_stayed_every_account_begins_anew() {
    let mut queues = Access::new();
    queues.level(&set([of(0, BE)]));
    queues.charge(of(0, BE), estimated(50_000));
    queues.level(&set([of(1, BE)]));
    queues.level(&set([of(0, BE), of(1, BE)]));
    assert_eq!(accounts(&queues), [0, 0, 0]);
}

/// Each category is levelled by itself: a peer that speaks little and always is no measure of
/// those that load, and a newcomer beside them is level with them.
#[test]
fn each_category_is_levelled_by_itself() {
    let mut queues = Access::new();
    let before = set([of(0, VO), of(1, BE)]);
    for _ in 0..100 {
        queues.level(&before);
        queues.charge(of(0, VO), estimated(10));
        queues.charge(of(1, BE), estimated(1000));
    }
    let after = set([of(0, VO), of(1, BE), of(2, BE)]);
    queues.level(&after);
    assert_eq!(accounts(&queues), [0, 0, 0]);
    // The talker's own best effort comes level too.
    queues.level(&set([of(0, VO), of(0, BE), of(1, BE), of(2, BE)]));
    assert!(!queues.had_less(of(0, BE), of(1, BE)));
}

/// The best effort accounts of the peers.
fn accounts(queues: &Access) -> [u32; 3] {
    queues.peer_served.map(|[best_effort, ..]| best_effort.0)
}

/// Within a category, the least served peer goes first, then its least
/// served queue.
#[test]
fn the_least_served_peer_goes_first_and_then_its_least_served_queue() {
    let mut queues = Access::new();
    let among = set([of(0, BE), of(1, BE), of(1, BE3)]);
    queues.charge(of(0, BE), estimated(100));
    queues.charge(of(1, BE), estimated(30));
    assert_eq!(queues.least_air(&among), Some(of(1, BE3)));
    queues.charge(of(1, BE3), estimated(100));
    assert_eq!(queues.least_air(&among), Some(of(0, BE)), "peer 1 took 130");
}

/// The counters hold a `u32` of microseconds: an estimate of `u32::MAX`
/// is charged as itself, one a microsecond longer as an unknown one, the
/// dearest known.
#[test]
fn an_estimate_past_a_u32_is_charged_as_an_unknown_one() {
    let largest = oer_portable_time_values::Duration::from_micros(u64::from(u32::MAX));
    let past = oer_portable_time_values::Duration::from_micros(u64::from(u32::MAX) + 1);

    let mut queues = Access::new();
    queues.charge(of(1, BE), estimated(100));
    queues.charge(of(1, VO), TxEstimate::Estimated(past));
    assert_eq!(queues.air(of(1, VO)).0, 100, "the dearest known");

    let mut known = Access::new();
    known.charge(of(0, BE), TxEstimate::Estimated(largest));
    known.charge(of(2, BE), TxEstimate::Unknown);
    assert_eq!(known.air(of(2, BE)).0, u32::MAX, "the dearest known");
}

/// An account is its place's: the next link in a place begins with what is left of the last
/// one's debt, pays it once, and shares the air from then on.
#[test]
fn a_new_link_pays_what_is_left_of_its_places_debt_once() {
    let mut queues = Access::new();
    let both = set([of(0, BE), of(1, BE)]);
    queues.level(&both);
    queues.charge(of(0, BE), estimated(3000));
    queues.left(peer(0));
    queues.level(&set([of(1, BE)]));
    queues.charge(of(1, BE), estimated(1000));
    let mut served = Vec::new();
    for _ in 0..7 {
        queues.level(&both);
        let queue = queues.least_air(&both).unwrap();
        served.push(queue.peer().to_u8());
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(
        served,
        [1, 1, 0, 1, 0, 1, 0],
        "2000 are left, and paid once"
    );
}

/// The accounts as their rule says them, every one written at every levelling.
struct Plain {
    asked: QueueSet<3>,
    served: [[AirTime; TIDS]; 3],
    peer_served: [[AirTime; 4]; 3],
}

impl Plain {
    fn level(&mut self, asking: &QueueSet<3>) {
        for category in WmmAccessCategory::ALL {
            let both = |queue: &QueueId<3>| self.asked.has(*queue) && asking.has(*queue);
            let any = |set: &QueueSet<3>, peer| {
                QueueId::of_category(peer, category).any(|queue| set.has(queue))
            };
            let least = Peer::every()
                .filter(|peer| any(&self.asked, *peer) && any(asking, *peer))
                .map(|peer| *category.select(peer.entry(&self.peer_served)))
                .min();
            for account in &mut self.peer_served {
                since(category.select_mut(account), least);
            }
            for peer in Peer::every() {
                let least = QueueId::of_category(peer, category)
                    .filter(both)
                    .map(|queue| queue.read(&self.served))
                    .min();
                for queue in QueueId::of_category(peer, category) {
                    since(queue.slot(&mut self.served), least);
                }
            }
        }
        self.asked = asking.clone();
    }

    fn charge(&mut self, queue: QueueId<3>, micros: u32) {
        queue.slot(&mut self.served).add(AirTime(micros));
        let peer = queue.peer().slot(&mut self.peer_served);
        queue.category().select_mut(peer).add(AirTime(micros));
    }
}

/// Going over those that owe alone leaves every account as going over all of them does.
#[test]
fn the_accounts_are_as_if_each_were_written_at_every_levelling() {
    let mut queues = Access::new();
    let mut plain = Plain {
        asked: QueueSet::EMPTY,
        served: [[AirTime::NONE; TIDS]; 3],
        peer_served: [[AirTime::NONE; 4]; 3],
    };
    let mut drawn = 0x2545_f491_u32;
    let mut draw = || {
        drawn ^= drawn << 13;
        drawn ^= drawn >> 17;
        drawn ^= drawn << 5;
        drawn
    };
    for _ in 0..4_000 {
        let word = draw();
        let queue = of(
            u8::try_from(word % 3).unwrap(),
            WmmUserPriority::ALL[usize::try_from(word >> 8 & 7).unwrap()],
        );
        if word >> 16 & 3 == 0 {
            let mut asking = QueueSet::EMPTY;
            let word = draw();
            for (at, queue) in QueueSet::<3>::ALL.each().enumerate() {
                if word >> at & 1 != 0 {
                    asking.insert(queue);
                }
            }
            queues.level(&asking);
            plain.level(&asking);
        } else {
            let micros = word >> 24;
            queues.charge(queue, estimated(micros));
            plain.charge(queue, micros);
        }
        assert_eq!(queues.served, plain.served);
        assert_eq!(queues.peer_served, plain.peer_served);
    }
}

/// What two sets have in common, and what of it is of a category, is each queue that both have, once.
#[test]
fn what_two_sets_have_in_common_is_what_each_has() {
    let every = || (0..4).flat_map(|peer| WmmUserPriority::ALL.map(|tid| of::<4>(peer, tid)));
    let (mut one, mut other) = (QueueSet::EMPTY, QueueSet::EMPTY);
    for (count, queue) in every().enumerate() {
        if count % 2 == 0 {
            one.insert(queue);
        }
        if count % 3 == 0 {
            other.insert(queue);
        }
    }
    let common = every().filter(|queue| one.has(*queue) && other.has(*queue));
    assert_eq!(one.each_both(&other).count(), common.clone().count());
    let mut both = one.each_both(&other);
    assert!(both.all(|queue| one.has(queue) && other.has(queue)));
    for category in WmmAccessCategory::ALL {
        let both: Vec<_> = one.each_of_both(&other, category).collect();
        let common = common.clone().filter(|queue| queue.category() == category);
        assert_eq!(both.len(), common.clone().count());
        assert!(common.clone().all(|queue| both.contains(&queue)));
        assert!(!both.is_empty());
    }
}

/// What a set says is what its queues say, asked one by one, in their order: of every number of peers that a last word may
/// have, and of sets with few and with many.
fn a_set_says_its_queues<const PEERS: usize>(draw: &mut impl FnMut() -> u32) {
    let every = || {
        let peers = Index::<PEERS>::every().map(Peer::of_index);
        peers.flat_map(|peer| WmmUserPriority::ALL.map(|tid| QueueId::new(peer, tid)))
    };
    for round in 0..200 {
        let mut drawn = || {
            let mut set = QueueSet::<PEERS>::EMPTY;
            for queue in every() {
                // One of two, of four and so on.
                if draw().is_multiple_of(2 << (round % 5)) {
                    set.insert(queue);
                }
            }
            set
        };
        let (one, other) = (drawn(), drawn());
        let those =
            |is: &dyn Fn(QueueId<PEERS>) -> bool| every().filter(|q| is(*q)).collect::<Vec<_>>();
        assert_eq!(one.each().collect::<Vec<_>>(), those(&|q| one.has(q)));
        assert_eq!(one.first(), those(&|q| one.has(q)).first().copied());
        assert_eq!(one.is_empty(), those(&|q| one.has(q)).is_empty());
        let both = one.each_both(&other).collect::<Vec<_>>();
        assert_eq!(both, those(&|q| one.has(q) && other.has(q)));
        let less = one.clone().less(&other);
        assert_eq!(
            less.each().collect::<Vec<_>>(),
            those(&|q| one.has(q) && !other.has(q))
        );
        let any = WmmUserPriority::ALL
            .into_iter()
            .filter(|tid| one.each().any(|q| q.tid() == *tid));
        assert_eq!(
            one.of_any().each().collect::<Vec<_>>(),
            any.collect::<Vec<_>>()
        );
        let by_category = one.by_category();
        for category in WmmAccessCategory::ALL {
            let of_it = |q: QueueId<PEERS>| q.category() == category;
            assert_eq!(
                one.each_of(category).collect::<Vec<_>>(),
                those(&|q| one.has(q) && of_it(q))
            );
            let both = one.each_of_both(&other, category).collect::<Vec<_>>();
            assert_eq!(both, those(&|q| one.has(q) && other.has(q) && of_it(q)));
            let peers = category.select(&by_category).each().map(Peer::of_index);
            let named = Index::every().map(Peer::of_index);
            let named = named.filter(|peer| one.each().any(|q| q.peer() == *peer && of_it(q)));
            assert_eq!(peers.collect::<Vec<_>>(), named.collect::<Vec<_>>());
            let stays = one.each_of(category).last();
            let mut left = one.clone();
            left.leave_of(category, [stays, other.each_of(category).next()]);
            let stays = |q| Some(q) == stays || Some(q) == other.each_of(category).next();
            assert_eq!(
                left.each().collect::<Vec<_>>(),
                those(&|q| one.has(q) && (!of_it(q) || stays(q)))
            );
        }
    }
    assert_eq!(QueueSet::<PEERS>::ALL.each().count(), PEERS * 8);
}

#[test]
fn a_set_of_any_number_of_peers_says_its_queues() {
    // A congruential generator's high half, from a fixed seed.
    let mut state = 759_u64;
    let mut draw = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as u32
    };
    a_set_says_its_queues::<1>(&mut draw);
    a_set_says_its_queues::<2>(&mut draw);
    a_set_says_its_queues::<3>(&mut draw);
    a_set_says_its_queues::<4>(&mut draw);
    a_set_says_its_queues::<16>(&mut draw);
    a_set_says_its_queues::<17>(&mut draw);
    a_set_says_its_queues::<32>(&mut draw);
}
