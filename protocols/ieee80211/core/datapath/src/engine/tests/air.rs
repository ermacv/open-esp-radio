//! The air of a category is shared by those that ask for it: who was empty, asleep or
//! somewhere else owes nothing for it and is owed nothing, and a client whose frames miss
//! holds nobody.

use super::*;
use crate::cost::transmission_air;
use oer_protocols_ieee80211_contracts_lower_mac::{TxEstimate, TxResponse};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::phy::HtGuardInterval;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP6: WmmUserPriority = WmmUserPriority::UP6;

/// What a client had before: some hundreds of the singles that go here.
const MUCH: TxEstimate = TxEstimate::Estimated(Duration::from_millis(50));

/// The linked client of `$engine` at `$peer`.
macro_rules! linked {
    ($engine:expr, $peer:expr) => {
        match ap_flowing(&mut *$engine).client(Client::new($peer).unwrap()) {
            PeerPlace::Linked(linked) => linked,
            PeerPlace::Free(_) => panic!("the client is linked"),
        }
    };
}

/// Best effort's chain ends as `air` says, and what goes after it is held on the air.
fn ends<'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, LENT>,
    around: &mut Around<'id, AccessPointModel<CLIENTS>>,
    air: Air,
) where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    around.port.set_air(BEST_EFFORT, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Hold);
}

/// The network offers `client` the MSDUs `ids` of `priority`.
fn offer<'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, LENT>,
    around: &mut Around<'id, AccessPointModel<CLIENTS>>,
    client: [u8; 6],
    priority: WmmUserPriority,
    ids: core::ops::Range<u32>,
) where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    for id in ids {
        around.net.offer(id, priority, client);
    }
    let _ = engine.offered(&mut around.turn());
}

/// The MSDU at the head of each publication, by name.
fn went<const CLIENTS: usize, const PEERS: usize>(
    around: &Around<'_, AccessPointModel<CLIENTS>>,
) -> Vec<u32>
where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    let published = around.port.published().iter();
    published
        .filter_map(|went| named(&went.frames[0]))
        .collect()
}

/// A had the air alone and is empty for a moment, and B begins in it. A comes back and has
/// every other chain: what it took while nobody asked is owed to nobody.
#[test]
fn a_client_that_was_empty_for_a_moment_shares_the_air_with_who_came_in_it() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        offer(engine, &mut around, CLIENT_A, UP0, 1..2);
        engine
            .queues
            .charge(QueueId::new(Peer::new(0).unwrap(), UP0), MUCH);
        ends(engine, &mut around, Air::Ack);
        offer(engine, &mut around, CLIENT_B, UP0, 100..140);
        offer(engine, &mut around, CLIENT_A, UP0, 2..42);
        for _ in 0..20 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = &went(&around)[1..];
        let of_a = went.iter().filter(|id| **id < 100).count();
        assert!((9..=11).contains(&of_a), "of {}: {went:?}", went.len());
    });
}

/// B sleeps with data waiting while A goes on. Woken, it has every other chain, not all the
/// air that A had meanwhile.
#[test]
fn a_client_that_slept_is_owed_nothing_for_it() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let _ = linked!(engine, 1).hold(&mut around.turn());
        offer(engine, &mut around, CLIENT_B, UP0, 100..140);
        offer(engine, &mut around, CLIENT_A, UP0, 1..41);
        engine
            .queues
            .charge(QueueId::new(Peer::new(0).unwrap(), UP0), MUCH);
        ends(engine, &mut around, Air::Ack);
        let before = around.port.published().len();
        let _ = linked!(engine, 1).release(&mut around.turn());
        for _ in 0..20 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = &went(&around)[before..];
        let of_a = went.iter().filter(|id| **id < 100).count();
        assert!((9..=12).contains(&of_a), "of {}: {went:?}", went.len());
    });
}

/// A client leaves with some chains of debt. Who takes its place begins with what is left of
/// it, once: after that it has every other chain.
#[test]
fn a_new_client_in_a_left_ones_place_pays_what_is_left_of_its_debt_once() {
    const DEBT: usize = 6;
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        offer(engine, &mut around, CLIENT_B, UP0, 100..160);
        offer(engine, &mut around, CLIENT_A, UP0, 1..41);
        for _ in 0..4 {
            ends(engine, &mut around, Air::Ack);
        }
        // An attempt of unknown cost is charged the dearest, and all are alike here.
        for _ in 0..DEBT {
            let of_a = QueueId::new(Peer::new(0).unwrap(), UP0);
            engine.queues.charge(of_a, TxEstimate::Unknown);
        }
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        let newcomer = [2, 0, 0, 0, 0, 0x77];
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the place is free");
            };
            let link = client_link(newcomer);
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        let before = around.port.published().len();
        offer(engine, &mut around, newcomer, UP0, 200..240);
        for _ in 0..30 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = &went(&around)[before..];
        let first = went.iter().position(|id| *id >= 200).unwrap();
        assert!((DEBT - 2..=DEBT + 2).contains(&first), "{first}: {went:?}");
        let after = &went[first..];
        let of_it = after.iter().filter(|id| **id >= 200).count();
        assert!(of_it.abs_diff(after.len() / 2) <= 1, "{went:?}");
    });
}

