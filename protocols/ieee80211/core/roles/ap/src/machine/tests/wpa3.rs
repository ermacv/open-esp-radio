//! A WPA3 network: who is admitted, by which proof, and who can end an
//! association. The last is as well a WPA2 network's whose client protects its management frames. The table's rows are the ones a WPA2 network has not.

use super::table::{check_on, stops};
use super::*;
use FrameEnd::{Delivered, NotAcknowledged};
use oer_protocols_ieee80211_core_security_rsn::announced::AnnouncedParameters;
use oer_protocols_ieee80211_core_security_rsn::bip::BipPacketNumber;
use oer_protocols_ieee80211_core_security_rsn::frames::parse_gtk_key_data;
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;

/// [`check_on`] each network whose client protects its management frames: that of WPA3, and that of
/// WPA2 with a client that is able to.
fn check(input: &str, expected: [&str; 8], run: impl Fn(&mut Bench<'_>, &mut Client) -> String) {
    check_on(wpa3, Client::wpa3, input, expected, &run);
    check_on(wpa2, Client::able, input, expected, &run);
}

fn serving<'p>(place: &'p mut MaybeUninit<ApRoom<'p>>) -> Bench<'p> {
    Bench::serving(place, wpa3(), CLIENTS)
}

/// The time an association's refusal asks to come back after, in time units.
fn comeback(frame: &[u8]) -> u32 {
    let at = frame
        .windows(3)
        .position(|element| element == [56, 5, 3])
        .expect("a Timeout Interval element");
    u32::from_le_bytes(frame[at + 3..at + 7].try_into().unwrap())
}

#[test]
fn an_exchange_authenticates_a_newcomer_and_changes_no_client_that_is_associated() {
    let proven = "sae: commit 126, sae: confirm 0";
    let admitted = format!("{proven} -> authenticated");
    check_on(
        wpa3,
        Client::wpa3,
        "an SAE exchange",
        [
            &admitted, proven, proven, proven, proven, proven, proven, proven,
        ],
        |bench, client| client.prove(bench),
    );
}

#[test]
fn a_network_without_sae_drops_its_frames() {
    for security in [wpa2, || ApSecurity::Open] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, security(), CLIENTS);
        let (_, frame) = Client::wpa3(1).commit();
        assert_eq!(
            bench.take(&frame, Integrity::Unverified),
            ApReceived::Dropped(ApDrop::NotServed)
        );
        assert_eq!(bench.steps(), "");
    }
}

#[test]
fn open_system_is_answered_and_takes_nobody_s_proof() {
    check(
        "open system",
        [
            "0: authentication 0 -> authenticated",
            "0: authentication 0",
            "reply: authentication 0",
            "reply: authentication 0",
            "reply: authentication 0",
            "reply: authentication 0",
            "reply: authentication 0",
            "=",
        ],
        |bench, client| bench.hear(&client.authentication()),
    );
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    client.prove(&mut bench);
    let until = |bench: &Bench<'_>| bench.ap.places[0].deadline(bench.ap.ready(place(0)));
    let first = until(&bench);
    bench.now = 1_000;
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    // Nor does it hold the place longer.
    assert_eq!(until(&bench), first);
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made, 0: association 0"
    );
}

/// From an authorized client the request is not believed: the client itself
/// is asked.
#[test]
fn an_association_request_ends_no_association_of_an_authorized_client() {
    check(
        "association",
        [
            "reply: deauthentication 9",
            "0: link made, 0: association 0 -> associating",
            "0: link ended, 0: link made",
            "0: link ended, 0: link made, 0: association 0 -> associating",
            "-> associating",
            "0: link ended, 0: link made, 0: association 0 -> associating",
            "0: protected query 9252, reply: association 30",
            "=",
        ],
        |bench, client| {
            // The query's first identifier is the draw's, 0x0303_0303 modulo
            // 65 525.
            bench.random = Random::Next(2);
            bench.hear(&client.association())
        },
    );
}

#[test]
fn an_open_end_is_taken_until_the_client_s_key_is_known_and_dropped_from_then_on() {
    let expected = [
        "=",
        "-> free",
        "0: link ended -> leaving",
        "0: link ended, 0: left Departed -> free",
        "=",
        "=",
        "=",
        "=",
    ];
    check("deauthentication", expected, |bench, client| {
        let frame = client.management(12, &[3, 0]);
        bench.hear(&frame)
    });
    let mut disassociated = expected;
    disassociated[1] = "=";
    check("disassociation", disassociated, |bench, client| {
        let frame = client.management(10, &[8, 0]);
        let keyed = matches!(bench.state(0), "asked" | "m3" | "authorized");
        let received = bench.take(&frame, Integrity::Unverified);
        assert_eq!(
            received == ApReceived::Dropped(ApDrop::Unprotected),
            keyed,
            "{received:?}"
        );
        bench.steps()
    });
}

