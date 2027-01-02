//! Runs, their ends and what crosses them: the clients' coming and going
//! under time, a full table and a restart.

use super::*;
use FrameEnd::{Delivered, NotAcknowledged};
use oer_protocols_ieee80211_core_security_rsn::announced::AnnouncedParameters;
use oer_protocols_ieee80211_core_security_rsn::{
    authenticator::RsnApHandshake, frames::parse_gtk_key_data,
};
use oer_protocols_ieee80211_testing_model::engines::{refusing, software};
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;

/// Its link did not take the frame.
const NO_LINK: FrameEnd = FrameEnd::NotSent(Unsent::NoLink);

#[test]
fn a_start_over_a_network_that_serves_changes_nothing() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    assert_eq!(bench.ap.stop(), Err(ApNotServing));
    bench.network = profile(wpa2(), 1);
    // Without a group key nothing starts, and the next draw may.
    assert_eq!(
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut Random::Spent),
        Err(ApStartRefused::NoRandom)
    );
    assert_eq!(bench.steps(), "");
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
        .unwrap();
    let another = profile(ApSecurity::Open, 1);
    assert_eq!(
        bench
            .ap
            .start(&another, channel(6), INTERVAL, &mut bench.random),
        Err(ApStartRefused::Serving)
    );
    // It is the protected one that goes to the engine.
    assert_eq!(bench.steps(), "bss starts");
    let (_, keys) = bench.starting.take().expect("a start is on its way");
    assert!(matches!(keys, BssKeys::Ccmp128 { .. }));
}

#[test]
fn nobody_is_heard_before_the_engine_has_the_group_key() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    let mut client = Client::new(1);
    let dropped = ApReceived::Dropped(ApDrop::NotServing);
    let request = client.authentication();
    assert_eq!(bench.take(&request, Integrity::Unverified), dropped);
    bench.network = profile(wpa2(), 1);
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
        .unwrap();
    assert_eq!(bench.steps(), "bss starts");
    assert_eq!(bench.take(&request, Integrity::Unverified), dropped);
    assert_eq!(
        bench.ap.stranger(at(bench.now), client.individual()),
        dropped
    );
    assert_eq!(bench.started(Ok(())), "started");
    assert_eq!(bench.hear(&request), "0: authentication 0");
}

/// A stranger that the data engine tells of is told that it is none.
#[test]
fn a_stranger_is_told_that_it_is_no_client() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let stranger = Client::new(2).individual();
    assert_eq!(
        bench.ap.stranger(at(bench.now), stranger),
        ApReceived::Taken
    );
    assert_eq!(bench.steps(), "reply: deauthentication 6");
}

/// The address of the station `number`, which nobody knows.
fn of(number: u32) -> IndividualAddress {
    let [a, b, c, d] = number.to_be_bytes();
    IndividualAddress::new(Eui48::new([2, 0x55, a, b, c, d])).unwrap()
}

/// An address is told once in the policy's time, and so many addresses in all, whoever sends and however often. Behind it each is
/// told again.
#[test]
fn a_flood_of_strangers_is_told_four_a_second() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut told = Vec::new();
    for number in 0..3_000 {
        // Each address twice, one right behind the other.
        for again in [false, true] {
            let heard = bench.ap.stranger(at(bench.now), of(number));
            if heard == ApReceived::Taken {
                assert!(!again);
                assert_eq!(bench.steps(), "reply: deauthentication 6");
                bench.reply_ended();
                told.push(bench.now);
            }
        }
        bench.now += 1_000;
    }
    assert_eq!(told.len(), 3 * STRANGERS);
    for (first, later) in told.iter().zip(&told[STRANGERS..]) {
        assert!(later - first >= 1_000_000, "{told:?}");
    }
    let twice = [0, 999_999, 1_000_000].map(|wait| {
        let heard = bench.ap.stranger(at(5_000_000 + wait), of(1));
        bench.steps();
        bench.reply_ended();
        heard
    });
    let before = ApReceived::Dropped(ApDrop::ToldBefore);
    assert_eq!(twice, [ApReceived::Taken, before, ApReceived::Taken]);
}

