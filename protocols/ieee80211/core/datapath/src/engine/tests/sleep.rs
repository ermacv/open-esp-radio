//! A client that sleeps: nothing goes to it from the frame that says so on, one MSDU goes a
//! PS-Poll, and all of it as it listens again (IEEE Std 802.11-2024, 11.2.3.6). What the ring
//! hears is the test's one way to say how the client is.

use super::receive::{meta, ps_poll, uplink};
use super::*;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP6: WmmUserPriority = WmmUserPriority::UP6;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
/// A Null of a client, and the Power Management bit.
const NULL: u16 = 0x0148;
const PM: u16 = 0x1000;

pub(super) type Two<'r, 'id> = ApEngine<'r, 'id, 2, 3, 8>;
pub(super) type Beside<'id> = Around<'id, AccessPointModel<2>>;

/// The linked client of `$engine` at `$peer`.
macro_rules! linked {
    ($engine:expr, $peer:expr) => {
        match ap_flowing(&mut *$engine).client(Client::new($peer).unwrap()) {
            PeerPlace::Linked(linked) => linked,
            PeerPlace::Free(_) => panic!("the client is linked"),
        }
    };
}

fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Two<'_, '_>>>::uninit();
        let (engine, around) = access_point(run, &mut slot, 8);
        super::lists::transmissions(engine, 8);
        act(engine, around);
    });
}

/// `client` says in a Null that it is `power`: the section that hears it, and no other.
pub(super) fn says<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    client: [u8; 6],
    power: StaPowerManagement,
) -> Rest {
    let bit = match power {
        StaPowerManagement::Active => 0,
        StaPowerManagement::PowerSave => PM,
    };
    around.port.land(&uplink(NULL | bit, client), meta());
    engine.received(&mut around.turn())
}

fn sleeps<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, client: [u8; 6]) {
    let _ = says(engine, around, client, StaPowerManagement::PowerSave);
}

/// Client A polls by its identifier.
pub(super) fn polls<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    let poll = ps_poll(1, ACCESS_POINT_ADDRESS, CLIENT_A);
    around.port.land(&poll, meta());
    let mut rest = engine.received(&mut around.turn());
    while rest == Rest::Round {
        rest = engine.round(&mut around.turn());
    }
}

/// How `client` is.
pub(super) fn power(engine: &Two<'_, '_>, client: u8) -> StaPowerManagement {
    match engine.parts.0.sleep(Client::new(client).unwrap()) {
        Sleep::Awake => StaPowerManagement::Active,
        Sleep::Asleep { .. } => StaPowerManagement::PowerSave,
    }
}

fn offer<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (client, tid): ([u8; 6], WmmUserPriority),
    ids: core::ops::Range<u32>,
) {
    for id in ids {
        around.net.offer(id, tid, client);
    }
    let _ = engine.offered(&mut around.turn());
}

/// The chain of `category` ends so; what goes next is held on the air.
pub(super) fn ends<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    category: WmmAccessCategory,
    air: Air,
) {
    around.port.set_air(category, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(category, Air::Hold);
}

/// Each publication: its MSDUs, whether it says that more waits, and whether it goes again.
pub(super) fn sent(around: &Beside<'_>) -> Vec<(Vec<u32>, bool, bool)> {
    let published = around.port.published().iter();
    published
        .map(|went| {
            let ids = went.frames.iter().filter_map(|frame| named(frame));
            let control = went.frames[0][1];
            (ids.collect(), control & 0x20 != 0, control & 0x08 != 0)
        })
        .collect()
}

fn went(around: &Beside<'_>) -> Vec<u32> {
    sent(around).into_iter().flat_map(|(ids, ..)| ids).collect()
}

/// Client A's UP0 has a transmit agreement of `size`.
fn agree<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, size: u16) {
    let mut data = ap_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.client(Client::new(0).unwrap()) else {
        panic!("the client is linked");
    };
    let NamePlace::Unnamed(unnamed) = linked.naming() else {
        panic!("no TID is named");
    };
    let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
    let NamePlace::Named(named) = linked.naming() else {
        panic!("nothing of the TID is laid");
    };
    let _ = named.tx_agreement(granted(size), &mut around.turn());
}