/// The nonce a protected frame needs in a state without a key.
fn known(client: &mut Client) {
    super::table::known(client);
}

#[test]
fn a_protected_end_is_taken_when_it_verifies_and_only_then() {
    for subtype in [10, 12] {
        check(
            "a verified end",
            [
                "=",
                "=",
                "=",
                "=",
                "-> leaving",
                "0: link ended, 0: left Departed -> free",
                "0: link ended, 0: left Departed -> free",
                "=",
            ],
            |bench, client| {
                known(client);
                let frame = client.protected(subtype, &[3, 0]);
                bench.hear(&frame)
            },
        );
        check("an end that was not verified", ["="; 8], |bench, client| {
            known(client);
            let frame = client.protected(subtype, &[3, 0]);
            let received = bench.take(&frame, Integrity::Unverified);
            assert_eq!(received, ApReceived::Dropped(ApDrop::Unverified));
            bench.steps()
        });
    }
}

#[test]
fn an_sa_query_request_is_answered_by_an_authorized_client_s_key_alone() {
    check(
        "a verified SA Query Request",
        ["=", "=", "=", "=", "=", "=", "0: protected answer 513", "="],
        |bench, client| {
            known(client);
            let frame = client.sa_query(0, 513);
            bench.hear(&frame)
        },
    );
    check("an open SA Query Request", ["="; 8], |bench, client| {
        let frame = client.management(13, &[8, 0, 1, 2]);
        bench.hear(&frame)
    });
    check("a Response to nothing", ["="; 8], |bench, client| {
        known(client);
        let frame = client.sa_query(1, 513);
        bench.hear(&frame)
    });
}

#[test]
fn a_client_that_is_ended_is_told_under_its_key_from_its_installation_on() {
    let open = "0: deauthentication 2, then its link's end -> leaving";
    let protected = "0: protected deauthentication 2, then its link's end -> leaving";
    check(
        "remove",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            "-> leaving",
            open,
            "-> leaving",
            protected,
            protected,
            "=",
        ],
        |bench, client| {
            let _present = bench.ap.remove(client.individual());
            bench.steps()
        },
    );
    let open = "0: disassociation 8, then more -> leaving";
    let protected = "0: protected disassociation 8, then more -> leaving";
    check(
        "stop",
        [
            "bss stops",
            "0: deauthentication 3 -> leaving",
            "-> leaving",
            open,
            "-> leaving",
            protected,
            protected,
            "=",
        ],
        |bench, _| {
            bench.ap.stop().unwrap();
            stops(bench)
        },
    );
    check(
        "the next deadline",
        [
            "the group goes under 2",
            "0: deauthentication 2 -> leaving",
            "-> leaving",
            "0: m1 #2",
            "=",
            "0: m3 #3",
            "0: protected disassociation 4, then more -> leaving",
            "the group goes under 2",
        ],
        |bench, _| {
            let Some(due) = bench.ap.poll_deadline() else {
                return String::new();
            };
            bench.now = due.as_micros() - 1;
            assert_eq!(bench.steps(), "");
            bench.now = due.as_micros();
            bench.steps()
        },
    );
}

/// The key of the link seals the frames of the leave: both end behind the last of them.
#[test]
fn a_protected_leave_keeps_its_link_until_the_last_frame_is_out() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    bench.ap.stop().unwrap();
    assert_eq!(
        stops(&mut bench),
        "0: protected disassociation 8, then more"
    );
    assert_eq!(
        bench.ended(NOT_SENT),
        "0: protected deauthentication 3, then its link's end"
    );
    assert_eq!(bench.steps(), "");
    assert_eq!(bench.ended(NotAcknowledged), "0: left Stopped, bss stops");
    assert_eq!(bench.stopped(), "stopped");
}