/// Under a flood of forged addresses, a word before each of his frames, who joins is answered as ever.
#[test]
fn who_joins_is_answered_through_a_flood() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    for number in 0..100 {
        bench.ap.stranger(at(bench.now), of(number));
        bench.steps();
        bench.reply_ended();
    }
    let request = Client::new(1).authentication();
    bench.ap.stranger(at(bench.now), of(200));
    assert_eq!(bench.hear(&request), "0: authentication 0");
}

/// The access point was reset under fifteen clients, each of which goes on sending ten frames a second until it is told. The
/// last knows within four seconds.
#[test]
fn fifteen_lost_clients_are_told_within_four_seconds() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut lost: Vec<u32> = (0..15).collect();
    for turn in 0.. {
        bench.now = turn * 100_000;
        assert!(bench.now < 4_000_000, "not told: {lost:?}");
        lost.retain(|client| {
            let heard = bench.ap.stranger(at(bench.now), of(*client));
            bench.steps();
            bench.reply_ended();
            heard != ApReceived::Taken
        });
        if lost.is_empty() {
            break;
        }
    }
}

/// The engine is told what a network is made of, with the run's group key.
#[test]
fn a_start_tells_the_engine_of_the_network() {
    for (security, protected) in [(wpa2(), true), (ApSecurity::Open, false)] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::idle(&mut slot);
        bench.network = profile(security, 1);
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
            .unwrap();
        assert_eq!(bench.steps(), "bss starts");
        let (facts, keys) = bench.starting.as_ref().unwrap();
        // The lowest basic rate of the advertisement.
        assert_eq!(facts.group_rate, LegacyRate::Dsss1M);
        assert_eq!(facts.window, POLICY.group_window);
        assert_eq!(facts.bss.own.rate(), LegacyRate::Dsss1M);
        let policy = match keys {
            BssKeys::Open => ApSecurityPolicy::Open,
            BssKeys::Ccmp128 { .. } => ApSecurityPolicy::Wpa2,
        };
        assert_eq!(facts.says.security, policy.advertisement());
        assert_eq!(
            (facts.says.ssid, facts.says.interval, facts.says.dtim),
            (
                Ssid::new(SSID).unwrap(),
                BeaconInterval::new(TimeUnits::new(100)).unwrap(),
                DtimPeriod::new(2).unwrap()
            )
        );
        match keys {
            BssKeys::Open => assert!(!protected),
            BssKeys::Ccmp128 { key_id, key, .. } => {
                assert!(protected);
                assert_eq!((key_id.get(), key.as_bytes()), (1, &[1; 16]));
            }
        }
    }
}

/// A start that the engine refuses is told, and the network may start again.
#[test]
fn a_refused_start_is_told_and_another_may_follow() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa2(), 1);
    for (starts, told) in [
        (NotStarted::Stopped, "not started Stopped"),
        (NotStarted::Runs, "not started Runs"),
    ] {
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
            .unwrap();
        assert_eq!(bench.steps(), "bss starts");
        assert_eq!(bench.started(Err(starts)), told);
    }
    bench.start();
}

#[test]
fn a_lost_association_response_goes_again_and_message1_follows_its_acknowledgement() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.hear(&client.association());
    assert_eq!(bench.ended(NotAcknowledged), "");
    assert_eq!(
        bench.hear(&client.association()),
        "0: link ended, 0: link made, 0: association 0"
    );
    assert_eq!(bench.ended(Delivered), "0: m1 #1");
}

#[test]
fn a_client_that_comes_back_during_its_leave_is_a_new_client_after_it() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 1);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    bench.ap.remove(client.individual()).unwrap();
    assert_eq!(bench.steps(), "0: deauthentication 2, then its link's end");
    // Its Authentication is dropped while the leave runs.
    let request = client.authentication();
    assert_eq!(
        bench.take(&request, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::State)
    );
    assert_eq!(bench.ended(Delivered), "0: left Removed");
    bench.admit(&mut client, 0);
    assert_eq!(bench.state(0), "authorized");
}

/// The moment of the machine's next deadline, and its steps then.
fn at_deadline(bench: &mut Bench<'_>) -> (u64, String) {
    bench.now = bench.ap.poll_deadline().unwrap().as_micros();
    (bench.now, bench.steps())
}