/// Between the frame that says that a client sleeps and any other section nothing is asked of
/// its controller, and no section sends to it: neither what was laid, nor what comes, nor a
/// chain that missed. The other client goes on.
#[test]
fn a_client_that_falls_asleep_between_two_sections_is_sent_nothing() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..4);
        offer(engine, &mut around, (CLIENT_A, UP6), 4..5);
        offer(engine, &mut around, (CLIENT_B, UP0), 11..13);
        assert_eq!(went(&around), [1, 4]);
        sleeps(engine, &mut around, CLIENT_A);
        assert_eq!(power(engine, 0), StaPowerManagement::PowerSave);
        assert_eq!(power(engine, 1), StaPowerManagement::Active);
        // The next section is a chain's end, a miss; then what the network offers; then a round.
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        ends(engine, &mut around, VOICE, Air::Ack);
        offer(engine, &mut around, (CLIENT_A, UP6), 5..6);
        let _ = engine.round(&mut around.turn());
        for _ in 0..4 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(went(&around), [1, 4, 11, 12]);
        let buffered = buffered(engine, &around.port, Peer::new(0).unwrap());
        assert_eq!(buffered, BufferedTraffic::Buffered);
    });
}

/// Awake again it is sent all that waited, without a word of its controller. What missed as the client fell asleep goes first.
#[test]
fn a_client_that_wakes_is_sent_all_that_waited() {
    on_clients(|engine, mut around| {
        offer(engine, &mut around, (CLIENT_A, UP0), 1..4);
        sleeps(engine, &mut around, CLIENT_A);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(went(&around), [1]);
        let rest = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        assert_eq!(rest, Rest::Round, "the round that sends it is owed");
        let _ = engine.round(&mut around.turn());
        for _ in 0..3 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(went(&around), [1, 1, 2, 3]);
        assert!(sent(&around).iter().all(|(_, more, _)| !more));
    });
}

/// A poll is one MSDU, one MPDU under an agreement of many too, of the highest category that
/// has one; it says whether more waits, wherever that is.
#[test]
fn a_poll_brings_one_msdu_of_the_highest_category() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        agree(engine, &mut around, 8);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..4);
        offer(engine, &mut around, (CLIENT_A, UP6), 4..5);
        assert!(went(&around).is_empty());
        polls(engine, &mut around);
        ends(engine, &mut around, VOICE, Air::Ack);
        for _ in 0..3 {
            // Nothing more goes until it asks.
            let _ = engine.round(&mut around.turn());
            polls(engine, &mut around);
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        let one = |id, more| (std::vec![id], more, false);
        let all = [one(4, true), one(1, true), one(2, true), one(3, false)];
        assert_eq!(sent(&around), all);
        // The next finds nothing and is told so, and what comes later waits for another.
        polls(engine, &mut around);
        offer(engine, &mut around, (CLIENT_A, UP0), 5..6);
        ends(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(sent(&around)[4..], [(std::vec![], false, false)]);
        polls(engine, &mut around);
        assert_eq!(sent(&around).last(), Some(&one(5, false)));
        assert!(around.seen.0.is_empty(), "nothing is lost");
    });
}

/// The polls of a client that has an MSDU in each category bring them by the categories' precedence.
#[test]
fn polls_go_through_the_categories_by_their_precedence() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        for (id, tid) in [1, 0, 5, 6].into_iter().enumerate() {
            let tid = WmmUserPriority::ALL[tid];
            let id = u32::try_from(id).unwrap();
            offer(engine, &mut around, (CLIENT_A, tid), id..id + 1);
        }
        for category in [
            VOICE,
            WmmAccessCategory::Video,
            BEST_EFFORT,
            WmmAccessCategory::Background,
        ] {
            polls(engine, &mut around);
            ends(engine, &mut around, category, Air::Ack);
        }
        assert_eq!(went(&around), [3, 2, 1, 0]);
    });
}