/// Message 1 names the PMK, Message 3 carries the network's RSNXE and both
/// group keys, and another run has others.
#[test]
fn a_handshake_carries_the_network_s_elements_and_both_group_keys_of_its_run() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa3(), CLIENTS);
    let mut keys = Vec::new();
    for _ in 0..2 {
        bench.start();
        let mut client = Client::wpa3(1);
        client.prove(&mut bench);
        bench.hear(&client.association());
        assert_eq!(bench.ended(Delivered), "0: m1 #1");
        let named = message(&bench.frame);
        let mut kde = vec![0xdd, 20, 0x00, 0x0f, 0xac, 4];
        kde.extend_from_slice(&client.pmkid);
        assert_eq!(EapolKeyFrame::parse(&named).unwrap().key_data(), kde);
        client.learn(&bench.frame);
        bench.ended(Delivered);
        assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
        // The engine seals and opens this client's management frames.
        assert_eq!(
            bench.link.unwrap().link.management,
            FrameProtection::Protected
        );
        let frame = message(&bench.frame);
        let mut wrapped = EapolKeyFrame::parse(&frame).unwrap().key_data().to_vec();
        let plain = oer_portable_crypto_modes::rfc3394::unwrap(
            &mut software().aes,
            &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(
                client.ptk().kek().as_bytes(),
            ),
            &mut wrapped,
        )
        .unwrap();
        let elements = ApSecurityPolicy::Wpa3.advertisement();
        let group = parse_gtk_key_data(
            plain,
            AnnouncedParameters::Plain {
                rsn_ie: elements.rsne(),
                rsnxe: elements.rsnxe(),
            },
            Some(GroupManagementCipher::BipCmac128),
            &mut software(),
        )
        .unwrap();
        let igtk = group.igtk.unwrap();
        assert_eq!(igtk.packet_number(), BipPacketNumber::ZERO);
        keys.push(*group.gtk.key().as_bytes());
        keys.push(*igtk.key().as_bytes());
        bench.ap.finish();
        bench.steps();
        // The frame that was on its way is the engine's.
        assert_eq!(bench.ended(NOT_SENT), "bss stops");
        bench.stopped();
    }
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 4, "every key is another");
}

/// A source that ends within the start's draws starts nothing: no run is
/// without one of its keys.
#[test]
fn a_run_draws_every_key_or_does_not_start() {
    struct Ends(usize);
    impl RandomSource for Ends {
        fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
            self.0 = self.0.checked_sub(1).ok_or(RandomRefused)?;
            octets.fill(1);
            Ok(())
        }
    }
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.network = profile(wpa3(), CLIENTS);
    // The GTK, the IGTK and the key of the tokens.
    for draws in 0..3 {
        assert_eq!(
            bench
                .ap
                .start(&bench.network, channel(6), INTERVAL, &mut Ends(draws)),
            Err(ApStartRefused::NoRandom)
        );
        assert_eq!(bench.steps(), "");
    }
    bench
        .ap
        .start(&bench.network, channel(6), INTERVAL, &mut Ends(3))
        .unwrap();
    assert_eq!(bench.steps(), "bss starts");
}

/// The client is there: it answers, and nothing of its association changed.
#[test]
fn a_forged_association_request_ends_with_the_client_s_answer() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    let (random, start) = (Random::Next(2), bench.now);
    bench.random = random;
    assert_eq!(
        bench.hear(&client.association()),
        "0: protected query 9252, reply: association 30"
    );
    // 1 024 ms are 1 000 time units.
    assert_eq!(comeback(&bench.frame), 1_000);
    // A response repeats the beacon's RSNXE (IEEE Std 802.11-2024, Tables 9-65 and 9-67).
    let rsnxe = bench.frame.windows(3).filter(|octets| *octets == RSNXE3);
    assert_eq!(rsnxe.count(), 1);
    bench.reply_ended();
    assert_eq!(bench.ended(NotAcknowledged), "");
    // While it runs another request is told the time that is left, rounded
    // up, and starts no other.
    bench.now = start + 1_024 * 100 + 1;
    assert_eq!(bench.hear(&client.association()), "reply: association 30");
    assert_eq!(comeback(&bench.frame), 900);
    bench.reply_ended();
    // It is asked again each 200 ms, by the next identifier.
    for (ordinal, identifier) in [(1, 9253), (2, 9254)] {
        let due = bench.ap.poll_deadline().unwrap();
        assert_eq!(due, at(start + ordinal * 200_000));
        bench.now = due.as_micros();
        // By the engine, which keeps it for a client that sleeps, until the procedure's end.
        assert_eq!(bench.steps(), format!("0: question {identifier}"));
        // One that waits for its end is not asked twice.
        assert_eq!(bench.ap.poll_deadline(), Some(at(start + 1_024_000)));
        bench.question_ended(Delivered);
    }
    // An answer to a Request of another procedure ends nothing.
    let other = client.sa_query(1, 9255);
    assert_eq!(
        bench.take(&other, Integrity::DecryptedAndVerified),
        ApReceived::Dropped(ApDrop::State)
    );
    let answer = client.sa_query(1, 9253);
    assert_eq!(bench.hear(&answer), "");
    assert_eq!(
        bench.ap.poll_deadline(),
        Some(at(start + POLICY.inactivity.get().as_micros()))
    );
    assert_eq!(bench.state(0), "authorized");
    // The next request finds nothing of it.
    assert_eq!(
        bench.hear(&client.association()),
        "0: protected query 12336, reply: association 30"
    );
}