#[test]
fn a_message_that_nobody_answers_goes_by_its_windows_and_then_the_client_leaves() {
    // (how the first Message 1 ended, its window).
    for (end, first) in [
        (Delivered, 1_000_000),
        (NotAcknowledged, 100_000),
        (NO_LINK, 100_000),
    ] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
        let mut client = Client::new(1);
        bench.hear(&client.authentication());
        bench.ended(Delivered);
        bench.hear(&client.association());
        assert_eq!(bench.ended(Delivered), "0: m1 #1");
        // The window begins at the frame's end, not at its hand-out.
        bench.now = 50;
        bench.ended(end);
        let mut expected = 50 + first;
        for counter in 2..=4 {
            assert_eq!(
                at_deadline(&mut bench),
                (expected, format!("0: m1 #{counter}"))
            );
            bench.ended(end);
            expected += 1_000_000;
        }
        assert_eq!(
            at_deadline(&mut bench),
            (
                expected,
                "0: deauthentication 15, then its link's end".to_string()
            )
        );
        assert_eq!(bench.ended(NOT_SENT), "0: left HandshakeTimeout");
        assert_eq!(bench.state(0), "free");
    }
}

/// A Message 3 that its link did not take goes again behind the short window, and the handshake goes
/// on with it.
#[test]
fn a_message3_that_was_not_sent_goes_again_behind_the_short_window() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.hear(&client.association());
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
    bench.now = 50;
    assert_eq!(bench.ended(NO_LINK), "");
    assert_eq!(at_deadline(&mut bench), (100_050, "0: m3 #3".to_string()));
    bench.ended(Delivered);
    bench.hear(&client.message4_to(3));
    assert_eq!(bench.state(0), "authorized");
}

#[test]
fn message3_takes_the_first_window_even_acknowledged_and_a_later_answer_to_it_counts() {
    message3s(Client::new, None);
}

/// A client that protects its management frames has the IGTK beside the GTK, and one of the same network
/// that does not has the GTK alone.
#[test]
fn message3_has_the_igtk_for_a_client_that_protects_its_management_frames() {
    message3s(Client::able, Some(GroupManagementCipher::BipCmac128));
}

/// Two Message 3s of a client of a WPA2 network, of which `protection` is what it was told of.
fn message3s(client: fn(u8) -> Client, protection: Option<GroupManagementCipher>) {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = client(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.hear(&client.association());
    bench.ended(Delivered);
    client.learn(&bench.frame);
    // Message 2 overtakes Message 1's own end, for which Message 3 waits, and so does the question
    // for the group's number.
    assert_eq!(bench.hear(&client.message2()), "");
    bench.group_number = 5;
    assert_eq!(bench.ended(Delivered), "0: m3 #2 behind its key");
    let first = message(&bench.frame);
    assert_eq!(
        bench.link.unwrap().link.management,
        if protection.is_some() {
            FrameProtection::Protected
        } else {
            FrameProtection::Unprotected
        }
    );
    bench.ended(Delivered);
    bench.group_number = 9;
    assert_eq!(at_deadline(&mut bench), (100_000, "0: m3 #3".to_string()));
    let again = message(&bench.frame);
    // Each carries the group's numbers of its own moment and the one group
    // key of the run, under the pairwise key of the handshake.
    let mut keys = Vec::new();
    for (message, number) in [(first, 5), (again, 9)] {
        let key = EapolKeyFrame::parse(&message).unwrap();
        assert!(key.check_mic(&client.ptk(), &mut software()).is_ok());
        assert_eq!(
            key.key_receive_sequence(),
            Ok(CcmpPacketNumber::new(number).unwrap())
        );
        let mut wrapped = key.key_data().to_vec();
        let plain = oer_portable_crypto_modes::rfc3394::unwrap(
            &mut software().aes,
            &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(
                client.ptk().kek().as_bytes(),
            ),
            &mut wrapped,
        )
        .unwrap();
        let igtk = plain.windows(4).any(|kde| kde == [0, 0x0f, 0xac, 9]);
        assert_eq!(igtk, protection.is_some());
        let elements = ApSecurityPolicy::Wpa2.advertisement();
        let group = parse_gtk_key_data(
            plain,
            AnnouncedParameters::Plain {
                rsn_ie: elements.rsne(),
                rsnxe: &[],
            },
            protection,
            &mut software(),
        )
        .unwrap();
        assert_eq!(group.igtk.is_some(), protection.is_some());
        assert_eq!(group.gtk.key_id().get(), 1);
        keys.push(*group.gtk.key().as_bytes());
    }
    assert_eq!(keys, [[1; 16], [1; 16]], "the run's first draw");
    // The answer to the first one, late.
    assert_eq!(
        bench.hear(&client.message4_to(2)),
        "0: link carries, 0: joined"
    );
}

#[test]
fn a_stopped_engine_builds_no_message3_and_its_window_tries_again() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.hear(&client.association());
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    bench.take(&client.message2(), Integrity::Unverified);
    assert_eq!(bench.steps_on(&mut refusing(0)), "");
    assert_eq!(bench.state(0), "m3");
    // The key goes with the first that was built.
    assert_eq!(at_deadline(&mut bench).1, "0: m3 #3 behind its key");
    // An engine that never works ends as a client that never answers.
    bench.ended(NotAcknowledged);
    for _ in 0..2 {
        bench.now = bench.ap.poll_deadline().unwrap().as_micros();
        assert_eq!(bench.steps_on(&mut refusing(0)), "");
    }
    assert_eq!(
        at_deadline(&mut bench).1,
        "0: deauthentication 15, then its link's end"
    );
}

