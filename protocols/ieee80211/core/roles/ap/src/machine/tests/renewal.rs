//! The group's key changes while the network serves (IEEE Std 802.11-2024, 12.7.7).

use super::*;
use FrameEnd::{Delivered, NotAcknowledged};
use oer_protocols_ieee80211_testing_model::engines::software;

/// The policy's time behind a leave, and the longest life of a key.
const BEHIND: u64 = 500_000;
const DAY: u64 = 86_400_000_000;

/// Its deauthentication.
const LEAVES: [u8; 2] = [3, 0];

/// What a message told a client of the group: the keys' identifiers, the first octet of the GTK and the last packet number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Told {
    gtk: u8,
    igtk: Option<u8>,
    key: u8,
    number: u64,
}

/// Of the message that the access point sent last, to `client`.
fn told(bench: &Bench<'_>, client: &Client) -> Told {
    let message = message(&bench.frame);
    let key = EapolKeyFrame::parse(&message).unwrap();
    let ptk = client.ptk();
    assert!(key.check_mic(&ptk, &mut software()).is_ok());
    let mut wrapped = key.key_data().to_vec();
    let plain = oer_portable_crypto_modes::rfc3394::unwrap(
        &mut software().aes,
        &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(ptk.kek().as_bytes()),
        &mut wrapped,
    )
    .unwrap();
    let kde = |kind: u8| {
        let mut places = plain.windows(4);
        places.position(|kde| kde == [0, 0x0f, 0xac, kind])
    };
    let gtk = kde(1).expect("each has the GTK") + 4;
    Told {
        gtk: plain[gtk] & 3,
        igtk: kde(9).map(|igtk| plain[igtk + 4]),
        key: plain[gtk + 2],
        number: key.key_receive_sequence().unwrap().value(),
    }
}

impl Client {
    /// Its answer to the Group Message 1 of `counter`, under its pairwise key.
    fn group_answer(&mut self, counter: u64) -> Vec<u8> {
        let plain = self.group_answer_in_the_open(counter);
        self.packet += 1;
        let number = CcmpPacketNumber::new(self.packet).unwrap();
        let mut frame = plain[..24].to_vec();
        frame[1] |= 0x40;
        frame.extend_from_slice(&CcmpHeader::new(number, CcmpKeyId::PAIRWISE).encode());
        frame.extend_from_slice(&plain[24..]);
        frame
    }

    fn group_answer_in_the_open(&self, counter: u64) -> Vec<u8> {
        let counter = oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter);
        self.eapol(RsnTxFrame::group_message2(self.akm, Eui48::new(AP), counter).unwrap())
    }
}

/// A network with `clients` of it joined, the first at place 0, each told of the first key.
fn with<'p, const N: usize>(
    place: &'p mut MaybeUninit<ApRoom<'p>>,
    client: fn(u8) -> Client,
) -> (Bench<'p>, [Client; N]) {
    let mut bench = Bench::serving(place, wpa2(), CLIENTS);
    let clients = core::array::from_fn(|at| {
        let mut client = client(u8::try_from(at + 1).unwrap());
        bench.admit(&mut client, at);
        client
    });
    (bench, clients)
}

/// The client `last` at place 0, as far as the end of its Message 1.
fn to_message2(bench: &mut Bench<'_>, last: u8) -> Client {
    let mut client = Client::new(last);
    bench.hear(&client.authentication());
    bench.end_of(0, Delivered);
    bench.hear(&client.association());
    bench.end_of(0, Delivered);
    client.learn(&bench.frame);
    bench.end_of(0, Delivered);
    client
}

/// The same with its Message 3 on the way.
fn to_message3(bench: &mut Bench<'_>, last: u8) -> Client {
    let client = to_message2(bench, last);
    assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
    client
}