/// Bring the query that `client` lost its association for to an end: it acknowledges each
/// Request and answers none.
fn unanswered(bench: &mut Bench<'_>, client: &mut Client) {
    asked(bench, &client.association(), Delivered);
}

/// Bring the query that `request` starts to an end without an answer, each Request of it ended
/// by `end`.
pub(super) fn asked(bench: &mut Bench<'_>, request: &[u8], end: FrameEnd) {
    let did = bench.hear(request);
    assert!(did.starts_with("0: protected query"), "{did}");
    assert!(did.ends_with("association 30"), "{did}");
    bench.reply_ended();
    bench.ended(end);
    for _ in 0..5 {
        bench.now = bench.ap.poll_deadline().unwrap().as_micros();
        assert!(bench.steps().starts_with("0: question"));
        bench.question_ended(end);
    }
    bench.now = bench.ap.poll_deadline().unwrap().as_micros();
    assert_eq!(bench.steps(), "", "the client is told nothing");
    assert_eq!(bench.state(0), "authorized");
}

/// The client lost its association: nobody answers for it, and the request
/// that comes back is accepted.
#[test]
fn an_unanswered_query_lets_the_request_that_comes_back_through() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    bench.now += 1;
    let start = bench.now;
    unanswered(&mut bench, &mut client);
    assert_eq!(bench.now, start + 1_024_000);
    assert_eq!(client.prove(&mut bench), "sae: commit 126, sae: confirm 0");
    // The request may be forged for all that: the client is told under its old key.
    assert_eq!(
        bench.hear(&client.association()),
        "0: protected disassociation 2, then more"
    );
    // The link, whose key seals that frame, ends behind it.
    assert_eq!(bench.hear(&client.association()), "");
    assert_eq!(
        bench.ended(NotAcknowledged),
        "0: link ended, 0: link made, 0: association 0"
    );
    // It proves the PMK of its last exchange.
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
}

/// The request that comes before the holder of the client's data was asked comes back once
/// more, and goes through then.
#[test]
fn a_request_at_the_query_s_very_end_comes_back_at_once() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    bench.now += 1;
    bench.hear(&client.association());
    bench.reply_ended();
    bench.ended(Delivered);
    bench.now += 1_024_000 - 1;
    // The next Request goes too, and is on its way at the end.
    let did = bench.hear(&client.association());
    assert!(did.starts_with("0: question"), "{did}");
    assert!(did.ends_with("reply: association 30"), "{did}");
    assert_eq!(comeback(&bench.frame), 1);
    for (state, did) in [
        ("authorized", "reply: association 30"),
        ("associating", "0: protected disassociation 2, then more"),
    ] {
        bench.reply_ended();
        bench.now += 1;
        assert_eq!(bench.hear(&client.association()), did);
        assert_eq!(bench.state(0), state);
    }
}

/// A client whose frame was verified while the query ran holds its association, though it
/// answered none of the Requests. One verified before says nothing.
#[test]
fn a_client_verified_while_the_query_ran_is_as_one_that_answered() {
    for (after, did) in [
        (0, "0: protected query"),
        (500_000, "0: protected query"),
        (-1, "0: protected disassociation 2"),
    ] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.now += 1;
        bench.verified = bench.now.checked_add_signed(after).unwrap();
        unanswered(&mut bench, &mut client);
        let now = bench.hear(&client.association());
        assert!(now.starts_with(did), "{after}: {now}");
    }
}