/// An association whose elements could not be committed to is refused by what the access point itself lacks,
/// as with a draw that was refused, and the next request is served.
#[test]
fn a_stop_at_the_commitment_refuses_the_association() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.take_on(
        &client.association(),
        Integrity::Unverified,
        &mut refusing(0),
    );
    assert_eq!(bench.steps(), "reply: association 17");
    bench.frame_ends(TxTag::Reply, Delivered);
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made, 0: association 0"
    );
}

/// A Message 3 without a group key to carry is not built, as with an engine
/// that stopped: each window opens, and the client leaves by its attempts.
#[test]
fn a_network_without_its_group_key_builds_no_message3_and_the_client_leaves() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.hear(&client.association());
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    bench.take(&client.message2(), Integrity::Unverified);
    let Life::Given(_, security) = &mut bench.ap.life else {
        panic!("the network is given")
    };
    let air = security.air().unwrap();
    *security = Security::Open(Run::Keyed(run::NoKeys, run::Keyed::Serving, air));
    assert_eq!(bench.steps(), "");
    let mut windows = Vec::new();
    for _ in 0..3 {
        assert_eq!(bench.state(0), "m3");
        let (at, did) = at_deadline(&mut bench);
        assert_eq!(did, "");
        windows.push(at);
    }
    assert_eq!(windows, [100_000, 1_100_000, 2_100_000]);
    assert_eq!(
        at_deadline(&mut bench),
        (
            3_100_000,
            "0: deauthentication 15, then its link's end".to_string()
        )
    );
    assert_eq!(bench.ended(Delivered), "0: left HandshakeTimeout");
}

/// A place is counted after its time is settled: the farewell's end frees the
/// place at the poll that says the network stopped, and no later poll comes.
#[test]
fn an_open_network_stops_with_a_client_that_only_authenticated() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let mut client = Client::new(1);
    assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
    assert_eq!(bench.ended(Delivered), "");
    bench.ap.stop().unwrap();
    assert_eq!(table::stops(&mut bench), "0: deauthentication 3");
    assert_eq!(bench.ended(Delivered), "bss stops");
    assert_eq!(bench.stopped(), "stopped");
    // The network is idle: it starts again.
    bench.start();
}

/// Two clients at one poll: every place is settled before anything is handed
/// out, so the first one's response does not count the second, whose time
/// passed at the same moment.
#[test]
fn a_member_whose_time_has_passed_is_not_in_another_s_response() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let [mut first, mut second] = [1, 2].map(|last| {
        let mut client = Client::new(last);
        client.rsn.clear();
        client
    });
    for (index, client) in [&mut first, &mut second].into_iter().enumerate() {
        bench.hear(&client.authentication());
        bench.end_of(index, Delivered);
    }
    // The second has DSSS rates alone, and its response is not heard.
    let request = second.association_with(&[1, 2, 0x82, 0x84]);
    bench.hear(&request);
    bench.end_of(1, NotAcknowledged);
    assert!(bench.ap.bss_protection().non_erp_present);
    let erp = |frame: &[u8]| {
        let at = frame.windows(2).position(|element| element == [42, 1]);
        frame[at.unwrap() + 2]
    };
    // One moment before its time passes, the first one's response counts it.
    bench.now = POLICY.association.get().as_micros() - 1;
    let request = first.association();
    let authentication = first.authentication();
    bench.hear(&authentication);
    bench.ended(Delivered);
    assert_eq!(
        bench.hear(&request),
        "0: link made, 0: association 0, then its data"
    );
    assert_ne!(erp(&bench.frame), 0);
    bench.ended(NotAcknowledged);
    // At that moment it does not, though the first one's place comes first.
    bench.now += 1;
    bench.take(&first.association(), Integrity::Unverified);
    bench.sent.clear();
    bench.steps();
    let responses = bench.sent.iter().filter(|frame| frame[0] == 0x10);
    let responses: Vec<_> = responses.map(|frame| erp(frame)).collect();
    assert_eq!(responses, [0]);
    assert_eq!(bench.state(1), "leaving");
}