/// Until the MSDU is delivered another poll asks for nothing. A miss of it goes again by
/// itself, and says anew whether more waits.
#[test]
fn a_poll_asks_for_nothing_while_its_msdu_is_on_its_way() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        polls(engine, &mut around);
        polls(engine, &mut around);
        offer(engine, &mut around, (CLIENT_A, UP0), 2..3);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        let _ = engine.round(&mut around.turn());
        let expected = [(std::vec![1], false, false), (std::vec![1], true, true)];
        assert_eq!(sent(&around), expected);
        polls(engine, &mut around);
        assert_eq!(went(&around), [1, 1, 2]);
    });
}

/// The MSDU a poll brought is given up at the end of its plan: the poll is over, and the next
/// one brings the next.
#[test]
fn a_poll_ends_with_its_msdu_given_up() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 2);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
        assert_eq!(went(&around), [1, 1]);
        polls(engine, &mut around);
        assert_eq!(went(&around), [1, 1, 2]);
    });
}

/// The plan grew shorter than the transmissions of the MSDU that answered a poll: it is given
/// up at its publication, and no other goes in its place unasked.
#[test]
fn a_poll_whose_msdu_is_given_up_unsent_brings_no_other() {
    on_clients(|engine, mut around| {
        offer(engine, &mut around, (CLIENT_B, UP0), 11..15);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [11, 12], "it was ready before the poll");
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [11, 12, 1]);
        // Kept, it waits behind a chain of the other client.
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(went(&around), [11, 12, 1, 13]);
        super::lists::transmissions(engine, 1);
        for _ in 0..3 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(went(&around), [11, 12, 1, 13, 14]);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
    });
}

/// The MSDU that was to answer a poll outlived its lifetime before it went: the next of the client's,
/// of a lower category, answers it in the same section.
#[test]
fn a_poll_whose_msdu_expired_brings_the_next_at_once() {
    on_clients(|engine, mut around| {
        for (client, first) in [(CLIENT_B, 11), (CLIENT_A, 1)] {
            offer(engine, &mut around, (client, UP0), first..first + 1);
            offer(
                engine,
                &mut around,
                (client, WmmUserPriority::UP1),
                first + 1..first + 2,
            );
        }
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        assert_eq!(went(&around), [11, 12], "both categories are busy");
        around.pass(AP_LIFETIME.as_micros());
        for category in [BEST_EFFORT, WmmAccessCategory::Background] {
            around.port.set_air(category, Air::Ack);
        }
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::Expired)]);
        assert_eq!(went(&around), [11, 12, 2]);
    });
}

/// A poll found nothing yet as its section began: what the network raises there answers it.
#[test]
fn what_is_raised_in_its_section_answers_a_poll() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        around.net.offer(1, UP0, CLIENT_A);
        around
            .port
            .land(&ps_poll(1, ACCESS_POINT_ADDRESS, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        assert!(went(&around).is_empty(), "nothing was raised yet");
        let _ = engine.round(&mut around.turn());
        assert_eq!(went(&around), [1]);
    });
}

/// The network leaves the buffer that a poll was to be answered with unused: the next category answers
/// it in that section.
#[test]
fn a_buffer_that_comes_back_unused_leaves_the_poll_to_the_next_category() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        around.net.pace = Pace::Later;
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        offer(engine, &mut around, (CLIENT_A, UP6), 2..3);
        polls(engine, &mut around);
        around.net.waiting.retain(|(id, _)| *id != 2);
        around.net.answer_oldest();
        around.net.pace = Pace::AtOnce;
        let _ = engine.offered(&mut around.turn());
        assert_eq!(went(&around), [1]);
    });
}

/// The bit that more waits is of a client that sleeps: awake, it is sent the MSDU that missed
/// with that bit clear.
#[test]
fn a_client_that_wakes_reads_no_more_data() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
        polls(engine, &mut around);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        let expected = [(std::vec![1], true, false), (std::vec![1], false, true)];
        assert_eq!(sent(&around), expected);
    });
}