/// What a query without an answer opened shuts by the client's first
/// protected frame, or in time.
#[test]
fn an_unanswered_query_opens_nothing_for_long() {
    for by_time in [true, false] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.now += 1;
        unanswered(&mut bench, &mut client);
        if by_time {
            bench.now += POLICY.association.get().as_micros();
            assert_eq!(bench.ap.poll_deadline(), Some(at(bench.now)));
            assert_eq!(bench.steps(), "");
        } else {
            // An answer that comes late.
            let late = client.sa_query(1, 1);
            bench.take(&late, Integrity::DecryptedAndVerified);
        }
        assert!(
            bench
                .hear(&client.association())
                .ends_with("reply: association 30"),
            "{by_time}"
        );
        assert_eq!(bench.state(0), "authorized");
    }
}

/// A request that comes long behind an unanswered query is not let through by it alone: the holder
/// of the client's data is asked again, and a frame that it verified meanwhile keeps the client. A
/// client that is gone is let through as the request comes back.
#[test]
fn a_late_request_asks_again_whether_the_client_was_heard() {
    for heard in [true, false] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.now += 1;
        unanswered(&mut bench, &mut client);
        if heard {
            // A frame that the data engine takes, and the machine never hears of.
            bench.verified = bench.now + 1;
        }
        bench.now += POLICY.sa_query.timeout.get().as_micros();
        assert_eq!(bench.hear(&client.association()), "reply: association 30");
        assert_eq!(comeback(&bench.frame), 1);
        bench.reply_ended();
        // Told to come back at once, a client does as its own timer ends.
        bench.now += 500_000;
        let did = bench.hear(&client.association());
        if heard {
            // Another query begins.
            assert!(did.starts_with("0: protected query"), "{did}");
        } else {
            assert_eq!(did, "0: protected disassociation 2, then more");
        }
    }
}

#[test]
fn a_query_needs_a_random_number_and_the_refusal_does_not() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    bench.random = Random::Spent;
    let inactivity = bench.ap.poll_deadline();
    assert_eq!(bench.hear(&client.association()), "reply: association 30");
    assert_eq!(comeback(&bench.frame), 1_000);
    assert_eq!(bench.ap.poll_deadline(), inactivity);
}

/// The first Request goes to a client that sleeps too, for the one that asked listens. The next one
/// is the engine's, which keeps it for a client that sleeps, no longer than the query runs. Our
/// Response to the client's own Request goes beside it.
#[test]
fn a_later_request_of_a_query_is_the_engines_to_keep() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    let start = bench.now;
    let did = bench.hear(&client.association());
    assert!(did.starts_with("0: protected query"), "{did}");
    bench.reply_ended();
    bench.ended(NotAcknowledged);
    bench.now += 200_000;
    assert!(bench.steps().starts_with("0: question"));
    assert_eq!(bench.until, Some(at(start + 1_024_000)));
    let request = client.sa_query(0, 9);
    assert_eq!(bench.hear(&request), "0: protected answer 9");
    bench.ended(Delivered);
    // It did not go in its time: the procedure ends as if none had run, and the next one's first
    // Request does not wait for the last one's end, which says nothing of it.
    bench.now = start + 1_024_000;
    assert_eq!(bench.steps(), "");
    let did = bench.hear(&client.association());
    assert!(did.starts_with("0: protected query"), "{did}");
    assert_eq!(bench.question_ended(Delivered), "");
    bench.ended(NotAcknowledged);
    bench.reply_ended();
    bench.now += 1_024_000;
    bench.steps();
    let did = bench.hear(&client.association());
    assert!(did.contains("association 30"), "nobody heard us: {did}");
}

/// Two forged association requests end no association of a client that dozes, however often they
/// come, for it hears nothing: neither the first Request, after which the others wait, nor all of
/// them, where a forged frame said that it listens. So it is with Requests that the port did not
/// send. One that lost its association acknowledges them, answers none, and associates.
#[test]
fn forged_frames_end_no_association_of_a_client_that_did_not_hear_us() {
    for reassociates in [false, true] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.now += 1;
        let mut request = client.association();
        if reassociates {
            request[0] = 0x20;
            // The Current AP Address follows the capabilities and the listen interval.
            request.splice(28..28, AP);
        }
        for _ in 0..3 {
            let start = bench.now;
            let did = bench.hear(&request);
            assert!(did.starts_with("0: protected query"), "{did}");
            assert!(did.ends_with("association 30"), "{did}");
            bench.reply_ended();
            assert_eq!(bench.ended(NotAcknowledged), "");
            for (due, does) in [(200_000, "0: question"), (1_024_000, "")] {
                assert_eq!(bench.ap.poll_deadline(), Some(at(start + due)));
                bench.now = start + due;
                assert!(bench.steps().starts_with(does));
                assert_eq!(bench.state(0), "authorized");
            }
            // The client slept all the while.
            bench.question_ended(NOT_SENT);
        }
        for end in [NotAcknowledged, NOT_SENT] {
            for _ in 0..2 {
                asked(&mut bench, &request, end);
            }
        }
        unanswered(&mut bench, &mut client);
        assert_eq!(
            bench.hear(&request),
            "0: protected disassociation 2, then more"
        );
        assert_eq!(bench.state(0), "associating");
    }
}