#[test]
fn a_full_network_gives_a_newcomer_the_oldest_place_that_only_authenticated() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut resident = Client::new(1);
    bench.admit(&mut resident, 0);
    let mut others = [2, 3, 4, 5].map(Client::new);
    for (index, other) in others[..2].iter_mut().enumerate() {
        bench.now += 1;
        bench.hear(&other.authentication());
        bench.end_of(index + 1, Delivered);
    }
    // The first of the two asks again: the second is the oldest now.
    bench.now += 1;
    assert_eq!(
        bench.hear(&others[0].authentication()),
        "1: authentication 0"
    );
    // A place whose frame is on its way is not given away.
    bench.now += 1;
    assert_eq!(
        bench.hear(&others[2].authentication()),
        "2: authentication 0"
    );
    assert_eq!(
        bench.hear(&others[3].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    // The one that gave way is no client now.
    assert_eq!(
        bench.hear(&others[1].association()),
        "reply: deauthentication 9"
    );
    assert_eq!(
        bench.ap.authorized().collect::<Vec<_>>(),
        [(place(0), resident.individual())]
    );
}

#[test]
fn associated_clients_keep_their_places_and_the_limit_is_the_network_s() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 2);
    let mut clients = [1, 2, 3].map(Client::new);
    bench.admit(&mut clients[0], 0);
    bench.admit(&mut clients[1], 1);
    // The third place exists, and the network admits two.
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    let frame = clients[0].management(12, &[3, 0]);
    bench.holds_words();
    assert_eq!(bench.hear(&frame), "0: link ended");
    // Its place is not free before its link ended.
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    assert_eq!(bench.words_end(), "0: left Departed");
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "0: authentication 0"
    );
}

#[test]
fn a_silent_client_is_asked_after_and_leaves_only_when_it_was_not_heard() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    let inactivity = POLICY.inactivity.get().as_micros();
    bench.heard = 7;
    assert_eq!(at_deadline(&mut bench), (inactivity, String::new()));
    // Heard at 7: its time runs from there.
    assert_eq!(
        at_deadline(&mut bench),
        (inactivity + 7, "0: disassociation 4, then more".to_string())
    );
    assert_eq!(
        bench.ended(NotAcknowledged),
        "0: deauthentication 2, then its link's end"
    );
    assert_eq!(bench.ended(NotAcknowledged), "0: left Inactivity");
}

/// Serve one client and stop, from `start` on: every step of the run.
fn run(bench: &mut Bench<'_>) -> Vec<String> {
    let mut client = Client::new(1);
    let mut steps = Vec::new();
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
        .unwrap();
    steps.push(bench.steps());
    steps.push(bench.started(Ok(())));
    bench.admit(&mut client, 0);
    steps.push(bench.steps());
    bench.ap.stranger(at(bench.now), of(1));
    steps.push(bench.steps());
    bench.reply_ended();
    bench.ap.stop().unwrap();
    assert_eq!(bench.ap.stop(), Err(ApNotServing));
    steps.push(bench.steps());
    steps.push(bench.ended(Delivered));
    // Nobody is admitted while the network stops.
    let other = Client::new(2).authentication();
    assert_eq!(
        bench.take(&other, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::NotServing)
    );
    steps.push(bench.ended(Delivered));
    steps.push(bench.stopped());
    steps
}