impl Bench<'_> {
    /// Take the verified `frame`.
    fn hears(&mut self, frame: &[u8]) -> (ApReceived, String) {
        let received = self.take(frame, Integrity::DecryptedAndVerified);
        (received, self.steps())
    }

    /// `client` of `place` leaves by its own word.
    fn leaves(&mut self, client: &mut Client, place: usize) -> String {
        let frame = if client.protects() {
            client.protected(12, &LEAVES)
        } else {
            client.management(12, &LEAVES)
        };
        let did = self.hear(&frame);
        assert!(did.contains(&format!("{place}: left")), "{did}");
        did
    }

    fn at(&mut self, now: u64) -> String {
        self.now = now;
        self.steps()
    }
}

/// Each client is told of the next key and answers, and the group goes under it only then. Nobody's message goes in the open.
#[test]
fn the_group_goes_under_the_next_key_once_every_client_has_it() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut second, mut third]) = with::<3>(&mut slot, Client::new);
    bench.group_number = 77;
    bench.now = 1_000;
    bench.leaves(&mut gone, 0);
    assert_eq!(bench.at(1_000 + BEHIND - 1), "");
    assert_eq!(
        bench.at(1_000 + BEHIND),
        "1: protected g1 #3, 2: protected g1 #3"
    );
    let next = Told {
        gtk: 2,
        igtk: None,
        key: told(&bench, &third).key,
        number: 0,
    };
    assert_eq!(told(&bench, &third), next);
    assert_ne!(next.key, 1, "the run's first draw");
    bench.end_of(1, Delivered);
    bench.end_of(2, Delivered);
    assert_eq!(
        bench.hears(&second.group_answer(3)),
        (ApReceived::Taken, String::new())
    );
    assert_eq!(
        bench.hears(&third.group_answer(3)),
        (ApReceived::Taken, "the group goes under 2".to_string())
    );
}

/// A day behind the last change the keys change though nobody left, the IGTK with the GTK for who has one. A network without a
/// client changes them too, and tells nobody.
#[test]
fn a_day_s_key_is_replaced() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut client]) = with::<1>(&mut slot, Client::able);
    for (day, gtk, igtk) in [(1, 2, 5), (2, 1, 4), (3, 2, 5)] {
        bench.heard = day * DAY;
        bench.verified = day * DAY;
        let counter = 2 + day;
        assert_eq!(bench.at(day * DAY - 1), "");
        assert_eq!(
            bench.at(day * DAY),
            format!("0: protected g1 #{counter}"),
            "day {day}"
        );
        let named = told(&bench, &client);
        assert_eq!((named.gtk, named.igtk, named.number), (gtk, Some(igtk), 0));
        bench.end_of(0, Delivered);
        let answer = client.group_answer(counter);
        assert_eq!(
            bench.hears(&answer).1,
            format!("the group goes under {gtk}")
        );
    }
    bench.leaves(&mut client, 0);
    bench.end_of(0, Delivered);
    let left = bench.now;
    assert_eq!(bench.at(left + BEHIND), "the group goes under 1");
    assert_eq!(bench.at(left + BEHIND + DAY), "the group goes under 2");
}

/// Those that leave behind the first are of its change, and the first one's time does not move.
#[test]
fn clients_that_leave_together_cost_one_change() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut first, mut second, mut third]) = with::<3>(&mut slot, Client::new);
    bench.leaves(&mut first, 0);
    bench.now = BEHIND - 1;
    bench.leaves(&mut second, 1);
    assert_eq!(bench.at(BEHIND), "2: protected g1 #3");
    bench.end_of(2, Delivered);
    assert_eq!(
        bench.hears(&third.group_answer(3)).1,
        "the group goes under 2"
    );
    assert_eq!(bench.at(4 * BEHIND), "", "no other follows");
}