/// The time of an association that waits for the end of the last one's farewell runs out: the
/// client is told under its old key.
#[test]
fn an_association_that_ends_beside_the_last_one_s_farewell_is_told_under_its_key() {
    for heard in [false, true] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.now += 1;
        unanswered(&mut bench, &mut client);
        assert_eq!(
            bench.hear(&client.association()),
            "0: protected disassociation 2, then more"
        );
        if heard {
            bench.ap.remove(client.individual()).unwrap();
        } else {
            bench.now += POLICY.association.get().as_micros();
        }
        // The first frame is on its way. The client that came back left, as far as the group's key goes.
        let changed = if heard { "" } else { "the group goes under 2" };
        assert_eq!(bench.steps(), changed);
        assert_eq!(
            bench.ended(NotAcknowledged),
            "0: protected deauthentication 2, then its link's end"
        );
        let cause = if heard {
            "Removed"
        } else {
            "AssociationTimeout"
        };
        assert_eq!(bench.ended(NotAcknowledged), format!("0: left {cause}"));
    }
}

/// A client that came by Open System names a PMKSA the network knows of it,
/// or proves itself by SAE.
#[test]
fn a_cached_pmksa_admits_by_open_system_and_nothing_else_does() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    client.prove(&mut bench);
    bench.ap.remove(client.individual()).unwrap();
    bench.steps();
    bench.ended(Delivered);
    assert_eq!(bench.state(0), "free");
    assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
    bench.ended(Delivered);
    let naming = |pmkid: &[u8; 16]| {
        let mut rsn = RSN3.to_vec();
        rsn[1] = 26 + 16;
        rsn[22] = 1;
        rsn.splice(24..24, pmkid.iter().copied());
        rsn
    };
    for (rsn, status) in [(RSN3.to_vec(), 53), (naming(&[7; 16]), 53)] {
        client.rsn = rsn;
        assert_eq!(
            bench.hear(&client.association()),
            format!("reply: association {status}")
        );
        bench.reply_ended();
    }
    // Another client's PMKSA is not this one's.
    let mut other = Client::wpa3(2);
    other.prove(&mut bench);
    client.rsn = naming(&other.pmkid);
    assert_eq!(bench.hear(&client.association()), "reply: association 53");
    bench.reply_ended();
    client.rsn = naming(&client.pmkid);
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made, 0: association 0"
    );
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
    // One that proved itself is admitted whatever it names.
    other.rsn = naming(&[7; 16]);
    assert_eq!(
        bench.hear(&other.association()),
        "1: link made, 1: association 0"
    );
}

#[test]
fn a_request_without_sae_or_without_protected_management_is_refused() {
    for (at_octet, value) in [(19, 2), (20, 0)] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        client.prove(&mut bench);
        client.rsn[at_octet] = value;
        assert_eq!(bench.hear(&client.association()), "reply: association 40");
        assert_eq!(bench.state(0), "authenticated");
    }
}

/// Hunting and pecking is served to the client that knows no better, and
/// refused to one that says it does.
#[test]
fn a_client_able_of_hash_to_element_does_not_associate_by_hunting_and_pecking() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    client.method = SaePwe::HuntingAndPecking;
    assert_eq!(client.prove(&mut bench), "sae: commit 0, sae: confirm 0");
    assert_eq!(bench.hear(&client.association()), "reply: association 1");
    bench.reply_ended();
    client.rsnxe.clear();
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made, 0: association 0"
    );
}