#[test]
fn a_stop_takes_everything_down_and_the_next_run_is_as_the_first() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa2(), CLIENTS);
    let first = run(&mut bench);
    assert_eq!(
        first,
        [
            "bss starts",
            "started",
            "",
            "reply: deauthentication 6",
            "bss closes, 0: disassociation 8, then more",
            "0: deauthentication 3, then its link's end",
            "0: left Stopped, bss stops",
            "stopped",
        ]
    );
    // It draws another group key: `admit` reads its handshake with it.
    assert_eq!(run(&mut bench), first);
    // Idle again: another network may be given.
    bench.network = profile(ApSecurity::Open, 1);
}

#[test]
fn a_stop_during_the_start_waits_for_it() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa2(), CLIENTS);
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
        .unwrap();
    // Not asked yet: nothing to take down.
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "stopped");
    // A start that came to nothing leaves nothing either.
    for (starts, then) in [(Ok(()), "bss stops"), (Err(NotStarted::Stopped), "stopped")] {
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
            .unwrap();
        assert_eq!(bench.steps(), "bss starts");
        bench.ap.stop().unwrap();
        assert_eq!(bench.steps(), "");
        assert_eq!(bench.started(starts), then);
        if starts.is_ok() {
            assert_eq!(bench.stopped(), "stopped");
        }
    }
}

/// The permits are whole once the access point is idle, and nothing starts without them.
#[test]
fn an_idle_access_point_gives_its_permits_back() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    bench.admit(&mut Client::new(1), 0);
    assert!(bench.ap.give().is_none(), "it serves");
    // The stop of a run that ended with the port waits for a frame that is the engine's, and the
    // place of the BSS's facts comes with the stop's end.
    let request = Client::new(2).authentication();
    assert_eq!(bench.hear(&request), "1: authentication 0");
    bench.ap.finish();
    assert_eq!(bench.steps(), "");
    assert!(bench.ap.give().is_none(), "a frame is on its way");
    assert_eq!(bench.end_of(1, NotAcknowledged), "bss stops");
    assert!(bench.ap.give().is_none(), "the BSS stops");
    assert_eq!(bench.stopped(), "stopped");
    assert!(bench.ap.give().is_some(), "everything is home");
    assert!(bench.ap.give().is_none());
    assert_eq!(
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut bench.random),
        Err(ApStartRefused::NoPermits)
    );
}

/// A run that ended with the port left a client's link with the engine, unread. Its stop, and so the
/// next start, waits for its end: read behind the start, the link would be made in the new network,
/// of nobody's.
#[test]
fn a_start_waits_for_the_words_of_the_last_run() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.holds_words();
    assert_eq!(bench.hear(&client.association()), "0: link made");
    bench.ap.finish();
    assert_eq!(bench.steps(), "");
    assert_eq!(
        bench
            .ap
            .start(&bench.network, channel(6), INTERVAL, &mut bench.random),
        Err(ApStartRefused::Serving)
    );
    assert_eq!(bench.words_end(), "bss stops");
    assert_eq!(bench.stopped(), "stopped");
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut bench.random)
        .unwrap();
    assert_eq!(bench.steps(), "bss starts");
}

/// No order holds between two lanes: the engine may read a frame before the word that was given
/// before it. So nothing that needs a client's link goes before the link's making ended.
#[test]
fn nothing_of_a_client_goes_before_its_links_making_ended() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    bench.holds_words();
    assert_eq!(bench.hear(&client.association()), "0: link made");
    // Asked again it is another link, and that waits too.
    assert_eq!(bench.hear(&client.association()), "");
    assert_eq!(bench.words_end(), "0: link ended");
    assert_eq!(bench.words_end(), "0: link made");
    assert_eq!(bench.words_end(), "0: association 0");
    assert_eq!(bench.ended(Delivered), "0: m1 #1");
    client.learn(&bench.frame);
    bench.ended(Delivered);
    assert_eq!(bench.hear(&client.message2()), "0: asks");
    bench.group_number = 7;
    assert_eq!(bench.words_end(), "0: m3 #2 behind its key");
    bench.ended(Delivered);
    // The controlled port opens, and the client asks at once for another association.
    assert_eq!(bench.hear(&client.message4()), "0: link carries, 0: joined");
    assert_eq!(bench.hear(&client.association()), "");
    assert_eq!(bench.words_end(), "0: link ended");
    // A client that is removed now has no link to be told over.
    bench.ap.remove(client.individual()).unwrap();
    assert_eq!(bench.steps(), "0: deauthentication 2");
    assert_eq!(bench.ended(Delivered), "");
    assert_eq!(bench.words_end(), "0: left Removed");
}