/// A poll asks for nothing of a client that listens, nor of one whose link is held.
#[test]
fn a_poll_of_a_client_that_listens_or_is_held_asks_for_nothing() {
    on_clients(|engine, mut around| {
        offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
        polls(engine, &mut around);
        assert_eq!(went(&around), [1], "the queue has one chain");
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [1, 2]);
        sleeps(engine, &mut around, CLIENT_A);
        let _ = linked!(engine, 0).hold(&mut around.turn());
        offer(engine, &mut around, (CLIENT_A, UP0), 3..4);
        polls(engine, &mut around);
        let _ = linked!(engine, 0).release(&mut around.turn());
        assert_eq!(went(&around), [1, 2], "it sleeps, and that poll is over");
        polls(engine, &mut around);
        assert_eq!(went(&around), [1, 2, 3]);
    });
}

/// How long a frame waited for its client is not of its lifetime, which counts from the poll
/// or the waking. From there it runs out as any other's.
#[test]
fn a_sleepers_frame_lives_from_the_moment_it_may_go() {
    for polled in [true, false] {
        on_clients(|engine, mut around| {
            offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
            assert_eq!(laid(&around), [1, 2], "the second is laid behind the first");
            ends(engine, &mut around, BEST_EFFORT, Air::Hold);
            sleeps(engine, &mut around, CLIENT_A);
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
            around.pass(10 * AP_LIFETIME.as_micros());
            if polled {
                polls(engine, &mut around);
            } else {
                let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
                let _ = engine.round(&mut around.turn());
            }
            assert_eq!(went(&around), [1, 2]);
            let given = around.port.published()[1].lifetime;
            // 200 ms are 196 TU.
            assert_eq!(given.time_units().get(), 196);
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
            assert_eq!(went(&around), [1, 2, 2]);
            around.pass(AP_LIFETIME.as_micros());
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
            assert_eq!(around.seen.0, [Event::Lost(DataLoss::Expired)]);
        });
    }
}

/// What a client that sleeps sends is received: it need not listen to speak.
#[test]
fn a_client_that_sleeps_is_heard() {
    on_clients(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        around.port.land(&uplink(0x0108 | PM, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received.len(), 1);
        assert_eq!(super::receive::refusals_ap(&mut *engine).link_held, 0);
    });
}

/// A client falls asleep under a chain, which misses. That says nothing of its rate: nothing is
/// learned of it. Nor is it an attempt of its frames: a plan of two has both left as the client
/// wakes. The number may have been seen, so the frame goes again as a retry, and the
/// category's window widens as after any miss.
#[test]
fn a_miss_as_a_client_falls_asleep_is_no_lesson_and_no_attempt() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 2);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        sleeps(engine, &mut around, CLIENT_A);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(lessons(engine), 0);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.port.published()[1].backoff.get(), 31);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(lessons(engine), 0, "it stays");
        assert!(around.seen.0.is_empty(), "one of two");
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        let mut taught = Vec::new();
        engine.each(&mut |_, rates| taught.append(&mut rates.alone));
        let given_up = MpduOutcome::Unacknowledged;
        assert_eq!(taught, [(2, given_up)], "those that it listened to");
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
        let again = |retry| (std::vec![1], false, retry);
        assert_eq!(sent(&around), [again(false), again(true), again(true)]);
    });
}

/// The same of an aggregate that no BlockAck answered. One that was answered is a lesson, and
/// an attempt of what it missed, though the client says that it sleeps meanwhile: it listened.
#[test]
fn an_aggregate_a_sleeper_answered_counts_and_one_it_missed_does_not() {
    for (air, learned) in [(Air::NoAck, 0), (Air::Ack, 1)] {
        on_clients(|engine, mut around| {
            agree(engine, &mut around, 8);
            offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
            offer(engine, &mut around, (CLIENT_A, UP0), 1..4);
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
            assert_eq!(went(&around), [11, 1, 2, 3]);
            let before = lessons(engine);
            first_only(&mut around);
            sleeps(engine, &mut around, CLIENT_A);
            ends(engine, &mut around, BEST_EFFORT, air);
            assert_eq!(lessons(engine) - before, learned);
        });
    }
}