/// Forged Open System frames take no place of a client that proved itself;
/// another one by SAE takes theirs first, the oldest first.
#[test]
fn a_client_proven_by_sae_gives_way_to_another_one_by_sae_alone() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut proven = [1, 2, 3, 4].map(Client::wpa3);
    let mut forged = [11, 12, 13].map(Client::new);
    let holds = |bench: &Bench<'_>, client: &Client| {
        client_of(&bench.ap.places, client.individual().get()).map(|place| place.get())
    };
    proven[0].prove(&mut bench);
    for (index, client) in forged[..2].iter_mut().enumerate() {
        bench.now += 1;
        bench.hear(&client.authentication());
        bench.end_of(index + 1, Delivered);
    }
    // The oldest of all is the proven one, and it stays.
    bench.now += 1;
    assert_eq!(
        bench.hear(&forged[2].authentication()),
        "1: authentication 0"
    );
    bench.end_of(1, Delivered);
    assert_eq!(holds(&bench, &proven[0]), Some(0));
    for (index, at_place) in [(1, 2), (2, 1)] {
        bench.now += 1;
        proven[index].prove(&mut bench);
        assert_eq!(holds(&bench, &proven[index]), Some(at_place));
    }
    // Only proven ones are left: a forged frame gets nothing.
    bench.now += 1;
    assert_eq!(
        bench.hear(&forged[0].authentication()),
        "reply: authentication 17"
    );
    bench.now += 1;
    proven[3].prove(&mut bench);
    assert_eq!(holds(&bench, &proven[3]), Some(0));
    assert_eq!(holds(&bench, &proven[0]), None);
}

#[test]
fn a_proven_station_without_a_place_is_refused_by_its_confirm_and_leaves_no_pmksa() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa3(), 1);
    let mut resident = Client::wpa3(1);
    bench.admit(&mut resident, 0);
    let mut other = Client::wpa3(2);
    assert_eq!(other.prove(&mut bench), "sae: commit 126, sae: confirm 17");
    assert!(bench.ap.pmksa.of(other.individual()).is_none());
    assert_eq!(bench.state(0), "authorized");
}

/// Bring a WPA3 network to an operation that is on its way.
fn computing(bench: &mut Bench<'_>) -> Computed {
    bench.curve = CurveEngine::Holds(Vec::new());
    let (_, frame) = Client::wpa3(1).commit();
    assert_eq!(bench.hear(&frame), "compute");
    let CurveEngine::Holds(held) = &mut bench.curve else {
        panic!("the engine holds");
    };
    held.pop().unwrap()
}

/// Neither a stop nor the port's end waits for the operation: the network is down, and may be another. The
/// permits wait for the right that its answer brings.
#[test]
fn the_permits_wait_for_the_operation_that_is_on_its_way_and_a_stop_does_not() {
    for by_word in [true, false] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let completion = computing(&mut bench);
        let did = if by_word {
            bench.ap.stop().unwrap();
            stops(&mut bench)
        } else {
            bench.ap.finish();
            bench.steps()
        };
        assert_eq!(did, "bss stops");
        assert_eq!(bench.stopped(), "stopped");
        assert!(bench.ap.give().is_none(), "the right is out");
        bench.ap.computed(
            completion,
            at(1),
            ApLent {
                engines: &mut software(),
                random: &mut bench.random,
            },
        );
        assert_eq!(bench.steps(), "");
        assert_eq!(bench.ap.sae_counts(), SaeCounts::default());
        assert!(bench.ap.give().is_some());
    }
}

/// An answer that outlives its run may meet another network, and says nothing to it.
#[test]
fn a_finished_run_leaves_its_operation_to_the_engine() {
    for security in [wpa3, || ApSecurity::Open] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let completion = computing(&mut bench);
        bench.ap.finish();
        assert_eq!(bench.steps(), "bss stops");
        assert_eq!(bench.stopped(), "stopped");
        bench.network = profile(security(), CLIENTS);
        bench.start();
        // One operation of an asker at a time: the next one waits for it.
        let (_, frame) = Client::wpa3(2).commit();
        assert_eq!(bench.hear(&frame), "");
        bench.ap.computed(
            completion,
            at(1),
            ApLent {
                engines: &mut software(),
                random: &mut bench.random,
            },
        );
        let expected = if matches!(security(), ApSecurity::Open) {
            ""
        } else {
            "compute"
        };
        assert_eq!(bench.steps(), expected);
        assert_eq!(bench.ap.sae_counts(), SaeCounts::default());
    }
}