/// The number of the group's is of the moment: one that no block waited for is asked for again.
#[test]
fn a_message3_whose_block_was_taken_asks_for_the_number_again() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa3(), CLIENTS);
    let mut client = Client::wpa3(1);
    client.prove(&mut bench);
    bench.hear(&client.association());
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    // One block is left, for which the engine is asked.
    let mut others = [2, 3].map(Client::wpa3);
    for (index, other) in others.iter_mut().enumerate() {
        other.prove(&mut bench);
        let did = bench.hear(&other.association());
        assert!(
            did.ends_with(&format!("{}: association 0", index + 1)),
            "{did}"
        );
    }
    let request = Client::new(9).association();
    assert_eq!(bench.hear(&request), "reply: deauthentication 9");
    bench.holds_words();
    assert_eq!(bench.hear(&client.message2()), "0: asks");
    // An exchange takes it.
    let (_, frame) = Client::wpa3(3).commit();
    assert_eq!(bench.hear(&frame), "sae: commit 126");
    assert_eq!(bench.words_end(), "");
    bench.group_number = 3;
    bench.sae_ended();
    assert_eq!(bench.steps(), "0: asks");
    assert_eq!(bench.words_end(), "0: m3 #2 behind its key");
    let frame = message(&bench.frame);
    let key = EapolKeyFrame::parse(&frame).unwrap();
    assert_eq!(
        key.key_receive_sequence(),
        Ok(CcmpPacketNumber::new(3).unwrap())
    );
}

/// A block too short for a frame makes none, and each ends as one that did not go: nothing waits
/// for ever.
#[test]
fn a_frame_that_does_not_fit_its_block_ends_as_one_that_did_not_go() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::with(&mut slot, permits(AP_FRAME_CAPACITY - 1));
    bench.network = profile(wpa2(), CLIENTS);
    bench.start();
    let mut client = Client::new(1);
    assert_eq!(bench.hear(&client.authentication()), "");
    assert_eq!(bench.hear(&client.association()), "0: link made");
    assert_eq!(bench.state(0), "associating");
    bench.ap.stop().unwrap();
    assert_eq!(
        table::stops(&mut bench),
        "0: link ended, 0: left Stopped, bss stops"
    );
}

#[test]
fn a_finished_run_owes_the_port_nothing_and_keeps_no_secret() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 1);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    // A new handshake is under way, its Message 1 on the air.
    assert_eq!(
        bench.hear(&client.association()),
        "0: link ended, 0: link made, 0: association 0"
    );
    assert_eq!(bench.ended(Delivered), "0: m1 #1");
    bench.ap.finish();
    assert!(
        bench
            .ap
            .places
            .iter()
            .all(|place| matches!(place.client, super::super::Client::Free))
    );
    assert!(matches!(
        bench.ap.life,
        Life::Given(
            _,
            Security::Wpa2 {
                run: Run::Stopping(..),
                ..
            }
        )
    ));
    bench.ap.finish();
    // The frame is the engine's until its end, which tells no client anything.
    assert_eq!(bench.steps(), "");
    assert_eq!(bench.ended(Delivered), "bss stops");
    bench.ap.finish();
    assert_eq!(bench.stopped(), "stopped");
    bench.ap.finish();
    assert_eq!(bench.steps(), "");
    bench.start();
    assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
}

#[test]
fn an_open_network_authorizes_by_the_response_and_writes_no_key() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    // A client that protects is not taken down to an open one.
    assert_eq!(bench.hear(&client.association()), "reply: association 40");
    bench.reply_ended();
    client.rsn.clear();
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made, 0: association 0, then its data"
    );
    // It listens to every tenth beacon of 100 time units.
    assert_eq!(
        bench.link.map(|link| link.link.sleeps),
        Some(Duration::from_micros(10 * 100 * 1024))
    );
    assert_eq!(bench.ended(Delivered), "0: joined");
    bench.ap.stop().unwrap();
    assert_eq!(table::stops(&mut bench), "0: disassociation 8, then more");
    assert_eq!(
        bench.ended(Delivered),
        "0: deauthentication 3, then its link's end"
    );
    assert_eq!(bench.ended(Delivered), "0: left Stopped, bss stops");
    assert_eq!(bench.stopped(), "stopped");
}