/// Who leaves during a change is behind another where it was told of the next key.
#[test]
fn who_leaves_during_a_change_with_the_next_key_costs_another() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut leaver, mut stays]) = with::<3>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    assert_eq!(bench.at(BEHIND), "1: protected g1 #3, 2: protected g1 #3");
    bench.end_of(1, Delivered);
    bench.end_of(2, Delivered);
    bench.hears(&leaver.group_answer(3));
    bench.leaves(&mut leaver, 1);
    assert_eq!(
        bench.hears(&stays.group_answer(3)).1,
        "the group goes under 2"
    );
    assert_eq!(bench.at(2 * BEHIND), "2: protected g1 #4");
    assert_eq!(told(&bench, &stays).gtk, 1);
}

/// One that was not costs none: its Message 3 named the last key.
#[test]
fn who_leaves_during_a_change_without_the_next_key_costs_none() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut stays]) = with::<2>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    bench.at(BEHIND);
    bench.end_of(1, Delivered);
    let mut guest = to_message3(&mut bench, 7);
    bench.end_of(0, Delivered);
    bench.leaves(&mut guest, 0);
    assert_eq!(
        bench.hears(&stays.group_answer(3)).1,
        "the group goes under 2"
    );
    assert_eq!(bench.at(4 * BEHIND), "");
}

/// Who does not answer is told as often as of a message of the four-way handshake, and leaves. The change waits for no longer.
#[test]
fn a_client_that_does_not_answer_leaves_and_the_key_changes() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut answers, _silent]) = with::<3>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    bench.at(BEHIND);
    bench.end_of(1, Delivered);
    bench.hears(&answers.group_answer(3));
    // Its frame ends unheard: the short window first, the others by the long one.
    bench.end_of(2, NotAcknowledged);
    let mut now = BEHIND + 100_000;
    for counter in 4..=6 {
        assert_eq!(bench.at(now - 1), "");
        assert_eq!(bench.at(now), format!("2: protected g1 #{counter}"));
        bench.end_of(2, NotAcknowledged);
        now += 1_000_000;
    }
    // What was told does not go with who leaves by then: it may have heard it, so another change follows.
    assert_eq!(
        bench.at(now),
        "the group goes under 2, 2: deauthentication 16, then its link's end"
    );
    assert_eq!(bench.end_of(2, Delivered), "2: left GroupKeyTimeout");
    assert_eq!(bench.at(now + BEHIND), "1: protected g1 #4");
}

/// A client says that it sleeps and is never heard again: each message waits for its whole time, which is an attempt that nobody
/// answered. It leaves behind them, and the key changes without it, and once more behind it. The other is told of each once,
/// and the group's key is the one that it has all the while.
#[test]
fn a_client_that_fell_silent_asleep_leaves_by_the_attempts() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut stays, _silent]) = with::<3>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    assert_eq!(bench.at(BEHIND), "1: protected g1 #3, 2: protected g1 #3");
    bench.end_of(1, Delivered);
    assert_eq!(bench.hears(&stays.group_answer(3)).1, "");
    // Its Listen Interval is ten beacons of 100 time units.
    let sleeps = Duration::from_micros(10 * 100 * 1024);
    let waits = POLICY.frame.get().saturating_add(sleeps);
    assert_eq!(bench.order.unwrap().until, at(BEHIND).saturating_add(waits));
    let over = FrameEnd::NotSent(Unsent::Over);
    let windows = [100_000, 1_000_000, 1_000_000, 1_000_000];
    let leaves = "the group goes under 2, 2: deauthentication 16, then its link's end";
    let then = [
        "2: protected g1 #4",
        "2: protected g1 #5",
        "2: protected g1 #6",
        leaves,
    ];
    for (window, then) in windows.into_iter().zip(then) {
        bench.now += waits.as_micros();
        assert_eq!(bench.end_of(2, over), "");
        assert_eq!(bench.at(bench.now + window), then);
    }
    let took = bench.now - BEHIND;
    assert_eq!(took, 4 * waits.as_micros() + 3_100_000);
    assert_eq!(bench.end_of(2, NotAcknowledged), "2: left GroupKeyTimeout");
    assert_eq!(bench.at(bench.now + BEHIND), "1: protected g1 #4");
    bench.end_of(1, Delivered);
    assert_eq!(
        bench.hears(&stays.group_answer(4)).1,
        "the group goes under 1"
    );
}

