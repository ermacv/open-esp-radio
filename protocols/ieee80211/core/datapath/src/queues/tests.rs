extern crate std;

use super::*;
use std::vec::Vec;

const BE: WmmUserPriority = WmmUserPriority::UP0;
/// Best effort's other TID.
const BE3: WmmUserPriority = WmmUserPriority::UP3;
const VI: WmmUserPriority = WmmUserPriority::UP5;
const VO: WmmUserPriority = WmmUserPriority::UP6;

type Station = TxQueues<u32, 16, 1>;
type Access = TxQueues<u32, 32, 3>;

fn q(tid: WmmUserPriority) -> QueueId<1> {
    QueueId::of_tid(tid)
}

fn peer<const PEERS: usize>(number: u8) -> Peer<PEERS> {
    Peer::new(number).unwrap()
}

fn of<const PEERS: usize>(number: u8, tid: WmmUserPriority) -> QueueId<PEERS> {
    QueueId::new(peer(number), tid)
}

fn msdu(tag: u32, priority: WmmUserPriority) -> OutboundMsdu<u32> {
    OutboundMsdu {
        memory: tag,
        length: 60,
        priority,
    }
}

fn estimated(micros: u32) -> TxEstimate {
    TxEstimate::Estimated(oer_portable_time_values::Duration::from_micros(u64::from(
        micros,
    )))
}

/// Each queue keeps its order; nothing of one is taken from another.
#[test]
fn each_queue_keeps_its_order_and_its_own_msdus() {
    let mut queues = Station::new();
    for (tag, tid) in [(1, BE), (2, VO), (3, BE), (4, VO)] {
        assert!(queues.push(q(tid), msdu(tag, tid)).is_ok());
    }
    assert_eq!(queues.pop(q(BE)).map(|m| m.memory), Some(1));
    assert_eq!(queues.pop(q(BE)).map(|m| m.memory), Some(3));
    assert_eq!(queues.pop(q(BE)).map(|m| m.memory), None);
    assert_eq!(queues.pop(q(VO)).map(|m| m.memory), Some(2));
    assert!(queues.push_front(q(VO), msdu(0, VO)).is_ok());
    assert_eq!(
        queues.pop(q(VO)).map(|m| m.memory),
        Some(0),
        "back at its head"
    );
    assert_eq!(queues.pop(q(VO)).map(|m| m.memory), Some(4));
    assert_eq!(queues.count(), 0);
}

/// A TID blocked by its window holds only its own queue: the other TID of
/// the same access category is chosen while it waits.
#[test]
fn a_tid_blocked_by_its_window_does_not_hold_another_tid_of_its_category() {
    let mut queues = Station::new();
    assert!(queues.push(q(BE), msdu(1, BE)).is_ok());
    assert!(queues.push(q(BE3), msdu(2, BE3)).is_ok());
    queues.block(q(BE));
    assert_eq!(queues.select(None), Some(q(BE3)));
    queues.block(q(BE3));
    assert_eq!(queues.select(None), None, "both wait for their windows");
    assert_eq!(queues.select(None), None);
    queues.unblock();
    assert!(queues.select(None).is_some());
}

/// Voice goes before a best-effort backlog, and a held queue is passed
/// over.
#[test]
fn voice_goes_before_a_best_effort_backlog_and_a_held_queue_is_passed_over() {
    let mut queues = Station::new();
    for tag in 0..8 {
        assert!(queues.push(q(BE), msdu(tag, BE)).is_ok());
    }
    assert_eq!(queues.select(None), Some(q(BE)));
    assert!(queues.push(q(VI), msdu(100, VI)).is_ok());
    assert_eq!(queues.select(None), Some(q(VI)));
    assert!(queues.push(q(VO), msdu(101, VO)).is_ok());
    assert_eq!(
        queues.select(None),
        Some(q(VO)),
        "voice waits for no backlog"
    );
    assert_eq!(
        queues.select(Some(q(VO))),
        Some(q(VI)),
        "the held queue waits"
    );
}

