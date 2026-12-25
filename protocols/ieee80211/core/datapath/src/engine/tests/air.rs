//! The air of a category is shared by those that ask for it: who was empty, asleep or
//! somewhere else owes nothing for it and is owed nothing, and a client whose frames miss
//! holds nobody.

use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::TxEstimate;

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
fn ends<'id, const CLIENTS: usize, const PEERS: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, 8>,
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
fn offer<'id, const CLIENTS: usize, const PEERS: usize>(
    engine: &mut ApEngine<'_, 'id, CLIENTS, PEERS, 8>,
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
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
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
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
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
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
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
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        super::lists::transmissions(&mut around, 3);
        offer(engine, &mut around, CLIENT_A, UP0, 1..3);
        offer(engine, &mut around, CLIENT_B, UP0, 100..101);
        assert_eq!(laid(&around), [1, 2], "one publication is laid ahead, A's");
        ends(engine, &mut around, Air::NoAck);
        assert_eq!(went(&around), [1, 100]);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around), [1, 100, 1], "its own order stands");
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
        let mut slot = MaybeUninit::<RoomOf<ApEngine<'_, '_, CLIENTS, PEERS, LENT>>>::uninit();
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