/// The answer to a poll went to a client that listens for it: a miss of it is a lesson.
#[test]
fn a_miss_of_a_polls_msdu_counts() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(lessons(engine), 1);
    });
}

/// A miss that is excused is no attempt of an aggregate's frames either: under a retry of three
/// the frames go three times more once the client listens, and are given up then. It is told as
/// any aggregate's end; the lesson alone is withheld.
#[test]
fn an_excused_miss_of_an_aggregate_is_told_and_is_no_attempt() {
    on_clients(|engine, mut around| {
        agree(engine, &mut around, 8);
        offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..3);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [11, 1, 2]);
        let settled = |around: &Beside<'_>| {
            let events = around.seen.0.iter();
            events
                .filter(|event| matches!(event, Event::Settled(_)))
                .count()
        };
        sleeps(engine, &mut around, CLIENT_A);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(settled(&around), 1);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.round(&mut around.turn());
        let retry_limit = Event::Lost(DataLoss::RetryLimit);
        for attempt in 1..=3 {
            assert!(!around.seen.0.contains(&retry_limit), "attempt {attempt}");
            assert_eq!(went(&around).len(), 3 + 2 * attempt);
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        }
        let given_up = around.seen.0.iter().filter(|event| **event == retry_limit);
        assert_eq!(given_up.count(), 2);
        assert_eq!(settled(&around), 4);
    });
}

/// A chain from before the sleep misses while the client's poll is owed its answer: it is
/// excused, since the client polls and does not wait for that chain. The poll's own answer
/// goes after it.
#[test]
fn a_miss_from_before_the_sleep_is_excused_while_a_poll_is_owed() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 2);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        offer(engine, &mut around, (CLIENT_A, UP0), 2..3);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert_eq!(lessons(engine), 0);
        assert_eq!(went(&around), [1, 1], "it answers the poll");
        ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        assert!(around.seen.0.is_empty(), "one attempt of two");
        assert_eq!(went(&around), [1, 1, 1]);
    });
}

/// A chain from before the sleep is delivered while the poll is owed its answer. The client takes
/// it for the answer and dozes, so the poll is over: the next MSDU waits for the next.
#[test]
fn a_delivery_from_before_the_sleep_answers_the_poll() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        offer(engine, &mut around, (CLIENT_B, UP6), 11..12);
        sleeps(engine, &mut around, CLIENT_A);
        // Voice is owed, behind another client's chain.
        offer(engine, &mut around, (CLIENT_A, UP6), 2..3);
        polls(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        ends(engine, &mut around, VOICE, Air::Ack);
        let _ = engine.round(&mut around.turn());
        assert_eq!(went(&around), [1, 11], "nobody listens for it");
        let buffered = buffered(engine, &around.port, Peer::new(0).unwrap());
        assert_eq!(buffered, BufferedTraffic::Buffered);
        polls(engine, &mut around);
        assert_eq!(went(&around), [1, 11, 2]);
    });
}

/// A poll that finds nothing is answered by a Null that says so, and another asks for nothing
/// while it is on its way. It is of the client's QoS, goes to its address alone and in its plan.
#[test]
fn a_poll_that_finds_nothing_brings_a_null() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        polls(engine, &mut around);
        ends(engine, &mut around, VOICE, Air::NoAck);
        let nulls = |around: &Beside<'_>| -> Vec<_> {
            let published = around.port.published().iter();
            published
                .map(|went| (went.frames[0].clone(), sent_bits(&went.frames[0])))
                .collect()
        };
        let went = nulls(&around);
        assert_eq!(went.len(), 2, "it goes again behind a miss");
        let (null, _) = &went[0];
        assert_eq!((null[0], null[1] & 3, null.len()), (0xc8, 2, 26));
        assert_eq!(
            (&null[4..10], &null[10..16]),
            (&CLIENT_A[..], &ACCESS_POINT_ADDRESS[..])
        );
        assert_eq!([went[0].1, went[1].1], [(false, false), (false, true)]);
        ends(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(nulls(&around).len(), 2);
        // The poll is over, and the next asks anew.
        polls(engine, &mut around);
        assert_eq!(nulls(&around).len(), 3);
    });
}