/// Within one access category the queue that had the least air goes next,
/// each attempt charged once; one of unknown cost is charged the dearest
/// known, never nothing; a queue that starts holding MSDUs takes no credit
/// for its idle time.
#[test]
fn within_a_category_the_least_served_queue_goes_next() {
    let mut queues = Station::new();
    for tag in 0..4 {
        assert!(queues.push(q(BE), msdu(tag, BE)).is_ok());
        assert!(queues.push(q(BE3), msdu(10 + tag, BE3)).is_ok());
    }
    let mut served = Vec::new();
    for _ in 0..4 {
        let queue = queues.select(None).unwrap();
        served.push(queue);
        let _msdu = queues.pop(queue);
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(
        served.iter().filter(|queue| **queue == q(BE)).count(),
        2,
        "{served:?}"
    );
    queues.charge(q(BE), estimated(3000));
    queues.charge(q(BE), TxEstimate::Unknown);
    assert_eq!(
        queues.select(None),
        Some(q(BE3)),
        "BE took 3000 + 3000 more"
    );
    while queues.pop(q(BE3)).is_some() {}
    queues.charge(q(BE), estimated(50_000));
    while queues.pop(q(BE)).is_some() {}
    assert!(queues.push(q(BE), msdu(1, BE)).is_ok());
    assert!(queues.push(q(BE3), msdu(2, BE3)).is_ok());
    let first = queues.select(None).unwrap();
    let _msdu = queues.pop(first);
    queues.charge(first, estimated(1000));
    assert_ne!(queues.select(None), Some(first), "the other goes next");
}

/// Two peers share the air by what their attempts cost, and a peer's
/// several TIDs earn it no more than one: the peer with one TID goes as
/// often as the one with two.
#[test]
fn peers_share_the_air_and_several_tids_earn_a_peer_no_more() {
    let mut queues = Access::new();
    for tag in 0..8 {
        assert!(queues.push(of(0, BE), msdu(tag, BE)).is_ok());
        assert!(queues.push(of(0, BE3), msdu(100 + tag, BE3)).is_ok());
        assert!(queues.push(of(1, BE), msdu(200 + tag, BE)).is_ok());
    }
    let mut turns = [0_u32; 2];
    for _ in 0..12 {
        let queue = queues.select(None).unwrap();
        turns[usize::from(queue.peer().to_u8())] += 1;
        let _msdu = queues.pop(queue);
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(turns, [6, 6], "each peer half the air");
    // A dearer peer gets fewer attempts for the same air.
    let mut queues = Access::new();
    for tag in 0..8 {
        assert!(queues.push(of(0, BE), msdu(tag, BE)).is_ok());
        assert!(queues.push(of(1, BE), msdu(100 + tag, BE)).is_ok());
    }
    let mut air = [0_u32; 2];
    for _ in 0..9 {
        let queue = queues.select(None).unwrap();
        let cost = if queue.peer().to_u8() == 0 {
            2000
        } else {
            1000
        };
        air[usize::from(queue.peer().to_u8())] += cost;
        let _msdu = queues.pop(queue);
        queues.charge(queue, estimated(cost));
    }
    assert!(air[0].abs_diff(air[1]) <= 2000, "{air:?}");
}

/// A full pool refuses with the MSDU back; a stop takes every MSDU, once.
#[test]
fn a_full_pool_refuses_and_a_drain_returns_every_msdu_once() {
    let mut queues = TxQueues::<u32, 4, 1>::new();
    for tag in 0..4 {
        let tid = WmmUserPriority::new(tag as u8 % 8).unwrap();
        assert!(queues.push(q(tid), msdu(tag, BE)).is_ok());
    }
    assert!(!queues.has_room());
    assert_eq!(
        queues.push(q(BE), msdu(9, BE)).err().map(|m| m.memory),
        Some(9)
    );
    let mut back = Vec::new();
    queues.drain(|msdu| back.push(msdu.memory));
    back.sort_unstable();
    assert_eq!(back, [0, 1, 2, 3]);
    assert!(queues.count() == 0 && queues.has_room());
    for tag in 0..4 {
        assert!(queues.push(q(VO), msdu(tag, VO)).is_ok());
    }
    let mut any = Vec::new();
    while let Some(msdu) = queues.pop_any() {
        any.push(msdu.memory);
    }
    assert_eq!(any, [0, 1, 2, 3]);
}

/// A queue that took the air alone for long keeps its account small, so a
/// queue of its category that starts later shares the air with it rather
/// than lose every tie to it: accounts never saturate.
#[test]
fn a_long_lone_queue_s_account_stays_small_and_a_later_one_shares_the_air() {
    let mut queues = Station::new();
    assert!(queues.push(q(BE), msdu(0, BE)).is_ok());
    for _ in 0..64 {
        queues.charge(q(BE), estimated(u32::MAX / 8));
    }
    for tag in 1..5 {
        assert!(queues.push(q(BE), msdu(tag, BE)).is_ok());
        assert!(queues.push(q(BE3), msdu(10 + tag, BE3)).is_ok());
    }
    let mut served = Vec::new();
    for _ in 0..6 {
        let queue = queues.select(None).unwrap();
        served.push(queue);
        let _msdu = queues.pop(queue);
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(
        served.iter().filter(|queue| **queue == q(BE3)).count(),
        3,
        "{served:?}"
    );
}

/// Voice that holds the air for long beside a starved best-effort queue
/// keeps its account below its end: a second voice queue that starts later
/// shares the air with it.
#[test]
fn a_category_s_accounts_stay_small_beside_a_starved_lower_one() {
    const VO: WmmUserPriority = WmmUserPriority::UP6;
    const VO7: WmmUserPriority = WmmUserPriority::UP7;
    let mut queues = Station::new();
    assert!(queues.push(q(BE), msdu(0, BE)).is_ok());
    assert!(queues.push(q(VO), msdu(1, VO)).is_ok());
    for _ in 0..64 {
        queues.charge(q(VO), estimated(u32::MAX / 8));
    }
    for tag in 2..6 {
        assert!(queues.push(q(VO), msdu(tag, VO)).is_ok());
        assert!(queues.push(q(VO7), msdu(10 + tag, VO7)).is_ok());
    }
    let mut served = Vec::new();
    for _ in 0..6 {
        let queue = queues.select(None).unwrap();
        served.push(queue);
        let _msdu = queues.pop(queue);
        queues.charge(queue, estimated(1000));
    }
    assert_eq!(
        served.iter().filter(|queue| **queue == q(VO7)).count(),
        3,
        "{served:?}"
    );
}

/// A peer's MSDUs come out once, its accounts start anew, and
/// leaves the other peer's queues as they were.
#[test]
fn a_peer_s_drain_returns_its_msdus_and_only_its_own() {
    let mut queues = TxQueues::<u32, 8, 2>::new();
    assert!(queues.push(of(0, BE), msdu(1, BE)).is_ok());
    assert!(queues.push(of(0, BE3), msdu(2, BE3)).is_ok());
    assert!(queues.push(of(1, BE), msdu(3, BE)).is_ok());
    queues.charge(of(0, BE), estimated(5_000));
    queues.block(of(0, BE3));
    let mut back = Vec::new();
    while let Some(msdu) = queues.pop_peer(peer(0)) {
        back.push(msdu.memory);
    }
    queues.reset_peer(peer(0));
    back.sort_unstable();
    assert_eq!(back, [1, 2]);
    assert_eq!(
        queues.select(None),
        Some(of(1, BE)),
        "the other peer's stays"
    );
    // A later association in the place starts with no debt and no block.
    assert!(queues.push(of(0, BE3), msdu(4, BE3)).is_ok());
    assert!(queues.ready(of(0, BE3)));
    let mut rest = Vec::new();
    queues.drain(|msdu| rest.push(msdu.memory));
    rest.sort_unstable();
    assert_eq!(rest, [3, 4], "each MSDU once");
}

/// Each attempt is charged to its queue and to its peer; an attempt of
/// unknown cost is charged the dearest known one.
#[test]
fn an_attempt_is_charged_to_its_queue_and_its_peer_and_an_unknown_one_the_dearest() {
    let mut queues = Access::new();
    queues.charge(of(1, BE), estimated(100));
    queues.charge(of(1, BE), estimated(40));
    assert_eq!(queues.air(of(1, BE)), 140);
    queues.charge(of(1, VO), TxEstimate::Unknown);
    assert_eq!(queues.air(of(1, VO)), 100, "the dearest known");
    assert_eq!(queues.peer_served, [0, 240, 0]);
    let mut fresh = Access::new();
    fresh.charge(of(0, BE), TxEstimate::Unknown);
    assert_eq!(fresh.air(of(0, BE)), 1, "never nothing");
}

/// Accounts halve together once one passes half their range, so their
/// order holds and none saturates; below it nothing halves.
#[test]
fn the_accounts_of_a_kind_halve_together_once_one_passes_half_their_range() {
    let half = u32::MAX / 2;
    let mut queues = Access::new();
    queues.charge(of(0, BE3), estimated(6));
    queues.charge(of(2, BE), estimated(10));
    queues.charge(of(0, BE), estimated(half - 6));
    assert_eq!(queues.air(of(0, BE)), half - 6);
    assert_eq!(queues.peer_served, [half, 0, 10], "at half: nothing halves");
    queues.charge(of(0, BE), estimated(2));
    assert_eq!(
        queues.peer_served,
        [(half + 2) >> 1, 0, 5],
        "the peers halve"
    );
    assert_eq!(queues.air(of(0, BE)), half - 4, "no queue passed half");
    assert_eq!(queues.air(of(0, BE3)), 6);
    queues.charge(of(0, BE), estimated(4));
    assert_eq!(queues.air(of(0, BE)), half, "at half: nothing halves");
    queues.charge(of(0, BE), estimated(1));
    assert_eq!(queues.air(of(0, BE)), (half + 1) >> 1, "the queues halve");
    assert_eq!(queues.air(of(0, BE3)), 3, "the peer's other queue with it");
    assert_eq!(
        queues.air(of(2, BE)),
        10,
        "another peer's queues keep theirs"
    );
    assert_eq!(queues.peer_served[0], ((half + 2) >> 1) + 5);
}

/// A queue that starts to hold MSDUs starts level with the least served
/// queue of its peer and category that holds MSDUs, never below its own;
/// a queue that holds none does not count.
#[test]
fn a_queue_that_starts_to_hold_msdus_starts_level_with_the_least_served_busy_one() {
    let mut queues = Station::new();
    assert!(queues.push(q(BE), msdu(1, BE)).is_ok());
    queues.charge(q(BE), estimated(100));
    assert!(queues.push(q(VO), msdu(2, VO)).is_ok());
    assert_eq!(queues.air(q(VO)), 0, "another category does not count");
    assert!(queues.push(q(BE3), msdu(3, BE3)).is_ok());
    assert_eq!(queues.air(q(BE3)), 100, "level with UP0");
    assert_eq!(queues.pop(q(BE3)).map(|m| m.memory), Some(3));
    assert_eq!(queues.pop(q(BE)).map(|m| m.memory), Some(1));
    queues.charge(q(BE), estimated(100));
    assert!(queues.push(q(BE3), msdu(4, BE3)).is_ok());
    assert_eq!(queues.air(q(BE3)), 100, "UP0 holds none: UP3 keeps its own");
}

/// A peer that starts to hold MSDUs starts level with the least served
/// peer that holds MSDUs; one that already held MSDUs, or a peer that holds
/// none, changes nothing.
#[test]
fn a_peer_that_starts_to_hold_msdus_starts_level_with_the_least_served_busy_peer() {
    let mut queues = Access::new();
    assert!(queues.push(of(0, BE), msdu(1, BE)).is_ok());
    queues.charge(of(0, BE), estimated(100));
    queues.charge(of(1, BE), estimated(50));
    assert!(queues.push(of(2, VO), msdu(2, VO)).is_ok());
    assert_eq!(queues.peer_served, [100, 50, 100], "peer 1 holds none");
    queues.charge(of(0, BE), estimated(100));
    assert!(queues.push(of(2, BE), msdu(3, BE)).is_ok());
    assert_eq!(queues.peer_served[2], 100, "peer 2 held MSDUs already");
}

/// Within a category, the least served peer goes first, then its least
/// served queue.
#[test]
fn the_least_served_peer_goes_first_and_then_its_least_served_queue() {
    let mut queues = Access::new();
    for (tag, peer, tid) in [(1, 0, BE), (2, 1, BE), (3, 1, BE3)] {
        assert!(queues.push(of(peer, tid), msdu(tag, tid)).is_ok());
    }
    queues.charge(of(0, BE), estimated(100));
    queues.charge(of(1, BE), estimated(30));
    assert_eq!(queues.select(None), Some(of(1, BE3)));
    queues.charge(of(1, BE3), estimated(100));
    assert_eq!(queues.select(None), Some(of(0, BE)), "peer 1 took 130");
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
    assert_eq!(queues.air(of(1, VO)), 100, "the dearest known");

    let mut known = Access::new();
    known.charge(of(0, BE), TxEstimate::Estimated(largest));
    known.charge(of(2, BE), TxEstimate::Unknown);
    assert_eq!(
        known.air(of(2, BE)),
        u32::MAX >> 1,
        "the dearest known is u32::MAX, halved with its queue"
    );
}

/// A peer's last TID is its own: its drain returns that TID's MSDU, its
/// reset clears that TID's wait, and the other peer's queues stay.
#[test]
fn a_peer_s_last_tid_drains_and_resets_with_it() {
    let last = WmmUserPriority::UP7;
    let mut queues = TxQueues::<u32, 8, 2>::new();
    assert!(queues.push(of(0, last), msdu(1, last)).is_ok());
    assert!(queues.push(of(1, last), msdu(2, last)).is_ok());
    assert_eq!(queues.pop_peer(peer(0)).map(|m| m.memory), Some(1));
    assert_eq!(queues.pop_peer(peer(0)).map(|m| m.memory), None);
    assert!(queues.push(of(0, last), msdu(3, last)).is_ok());
    queues.block(of(0, last));
    queues.reset_peer(peer(0));
    assert!(queues.ready(of(0, last)), "the reset clears its wait");
    assert!(queues.ready(of(1, last)), "the other peer's stays");
}

/// A reset starts the peer's whole account anew: the next association in
/// its place does not pay for the last one's air, and starts level with
/// the least served busy peer.
#[test]
fn a_reset_peer_s_account_starts_at_zero_and_its_next_association_pays_nothing_old() {
    let mut queues = TxQueues::<u32, 8, 2>::new();
    assert!(queues.push(of(0, BE), msdu(1, BE)).is_ok());
    assert!(queues.push(of(1, BE), msdu(2, BE)).is_ok());
    assert!(queues.push(of(1, BE), msdu(3, BE)).is_ok());
    queues.charge(of(0, BE), estimated(1_000_000));
    queues.charge(of(1, BE), estimated(1_000));
    while queues.pop_peer(peer(0)).is_some() {}
    queues.reset_peer(peer(0));
    assert_eq!(queues.peer_served, [0, 1_000], "the peer's account is zero");
    // The next association: level with peer 1's 1 000, then peer 1 pays
    // 500 more, so peer 0 goes first.
    assert!(queues.push(of(0, BE), msdu(4, BE)).is_ok());
    queues.charge(of(1, BE), estimated(500));
    assert_eq!(queues.select(None), Some(of(0, BE)));
}