#[test]
fn one_reply_is_out_at_a_time() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let busy = ApReceived::Dropped(ApDrop::ReplyBusy);
    let mut client = Client::new(1);
    let request = client.association();
    assert_eq!(bench.hear(&request), "reply: deauthentication 9");
    assert_eq!(bench.take(&request, Integrity::Unverified), busy);
    bench.reply_ended();
    assert_eq!(bench.hear(&request), "reply: deauthentication 9");
}

/// The AID of a response is its place's, and its elements say what the
/// present members require.
#[test]
fn an_association_response_names_the_place_and_the_members_protection() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    // A DSSS-only client without short preambles, then an HT one.
    let mut old = Client::new(1);
    old.rsn.clear();
    bench.hear(&old.authentication());
    bench.ended(Delivered);
    let mut request = old.association_with(&[1, 2, 0x82, 0x84]);
    // Its Short Preamble bit.
    request[24] &= !0x20;
    bench.hear(&request);
    let erp = |frame: &[u8]| {
        frame
            .windows(2)
            .position(|element| element == [42, 1])
            .map(|at| frame[at + 2])
    };
    assert_eq!(bench.frame[28..30], [1, 0xc0]);
    assert_eq!(erp(&bench.frame), Some(0b111));
    bench.ended(Delivered);
    assert_eq!(
        bench.ap.bss_protection().ht.mode,
        HtProtectionMode::NonHtMixed
    );
    let mut new = Client::new(2);
    new.rsn.clear();
    bench.hear(&new.authentication());
    bench.end_of(1, Delivered);
    bench.hear(&new.association());
    assert_eq!(bench.frame[28..30], [2, 0xc0]);
    assert_eq!(erp(&bench.frame), Some(0b111));
    // The engine knows it, for its own frames.
    let told = bench.protection.unwrap();
    assert_eq!(told.ht.mode, HtProtectionMode::NonHtMixed);
    assert!(told.erp.information().use_protection());
    // A member that leaves requires nothing any more.
    let leave = old.management(12, &[3, 0]);
    bench.hear(&leave);
    assert!(!bench.ap.bss_protection().non_erp_present);
}

/// The clients' states, for the pull request's table: a client's place is its
/// largest state, the open port with what the group's next key goes under.
#[test]
fn a_client_s_place_is_its_open_port_and_holds_no_frame_and_no_network_key() {
    use core::mem::size_of;
    let place = size_of::<Place>();
    std::println!(
        "place {place}, open {}, handshake {}, machine of 15 {}, of one {}",
        size_of::<Authorized>(),
        size_of::<RsnApHandshake>(),
        size_of::<AccessPointRoom<'_, '_, Types, ModelCaps, 15, 4>>(),
        size_of::<AccessPointRoom<'_, '_, Types, ModelCaps, 1, 4>>(),
    );
    assert!(place <= size_of::<Authorized>() + 16, "{place}");
}

/// A serving network's switch goes to the engine, one at a time, the last order in the place of
/// those before it; what the engine says of each is told. A stop waits for the word.
#[test]
fn a_switch_is_told_one_at_a_time_and_a_stop_waits_for_its_word() {
    let mode = ChannelSwitchMode::Continue;
    let ticket = || BssTickets::of([(); BSS_COMMANDS]).switch;
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa2(), 1);
    assert_eq!(bench.ap.switch(channel(1), mode, at(9)), Err(ApNotServing));
    bench.start();
    bench.ap.switch(channel(1), mode, at(9)).unwrap();
    assert_eq!(bench.steps(), "switch to 1");
    assert_eq!(bench.switch.unwrap().at, at(9));
    for number in [2, 3] {
        bench.ap.switch(channel(number), mode, at(9)).unwrap();
    }
    assert_eq!(bench.steps(), "", "one is on its way");
    bench
        .ap
        .bss_ended(BssEnd::Switches(ticket(), Switches::TooLate), at(1));
    assert_eq!(
        bench.steps(),
        format!("switches {:?}, switch to 3", Switches::TooLate)
    );
    bench.ap.stop().unwrap();
    assert_eq!(table::stops(&mut bench), "");
    bench
        .ap
        .bss_ended(BssEnd::Switches(ticket(), Switches::Stopped), at(1));
    assert_eq!(bench.steps(), "bss stops");
}