/// A frame that misses waits for its next attempt, with another of its client beside it. A
/// client that had less air is lent a buffer past them, and goes next.
#[test]
fn a_client_whose_frames_miss_holds_nobody() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        super::lists::transmissions(engine, 3);
        offer(engine, &mut around, CLIENT_A, UP0, 1..3);
        offer(engine, &mut around, CLIENT_B, UP0, 100..101);
        assert_eq!(laid(&around), [1, 2], "one publication is laid ahead, A's");
        ends(engine, &mut around, Air::NoAck);
        assert_eq!(went(&around), [1, 100]);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around), [1, 100, 1], "its own order stands");
    });
}

/// Two clients have a buffer each and had the same air, so each bars the other and everybody behind: nobody is lent one
/// more, and of five that ask two are asked.
#[test]
fn two_that_hold_something_at_equal_air_bar_each_other_and_all_behind() {
    const CLIENTS: usize = 5;
    const PEERS: usize = CLIENTS + 1;
    const LENT: usize = 8;
    let client = |index: u8| [2, 0, 0, 0, 0, 0x40 + index];
    let passed_over = || super::grants::PASSED_OVER.with(core::cell::Cell::get);
    running::<AccessPointModel<CLIENTS>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, CLIENTS, PEERS, LENT>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 64);
        for index in 0..CLIENTS as u8 {
            let mut data = ap_flowing(&mut *engine);
            let mut place = data.client(Client::new(index).unwrap());
            if let PeerPlace::Linked(linked) = place {
                let _ = linked.unlink(&mut around.turn());
                place = data.client(Client::new(index).unwrap());
            }
            let PeerPlace::Free(free) = place else {
                panic!("the peer is free");
            };
            let link = client_link(client(index));
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        around.net.pace = Pace::Later;
        // The second is lent its buffer while the first one's link is held, and so bars nobody.
        offer(engine, &mut around, client(0), UP0, 1..2);
        let _ = linked!(engine, 0).hold(&mut around.turn());
        offer(engine, &mut around, client(1), UP0, 11..12);
        let _ = linked!(engine, 0).release(&mut around.turn());
        let out = |around: &Around<'_, AccessPointModel<CLIENTS>>| around.port.rooms_out().get();
        assert_eq!(out(&around), 2, "one each");
        let air = |peer| {
            engine
                .queues
                .air(QueueId::new(Peer::new(peer).unwrap(), UP0))
        };
        assert_eq!(air(0), air(1));

        let before = passed_over();
        for index in 0..CLIENTS as u8 {
            around.net.offer(50 + u32::from(index), UP0, client(index));
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(out(&around), 2, "nobody is lent another");
        assert_eq!(passed_over() - before, 3, "those behind the two");

        // The first one's frame goes, and nothing of it is left in the port. The second's buffer fills its next
        // publication, and bars the others alone.
        around.net.answer_oldest();
        let _ = engine.offered(&mut around.turn());
        assert_eq!(went(&around), [1]);
        assert_eq!(out(&around), 1, "the second's");
    });
}