/// Two clients are told at once, and who joins meanwhile has a block.
#[test]
fn who_is_told_leaves_blocks_for_who_joins() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, _clients) = with::<CLIENTS>(&mut slot, Client::new);
    let every = bench.ap.poll_deadline().unwrap();
    assert!(every < at(DAY));
    bench.heard = DAY;
    bench.verified = DAY;
    assert_eq!(bench.at(DAY), "0: protected g1 #3, 1: protected g1 #3");
    assert_eq!(bench.end_of(1, NotAcknowledged), "2: protected g1 #3");
}

/// The answer to any transmission of the message counts. One in the open, of a counter that none had, or forged, does not.
#[test]
fn an_answer_to_an_earlier_repeat_counts_and_a_wrong_one_does_not() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut client]) = with::<2>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    bench.at(BEHIND);
    bench.end_of(1, NotAcknowledged);
    assert_eq!(bench.at(BEHIND + 100_000), "1: protected g1 #4");
    bench.end_of(1, NotAcknowledged);
    let dropped = |why| (ApReceived::Dropped(why), String::new());
    let stale = client.group_answer(2);
    assert_eq!(bench.hears(&stale), dropped(ApDrop::Handshake));
    let mut forged = client.group_answer(3);
    *forged.last_mut().unwrap() ^= 1;
    let open = client.group_answer_in_the_open(3);
    assert_eq!(
        bench.take(&open, Integrity::Unverified),
        dropped(ApDrop::State).0
    );
    assert_eq!(
        bench.hears(&client.group_answer(3)).1,
        "the group goes under 2"
    );
}

/// A client that joins during a change has the key in use by its Message 3, and the next one once its port is open: the change
/// waits for it too.
#[test]
fn a_client_that_joins_during_a_change_is_told_of_both_keys() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut stays]) = with::<2>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    bench.at(BEHIND);
    bench.end_of(1, Delivered);
    bench.group_number = 9;
    let mut joins = to_message3(&mut bench, 7);
    let named = told(&bench, &joins);
    assert_eq!((named.gtk, named.number), (1, 9));
    bench.end_of(0, Delivered);
    assert_eq!(
        bench.hear(&joins.message4()),
        "0: link carries, 0: joined, 0: protected g1 #3"
    );
    let named = told(&bench, &joins);
    assert_eq!((named.gtk, named.number), (2, 0));
    bench.end_of(0, Delivered);
    assert_eq!(bench.hears(&stays.group_answer(3)).1, "");
    assert_eq!(
        bench.hears(&joins.group_answer(3)).1,
        "the group goes under 2"
    );
}

/// While the engine changes the key a joining client waits: the number under which a key was used is not told with another.
/// Behind the change its Message 3 names the next key with that one's number.
#[test]
fn no_message3_goes_while_the_engine_changes_the_key() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, mut stays]) = with::<2>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    bench.at(BEHIND);
    bench.end_of(1, Delivered);
    bench.group_number = 9;
    let joins = to_message2(&mut bench, 7);
    // The engine is asked for the number, and the change waits for its answer and the message.
    bench.holds_words();
    assert_eq!(bench.hear(&joins.message2()), "0: asks");
    assert_eq!(bench.hears(&stays.group_answer(3)).1, "");
    assert_eq!(
        bench.words_end(),
        "0: m3 #2 behind its key, the group goes under 2"
    );
    // That message is lost, and its repeat comes due during the change.
    bench.end_of(0, NotAcknowledged);
    assert_eq!(bench.at(BEHIND + 100_000), "");
    bench.changed();
    bench.group_number = 1;
    assert_eq!(bench.steps(), "0: asks");
    assert_eq!(bench.words_end(), "0: m3 #3");
    let named = told(&bench, &joins);
    assert_eq!((named.gtk, named.number), (2, 1));
    // One of its messages named the last key, and which it took is not known: it is told once more.
    bench.end_of(0, Delivered);
    bench.lane = Lane::Runs;
    assert_eq!(
        bench.hear(&joins.message4()),
        "0: link carries, 0: joined, 0: protected g1 #4"
    );
    let named = told(&bench, &joins);
    assert_eq!((named.gtk, named.number), (2, 1));
}