/// The machine says its Commit when the keys are there: a station that
/// answers it in the same moment is authenticated, and nothing it says before
/// is lost, since it has nothing to answer.
#[test]
fn our_commit_goes_after_the_last_operation() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    bench.curve = CurveEngine::Holds(Vec::new());
    let mut client = Client::wpa3(1);
    let (commit, frame) = client.commit();
    let mut did = bench.hear(&frame);
    for _ in 0..6 {
        assert_eq!(did, "compute");
        let CurveEngine::Holds(held) = &mut bench.curve else {
            panic!("the engine holds");
        };
        let completion = held.pop().unwrap();
        bench.ap.computed(
            completion,
            at(1),
            ApLent {
                engines: &mut software(),
                random: &mut bench.random,
            },
        );
        did = bench.steps();
    }
    assert_eq!(did, "sae: commit 126");
    let keys = client.keys(commit, &bench.frame);
    let confirm = client.sae(2, 0, &keys.own_confirm(1, &mut software()).done());
    assert_eq!(
        bench.take(&confirm, Integrity::Unverified),
        ApReceived::Taken
    );
    bench.sae_ended();
    assert_eq!(bench.steps(), "sae: confirm 0");
    assert_eq!(bench.state(0), "authenticated");
}

/// A station begins anew behind our Commit and answers its first copy while the keys with its new one are computed. Its
/// Confirm accepts it as they are there: our Confirm goes, it has its place and may associate. A Confirm of anybody's
/// in the place of its own leaves the exchange as if none had come.
#[test]
fn a_confirm_before_the_keys_accepts_a_station_that_began_anew() {
    for forged in [false, true] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        let (_, first) = client.commit();
        assert_eq!(bench.hear(&first), "sae: commit 126");
        let ours = bench.frame.clone();
        bench.sae_ended();
        bench.curve = CurveEngine::Holds(Vec::new());
        let (commit, second) = client.commit();
        assert_eq!(bench.hear(&second), "compute");
        let keys = client.keys(commit, &ours);
        let confirm = client.sae(2, 0, &keys.own_confirm(1, &mut software()).done());
        let word = if forged {
            client.sae(2, 0, &[0; 34])
        } else {
            confirm.clone()
        };
        assert_eq!(bench.hear(&confirm), "");
        assert_eq!(bench.hear(&word), "");
        let mut did = "compute".to_string();
        while did == "compute" {
            let CurveEngine::Holds(held) = &mut bench.curve else {
                panic!("the engine holds");
            };
            let completion = held.pop().unwrap();
            bench.ap.computed(
                completion,
                at(1),
                ApLent {
                    engines: &mut software(),
                    random: &mut bench.random,
                },
            );
            did = bench.steps();
        }
        if forged {
            assert_eq!(did, "sae: commit 126", "as if none had come");
            assert_eq!(bench.state(0), "free");
            assert_eq!(bench.ap.sae_counts().wrong_confirms, 1);
            bench.sae_ended();
            assert_eq!(bench.hear(&confirm), "sae: confirm 0", "its own comes last");
        } else {
            assert_eq!(did, "sae: confirm 0");
        }
        assert_eq!(
            keys.verify_peer_confirm(&bench.frame[30..], &mut software()),
            Ok(1)
        );
        assert_eq!(bench.state(0), "authenticated");
        let shared = bench.ap.pmksa.of(client.individual()).unwrap();
        assert_eq!(shared.pmkid(), keys.pmkid());
    }
}

/// No secret of a client outlives the run, by either end of it.
#[test]
fn the_pmks_of_a_run_end_with_it() {
    for stops in [true, false] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        assert!(bench.ap.pmksa.of(client.individual()).is_some());
        if stops {
            bench.ap.stop().unwrap();
        } else {
            bench.ap.finish();
        }
        assert!(bench.ap.pmksa.of(client.individual()).is_none());
    }
}

/// A random source that gives nothing ends an exchange, and the count says
/// whose fault it was.
#[test]
fn a_commit_without_random_numbers_is_counted_as_ours() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    bench.random = Random::Spent;
    let (_, frame) = Client::wpa3(1).commit();
    assert_eq!(bench.hear(&frame), "sae: commit 1");
    assert_eq!(bench.ap.sae_counts().no_random, 1);
}

/// One frame of the exchanges is out at a time, across a run's end too.
#[test]
fn a_frame_of_an_exchange_is_awaited_before_the_next_one() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let [(_, first), (_, second)] = [1, 2].map(|last| Client::wpa3(last).commit());
    assert_eq!(bench.hear(&first), "sae: commit 126");
    assert_eq!(bench.hear(&second), "");
    bench.ap.stop().unwrap();
    assert_eq!(stops(&mut bench), "");
    bench.sae_ended();
    assert_eq!(bench.steps(), "bss stops");
}