/// What the access point writes itself, a Null to a client, and what it sends to the group go
/// behind a CTS to itself at a CCK rate where the network has stations without OFDM: they go at an
/// OFDM rate (IEEE Std 802.11-2024, 10.27.2).
#[test]
fn an_own_frame_and_a_groups_go_behind_the_protection_that_the_network_asks() {
    use oer_protocols_ieee80211_core_upper_mac::protection::BssProtection;
    use oer_protocols_ieee80211_wire::phy::DsssPreamble;
    use oer_protocols_ieee80211_wire::protection::ErpProtection;
    let ahead = Protection::CtsToSelf {
        rate: LegacyRate::Cck5M5(DsssPreamble::Long),
    };
    super::group::on_group(|engine, mut around| {
        engine.parts.0.plane.protects(
            BssProtection {
                erp: ErpProtection::new(
                    oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
                ),
                ..BssProtection::UNPROTECTED
            },
            &mut around.port,
        );
        super::group::offer(engine, &mut around, (super::group::MANY, UP6), 1..2);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        around.port.set_air(VOICE, Air::Hold);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        let went: Vec<_> = around
            .port
            .published()
            .iter()
            .map(|went| (went.rate, went.protection))
            .collect();
        let ofdm = PhyRate::Legacy(LegacyRate::Ofdm6M);
        assert_eq!(went, [(ofdm, ahead), (ofdm, ahead)]);
    });
}

/// More Data, and whether the frame goes again.
const fn sent_bits(frame: &[u8]) -> (bool, bool) {
    (frame[1] & 0x20 != 0, frame[1] & 0x08 != 0)
}

/// What came for the client before its Null went is said in it, and the next poll brings it.
#[test]
fn a_null_says_that_something_came_meanwhile() {
    on_clients(|engine, mut around| {
        // Voice is another client's for now.
        around.port.set_air(VOICE, Air::Hold);
        offer(engine, &mut around, (CLIENT_B, UP6), 11..12);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        ends(engine, &mut around, VOICE, Air::Ack);
        let null = around.port.published().last().unwrap().frames[0].clone();
        assert_eq!((null[0], sent_bits(&null)), (0xc8, (true, false)));
        assert_eq!(went(&around), [11]);
        ends(engine, &mut around, VOICE, Air::Ack);
        polls(engine, &mut around);
        assert_eq!(went(&around), [11, 1]);
    });
}

/// A client that wakes needs no Null: what waited goes, and the Null does not.
#[test]
fn a_client_that_wakes_gets_no_null() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        offer(engine, &mut around, (CLIENT_B, UP6), 11..12);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        ends(engine, &mut around, VOICE, Air::Ack);
        let kinds: Vec<_> = around
            .port
            .published()
            .iter()
            .map(|went| went.frames[0][0])
            .collect();
        assert_eq!(kinds, [0x88, 0x88]);
        assert_eq!(went(&around), [11, 1]);
    });
}

/// A Null that missed is of its poll alone: once the client woke and sleeps again, the next poll
/// brings what waits, and no beacon counted the Null as that.
#[test]
fn a_null_of_an_earlier_poll_answers_no_later_one() {
    on_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        // Best effort is another client's for now.
        offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
        sleeps(engine, &mut around, CLIENT_A);
        polls(engine, &mut around);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        sleeps(engine, &mut around, CLIENT_A);
        assert_eq!(
            buffered(engine, &around.port, Peer::new(0).unwrap()),
            BufferedTraffic::Clear
        );
        offer(engine, &mut around, (CLIENT_A, UP0), 1..2);
        polls(engine, &mut around);
        ends(engine, &mut around, VOICE, Air::NoAck);
        assert_eq!(around.port.published().len(), 2, "the Null goes no more");
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [11, 1]);
    });
}