/// A random source that refuses leaves the keys as they are, and is asked again.
#[test]
fn a_refused_draw_is_tried_again() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [mut gone, _stays]) = with::<2>(&mut slot, Client::new);
    bench.leaves(&mut gone, 0);
    let random = core::mem::replace(&mut bench.random, Random::Spent);
    assert_eq!(bench.at(BEHIND), "");
    assert_eq!(bench.ap.poll_deadline(), Some(at(2 * BEHIND)));
    bench.random = random;
    assert_eq!(bench.at(2 * BEHIND), "1: protected g1 #3");
}

/// A stop in each state of a change ends the run as ever, and the next one begins under the first identifier.
#[test]
fn a_stop_during_a_change_ends_it() {
    for state in 0..3 {
        let mut slot = MaybeUninit::uninit();
        let (mut bench, [mut gone, mut stays]) = with::<2>(&mut slot, Client::new);
        bench.leaves(&mut gone, 0);
        if state > 0 {
            bench.at(BEHIND);
            bench.end_of(1, Delivered);
        }
        if state > 1 {
            bench.holds_words();
            bench.hears(&stays.group_answer(3));
        }
        bench.ap.stop().unwrap();
        bench.steps();
        if let Some((ticket, room)) = bench.changes.take() {
            let end = BssEnd::GroupKeyed(ticket, Done::Stopped, room);
            bench.ap.bss_ended(end, at(bench.now));
        }
        bench.lane = Lane::Runs;
        for _ in 0..3 {
            bench.end_of(1, Delivered);
        }
        assert_eq!(bench.stopped(), "stopped", "state {state}");
        bench.start();
        let mut client = Client::new(1);
        bench.admit(&mut client, 0);
        assert_eq!(bench.steps(), "");
    }
}

/// A client that comes and goes without end does not fill the air: whatever it does, there is no more than one change in the
/// policy's time, of one message for each client that stays. Each of its associations knew a key that the network does not
/// have any more within that time and the members' answer.
#[test]
fn a_client_that_comes_and_goes_without_end_costs_one_change_in_the_policy_s_time() {
    const WHOLE: u64 = 10_000_000;
    // It is there for as long as it takes, and a little over the policy's time.
    for pause in [5_000, 20_000, BEHIND - 1, BEHIND + 20_000] {
        let mut slot = MaybeUninit::uninit();
        let (mut bench, [mut stays]) = with::<1>(&mut slot, Client::new);
        let mut told = Vec::new();
        let mut changes = Vec::new();
        let mut visits = 0;
        let mut counter = 2;
        bench.sent.clear();
        while bench.now < WHOLE {
            let mut did = Vec::new();
            let mut guest = Client::new(9);
            did.push(bench.hear(&guest.authentication()));
            bench.end_of(1, Delivered);
            bench.hear(&guest.association());
            bench.end_of(1, Delivered);
            guest.learn(&bench.frame);
            bench.end_of(1, Delivered);
            bench.hear(&guest.message2());
            bench.end_of(1, Delivered);
            did.push(bench.hear(&guest.message4()));
            did.push(bench.leaves(&mut guest, 1));
            bench.end_of(1, Delivered);
            visits += 1;
            bench.now += pause;
            bench.heard = bench.now;
            did.push(bench.steps());
            for did in did {
                if did.contains("0: protected g1") {
                    told.push(bench.now);
                    counter += 1;
                    bench.end_of(0, Delivered);
                    let answer = bench.hears(&stays.group_answer(counter)).1;
                    if answer.contains("the group goes under") {
                        changes.push(bench.now);
                    }
                }
            }
        }
        let most = usize::try_from(WHOLE / BEHIND).unwrap() + 1;
        assert!(visits >= 15, "{visits}");
        assert!(told.len() <= most, "{} in {visits} visits", told.len());
        assert!(
            changes.windows(2).all(|two| two[1] - two[0] >= BEHIND),
            "{changes:?}"
        );
        // And it does change, as often as that, however the visits lie.
        let widest = BEHIND + 2 * pause;
        assert!(
            changes.windows(2).all(|two| two[1] - two[0] <= widest),
            "{changes:?}"
        );
        assert!(changes.len() >= 6, "{}", changes.len());
    }
}