/// Several clients' aggregates of best effort miss, and their frames stay in the port. What
/// is lent past them leaves as many buffers as are lent at once: voice asks, and has a whole
/// loan of them, which goes at once.
#[test]
fn frames_that_miss_leave_a_higher_category_a_whole_loan() {
    const CLIENTS: usize = 5;
    const PEERS: usize = CLIENTS + 1;
    const VOICE: u8 = 4;
    const LENT: usize = 8;
    let client = |index: u8| [2, 0, 0, 0, 0, 0x40 + index];
    running::<AccessPointModel<CLIENTS>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, CLIENTS, PEERS, LENT>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 64);
        for index in 0..CLIENTS as u8 {
            let mut data = ap_flowing(&mut *engine);
            let mut place = data.client(Client::new(index).unwrap());
            if let PeerPlace::Linked(linked) = place {
                let _ = linked.unlink(&mut around.turn());
                place = data.client(Client::new(index).unwrap());
            }
            let PeerPlace::Free(free) = place else {
                panic!("the peer is free");
            };
            let link = client_link(client(index));
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
            let tid = if index == VOICE { UP6 } else { UP0 };
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = data.client(Client::new(index).unwrap()) else {
                panic!("the client is linked");
            };
            let NamePlace::Unnamed(unnamed) = linked.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(tid, &mut around.turn()).unwrap();
            let NamePlace::Named(named) = linked.naming() else {
                panic!("nothing of the TID is laid: its number is told at once");
            };
            let _ = named.tx_agreement(granted(8), &mut around.turn());
        }
        for index in 0..VOICE {
            let first = 1 + 32 * u32::from(index);
            offer(engine, &mut around, client(index), UP0, first..first + 32);
            ends(engine, &mut around, Air::NoAck);
        }
        let chains = around.port.published().iter();
        let senders: std::collections::BTreeSet<_> = chains
            .filter_map(|went| named(&went.frames[0]))
            .map(|id| (id - 1) / 32)
            .collect();
        assert!(
            senders.len() > 1,
            "past the first one's frames: {senders:?}"
        );
        assert_eq!(
            laid(&around).len(),
            DATA_BUFFERS_OF_AP - LENT,
            "and no further"
        );

        let lost = around.seen.0.len();
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        offer(engine, &mut around, client(VOICE), UP6, 200..232);
        let last = around.port.published().last().unwrap();
        assert_eq!(named(&last.frames[0]), Some(200));
        assert_eq!(last.frames.len(), LENT, "a whole loan of voice");
        assert_eq!(around.seen.0.len(), lost, "and nobody lost a frame for it");
    });
}

/// The air that each of two clients took, of work without end: the first at HT MCS 7, the second at
/// MCS 0, a section granting `section` buffers at the most. With it the most frames of the slow one
/// that lay in the port at once.
fn two_paces(section: u8) -> ([u64; 2], usize) {
    const LENT: usize = 24;
    /// The octets of an MSDU, of which the longest PPDU holds four at MCS 0.
    const OCTETS: usize = 1_000;
    const CHAINS: usize = 200;
    let at = |mcs| {
        let mcs = HtMcs::new(mcs).unwrap();
        PhyRate::Ht(HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal).unwrap())
    };
    let rates = [at(7), at(0)];
    let clients = [CLIENT_A, CLIENT_B];
    let whose = |frame: &[u8]| clients.iter().position(|of| frame[4..10] == *of).unwrap();
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, LENT>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, section);
        around.net.payload = OCTETS;
        engine.each(&mut |peer, control| {
            control.aggregate = rates[usize::from(peer)];
            control.plan = once(rates[usize::from(peer)]);
        });
        for index in 0..2 {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = data.client(Client::new(index).unwrap()) else {
                panic!("the client is linked");
            };
            let NamePlace::Unnamed(unnamed) = linked.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
            let NamePlace::Named(named) = linked.naming() else {
                panic!("nothing of the TID is laid: its number is told at once");
            };
            let _ = named.tx_agreement(granted(16), &mut around.turn());
        }
        for client in clients {
            offer(engine, &mut around, client, UP0, 0..64);
        }
        let mut slow = 0;
        // The first chains begin before either's bound is known.
        for chain in 0..CHAINS {
            ends(engine, &mut around, Air::Ack);
            while engine.round(&mut around.turn()) == Rest::Round {}
            let went = around.port.published().last().unwrap();
            let (of, frames) = (whose(&went.frames[0]), went.frames.len() as u32);
            offer(engine, &mut around, clients[of], UP0, 0..frames);
            let lie = around.port.mpdus(BEST_EFFORT);
            if chain > 8 {
                slow = slow.max(lie.iter().filter(|frame| whose(frame) == 1).count());
            }
        }
        let mut air = [0; 2];
        for went in around.port.published() {
            let of = whose(&went.frames[0]);
            let octets: usize = went.frames.iter().map(|frame| frame.len() + 8).sum();
            let took = transmission_air(
                rates[of],
                PsduOctets::new(octets as u32),
                TxResponse::BlockAck,
            );
            air[of] += took.unwrap().as_micros();
        }
        (air, slow)
    })
}

/// The shares of the air do not hang on how many buffers a section lends: two clients with work
/// without end have the same air, a slow one and a fast one, to a chain. The slow one gathers no more
/// than its chain on the air and one that goes behind it.
#[test]
fn long_loans_leave_the_shares_of_the_air_as_they_were() {
    /// The longest PPDU and its answer.
    const A_CHAIN: u64 = 5_600;
    let runs = [2, 24].map(two_paces);
    for ([fast, slow], of_the_slow) in runs {
        assert!(fast.abs_diff(slow) <= A_CHAIN, "{fast} and {slow} us");
        assert!(of_the_slow <= 2 * 4, "{of_the_slow} frames lay");
    }
    let share = |[fast, slow]: [u64; 2]| slow * 1_000 / (fast + slow);
    assert!(
        share(runs[0].0).abs_diff(share(runs[1].0)) <= 10,
        "{runs:?}"
    );
}