/// A client that the application removed may sleep: its farewell waits for it for its Listen Interval. The change of the key does
/// not wait for that, and nobody tells the next key to who leaves.
#[test]
fn the_key_changes_while_a_farewell_waits() {
    let mut slot = MaybeUninit::uninit();
    let (mut bench, [removed, mut stays]) = with::<2>(&mut slot, Client::new);
    bench.ap.remove(removed.individual()).unwrap();
    assert_eq!(bench.steps(), "0: deauthentication 2, then its link's end");
    // Ten beacons of 100 time units.
    let sleeps = Duration::from_micros(10 * 100 * 1024);
    let waits = POLICY.frame.get().saturating_add(sleeps);
    assert_eq!(bench.order.unwrap().until, at(0).saturating_add(waits));
    assert_eq!(bench.at(BEHIND), "1: protected g1 #3");
    bench.end_of(1, Delivered);
    assert_eq!(
        bench.hears(&stays.group_answer(3)).1,
        "the group goes under 2"
    );
    bench.now = waits.as_micros();
    let over = FrameEnd::NotSent(Unsent::Over);
    assert_eq!(bench.end_of(0, over), "0: left Removed");
    assert_eq!(bench.at(4 * BEHIND), "", "it was not told of the next key");
}

/// Of two farewells the second is not said where the first waited in vain.
#[test]
fn a_farewell_that_waited_in_vain_is_the_last() {
    for (end, then) in [
        (Delivered, "0: deauthentication 2, then its link's end"),
        (
            NotAcknowledged,
            "0: deauthentication 2, then its link's end",
        ),
        (
            FrameEnd::NotSent(Unsent::Over),
            "0: link ended, 0: left Inactivity",
        ),
    ] {
        let mut slot = MaybeUninit::uninit();
        let (mut bench, _clients) = with::<1>(&mut slot, Client::new);
        assert_eq!(
            bench.at(POLICY.inactivity.get().as_micros()),
            "0: disassociation 4, then more"
        );
        assert_eq!(bench.end_of(0, end), then);
    }
}

/// Two farewells wait at once at the most, and leave two blocks for who joins. At a stop nobody is waited for, and each goes as
/// there is a block.
#[test]
fn farewells_that_may_wait_leave_blocks_for_who_joins() {
    for by_a_stop in [false, true] {
        let mut slot = MaybeUninit::uninit();
        let (mut bench, clients) = with::<3>(&mut slot, Client::new);
        if by_a_stop {
            bench.ap.stop().unwrap();
            let all = "0: disassociation 8, then more, 1: disassociation 8, then more, \
                       2: disassociation 8, then more";
            assert_eq!(table::stops(&mut bench), all);
            continue;
        }
        for client in clients {
            bench.ap.remove(client.individual()).unwrap();
        }
        let gone = |at: usize| format!("{at}: deauthentication 2, then its link's end");
        assert_eq!(bench.steps(), format!("{}, {}", gone(0), gone(1)));
        let then = bench.end_of(1, Delivered);
        assert!(then.contains(&gone(2)), "{then}");
    }
}
