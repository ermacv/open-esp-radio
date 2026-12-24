//! A WPA3 network: who is admitted, by which proof, and who can end an
//! association. The table's rows are the ones a WPA2 network has not.

use super::table::check_on;
use super::*;
use ApFrameEnd::{Acknowledged, NotSent, Unacknowledged};
use oer_protocols_ieee80211_core_security_rsn::frames::parse_gtk_key_data;
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;

/// [`check_on`] a WPA3 network.
fn check(input: &str, expected: [&str; 8], run: impl Fn(&mut Bench<'_>, &mut Client) -> String) {
    check_on(wpa3, Client::wpa3, input, expected, run);
}

fn serving(place: &mut MaybeUninit<Ap>) -> Bench<'_> {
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
    check(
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
    let until = bench.ap.places[0].deadline();
    bench.now = 1_000;
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    // Nor does it hold the place longer.
    assert_eq!(bench.ap.places[0].deadline(), until);
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made Ccmp, 0: association 0"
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
            "0: link made Ccmp, 0: association 0 -> associating",
            "0: link ended, 0: link made Ccmp",
            "0: link ended, 0: link made Ccmp, 0: association 0 -> associating",
            "0: link ended -> associating",
            "0: link ended, 0: remove key -> associating",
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
        let keyed = matches!(bench.state(0), "keying" | "m3" | "authorized");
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
                "0: link ended -> leaving",
                "0: link ended, 0: remove key -> leaving",
                "0: link ended, 0: remove key -> leaving",
                "=",
            ],
            |bench, client| {
                known(client);
                let frame = client.protected(subtype, &[3, 0]);
                bench.hear(&frame)
            },
        );
        for integrity in [Integrity::Unverified, Integrity::DecryptedAndVerified] {
            check("a forged end", ["="; 8], |bench, client| {
                known(client);
                let mut frame = client.protected(subtype, &[3, 0]);
                frame[33] ^= 1;
                let received = bench.take(&frame, integrity);
                assert_eq!(received, ApReceived::Dropped(ApDrop::Unverified));
                bench.steps()
            });
        }
        check("an end under another key", ["="; 8], |bench, client| {
            known(client);
            client.pmk = Pmk::from_bytes([1; 32]);
            let frame = client.protected(subtype, &[3, 0]);
            bench.hear(&frame)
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

/// A replay of a verified frame, and a frame of a number behind it, are
/// dropped, across the handshake's end too.
#[test]
fn a_replayed_frame_is_dropped() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    super::table::bring(&mut bench, &mut client, "m3");
    let unverified = ApReceived::Dropped(ApDrop::Unverified);
    // It verifies and asks nothing that is served yet.
    let early = client.sa_query(0, 1);
    assert_eq!(
        bench.take(&early, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::State)
    );
    bench.hear(&client.message4());
    assert_eq!(bench.take(&early, Integrity::Unverified), unverified);
    let frame = client.sa_query(0, 2);
    assert_eq!(bench.hear(&frame), "0: protected answer 2");
    bench.ended(Acknowledged);
    for replay in [frame, client.protected_at(1, 12, &[3, 0])] {
        assert_eq!(bench.take(&replay, Integrity::Unverified), unverified);
    }
    assert_eq!(bench.steps(), "");
    // A longer one than is opened is dropped too.
    let long = client.protected(12, &[3; 80]);
    assert_eq!(bench.take(&long, Integrity::Unverified), unverified);
    assert_eq!(bench.state(0), "authorized");
}

#[test]
fn a_client_that_is_ended_is_told_under_its_key_from_its_installation_on() {
    let open = "0: link ended, 0: deauthentication 2 -> leaving";
    let protected = "0: protected deauthentication 2 -> leaving";
    check(
        "remove",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            "0: link ended -> leaving",
            open,
            open,
            protected,
            protected,
            "=",
        ],
        |bench, client| {
            let _present = bench.ap.remove(client.individual());
            bench.steps()
        },
    );
    let open = "0: link ended, 0: disassociation 2 -> leaving";
    let protected = "0: protected disassociation 2 -> leaving";
    check(
        "stop",
        [
            "remove group key",
            "0: deauthentication 2 -> leaving",
            "0: link ended -> leaving",
            open,
            open,
            protected,
            protected,
            "=",
        ],
        |bench, _| {
            bench.ap.stop().unwrap();
            bench.steps()
        },
    );
    check(
        "the next deadline",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            "0: link ended -> leaving",
            "0: m1 #2",
            "=",
            "0: m3 #3",
            "0: protected disassociation 4 -> leaving",
            "=",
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

/// The link numbers the frames of the leave: it ends after the last of them,
/// and its key after it.
#[test]
fn a_protected_leave_keeps_its_link_until_the_last_frame_is_out() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let mut client = Client::wpa3(1);
    bench.admit(&mut client, 0);
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "0: protected disassociation 2");
    assert_eq!(bench.ended(NotSent), "0: protected deauthentication 2");
    assert_eq!(bench.steps(), "");
    assert_eq!(bench.ended(Unacknowledged), "0: link ended, 0: remove key");
    assert_eq!(bench.key_ended(0), "0: left Stopped, remove group key");
    bench.ap.group_key_ended();
    assert_eq!(bench.steps(), "stopped");
}

/// Message 1 names the PMK, Message 3 carries the network's RSNXE and both
/// group keys, and another run has others.
#[test]
fn a_handshake_carries_the_network_s_elements_and_both_group_keys_of_its_run() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.ap.set_profile(&profile(wpa3(), CLIENTS)).unwrap();
    let mut keys = Vec::new();
    for _ in 0..2 {
        bench.ap.start(&mut bench.random).unwrap();
        bench.steps();
        bench.ap.group_key_ended();
        bench.steps();
        let mut client = Client::wpa3(1);
        client.prove(&mut bench);
        bench.hear(&client.association());
        assert_eq!(bench.ended(Acknowledged), "0: m1 #1");
        let named = message(&bench.frame);
        let mut kde = vec![0xdd, 20, 0x00, 0x0f, 0xac, 4];
        kde.extend_from_slice(&client.pmkid);
        assert_eq!(named.key_frame().unwrap().key_data(), kde);
        client.learn(&bench.frame);
        bench.ended(Acknowledged);
        bench.hear(&client.message2());
        assert_eq!(bench.key_ended(0), "0: m3 #2");
        let frame = message(&bench.frame);
        let mut wrapped = frame.key_frame().unwrap().key_data().to_vec();
        let plain = oer_portable_crypto_modes::rfc3394::unwrap(
            &mut SoftwareAes128,
            &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(
                client.ptk().kek().as_bytes(),
            ),
            &mut wrapped,
        )
        .unwrap();
        let elements = ApSecurityPolicy::Wpa3Personal.advertisement();
        let group = parse_gtk_key_data(
            plain,
            elements.rsne(),
            elements.rsnxe(),
            Some(GroupManagementCipher::BipCmac128),
        )
        .unwrap();
        let igtk = group.igtk.unwrap();
        assert_eq!(igtk.packet_number(), [0; 6]);
        keys.push(*group.gtk.key().as_bytes());
        keys.push(*igtk.key().as_bytes());
        bench.ap.finish();
        bench.steps();
        // The frame that was on its way is the port's.
        bench.ended(NotSent);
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
    bench.ap.set_profile(&profile(wpa3(), CLIENTS)).unwrap();
    // The GTK, the IGTK and the key of the tokens.
    for draws in 0..3 {
        assert_eq!(
            bench.ap.start(&mut Ends(draws)),
            Err(ApStartRefused::NoRandom)
        );
        assert_eq!(bench.steps(), "");
    }
    bench.ap.start(&mut Ends(3)).unwrap();
    assert_eq!(bench.steps(), "install group key");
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
    // A response repeats the beacon's RSNXE (IEEE Std 802.11-2020, Tables 9-35 and 9-37).
    let rsnxe = bench.frame.windows(3).filter(|octets| *octets == RSNXE3);
    assert_eq!(rsnxe.count(), 1);
    bench.reply_ended();
    assert_eq!(bench.ended(Unacknowledged), "");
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
        assert_eq!(bench.steps(), format!("0: protected query {identifier}"));
        // One that waits for its end is not asked twice.
        assert_eq!(bench.ap.poll_deadline(), Some(at(start + 1_024_000)));
        bench.ended(Acknowledged);
    }
    // An answer to a Request of another procedure ends nothing.
    let other = client.sa_query(1, 9255);
    assert_eq!(
        bench.take(&other, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::State)
    );
    let answer = client.sa_query(1, 9253);
    assert_eq!(bench.hear(&answer), "");
    assert_eq!(
        bench.ap.poll_deadline(),
        Some(at(start + POLICY.inactivity.as_micros()))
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
    asked(bench, &client.association(), Acknowledged);
}

/// Bring the query that `request` starts to an end without an answer, each Request of it ended
/// by `end`.
fn asked(bench: &mut Bench<'_>, request: &[u8], end: ApFrameEnd) {
    let did = bench.hear(request);
    assert!(did.starts_with("0: protected query"), "{did}");
    assert!(did.ends_with("association 30"), "{did}");
    bench.reply_ended();
    bench.ended(end);
    for _ in 0..5 {
        bench.now = bench.ap.poll_deadline().unwrap().as_micros();
        assert!(bench.steps().starts_with("0: protected query"));
        bench.ended(end);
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
        "0: protected disassociation 2"
    );
    assert_eq!(
        bench.number,
        ApFrameNumber::Link(FrameProtection::Protected)
    );
    // The link, which numbers that frame, ends behind it.
    assert_eq!(bench.hear(&client.association()), "");
    assert_eq!(bench.ended(Unacknowledged), "0: link ended, 0: remove key");
    assert_eq!(bench.key_ended(0), "0: link made Ccmp, 0: association 0");
    // It proves the PMK of its last exchange.
    bench.ended(Acknowledged);
    client.learn(&bench.frame);
    bench.ended(Acknowledged);
    assert_eq!(bench.hear(&client.message2()), "0: install key");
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
    bench.ended(Acknowledged);
    bench.now += 1_024_000 - 1;
    // The next Request goes too, and is on its way at the end.
    let did = bench.hear(&client.association());
    assert!(did.starts_with("0: protected query"), "{did}");
    assert!(did.ends_with("reply: association 30"), "{did}");
    assert_eq!(comeback(&bench.frame), 1);
    for (state, did) in [("authorized", "reply: association 30"), ("associating", "")] {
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
            bench.now += POLICY.association.as_micros();
            assert_eq!(bench.ap.poll_deadline(), Some(at(bench.now)));
            assert_eq!(bench.steps(), "");
        } else {
            // An answer that comes late.
            let late = client.sa_query(1, 1);
            bench.take(&late, Integrity::Unverified);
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

/// The first Request goes to a client that sleeps too, for the one that asked listens. The next
/// one waits: its bit is in the TIM, and it goes when the client polls for it or wakes.
#[test]
fn a_query_waits_for_a_client_that_sleeps() {
    for polls in [true, false] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let mut client = Client::wpa3(1);
        bench.admit(&mut client, 0);
        bench.ap.tsf_started(at(bench.now));
        bench.steps();
        bench.sleeps(0);
        assert_eq!(
            bench.ap.polled(place(0), AssociationId::of_place(0)),
            ApPolled::Holder
        );
        // Of another identifier than its own, a poll is nobody's.
        assert_eq!(
            bench.ap.polled(place(0), AssociationId::of_place(1)),
            ApPolled::NotIts
        );
        let did = bench.hear(&client.association());
        assert!(did.starts_with("0: protected query"), "{did}");
        bench.ended(Unacknowledged);
        bench.now += 200_000;
        assert_eq!(bench.steps(), "", "the next one waits");
        // Our Response to its own does not wait.
        let request = client.sa_query(0, 9);
        assert_eq!(bench.hear(&request), "0: protected answer 9");
        bench.ended(Acknowledged);
        bench
            .ap
            .frame_ended(ApTxTag::Beacon, NotSent, at(bench.now));
        bench.now = bench.ap.poll_deadline().unwrap().as_micros();
        assert_eq!(bench.steps(), "beacon");
        let tim = bench
            .frame
            .windows(2)
            .position(|element| element == [5, 4])
            .unwrap();
        // The client's association identifier is 1.
        assert_eq!(bench.frame[tim + 5], 0b10);
        if polls {
            assert_eq!(
                bench.ap.polled(place(0), AssociationId::of_place(0)),
                ApPolled::Machine
            );
            assert!(bench.steps().starts_with("0: protected query"));
            assert_eq!(
                bench.ap.polled(place(0), AssociationId::of_place(0)),
                ApPolled::Holder
            );
        } else {
            bench.wakes(0);
            let did = bench.steps();
            assert!(did.contains("0: protected query"), "{did}");
        }
    }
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
        bench.sleeps(0);
        for _ in 0..3 {
            let start = bench.now;
            let did = bench.hear(&request);
            assert!(did.starts_with("0: protected query"), "{did}");
            assert!(did.ends_with("association 30"), "{did}");
            bench.reply_ended();
            assert_eq!(bench.ended(Unacknowledged), "");
            for due in [start + 200_000, start + 1_024_000] {
                assert_eq!(bench.ap.poll_deadline(), Some(at(due)));
                bench.now = due;
                assert_eq!(bench.steps(), "");
                assert_eq!(bench.state(0), "authorized");
            }
        }
        bench.wakes(0);
        for end in [Unacknowledged, NotSent] {
            for _ in 0..2 {
                asked(&mut bench, &request, end);
            }
        }
        unanswered(&mut bench, &mut client);
        assert_eq!(bench.hear(&request), "0: protected disassociation 2");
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
            "0: protected disassociation 2"
        );
        if heard {
            bench.ap.remove(client.individual()).unwrap();
        } else {
            bench.now += POLICY.association.as_micros();
        }
        assert_eq!(bench.steps(), "", "the first frame is on its way");
        assert_eq!(
            bench.ended(Unacknowledged),
            "0: protected deauthentication 2"
        );
        assert_eq!(bench.ended(Unacknowledged), "0: link ended, 0: remove key");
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
    bench.ended(Acknowledged);
    assert_eq!(bench.state(0), "free");
    assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
    bench.ended(Acknowledged);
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
        "0: link made Ccmp, 0: association 0"
    );
    bench.ended(Acknowledged);
    client.learn(&bench.frame);
    bench.ended(Acknowledged);
    assert_eq!(bench.hear(&client.message2()), "0: install key");
    // One that proved itself is admitted whatever it names.
    other.rsn = naming(&[7; 16]);
    assert_eq!(
        bench.hear(&other.association()),
        "1: link made Ccmp, 1: association 0"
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
        "0: link made Ccmp, 0: association 0"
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
        bench.end_of(index + 1, Acknowledged);
    }
    // The oldest of all is the proven one, and it stays.
    bench.now += 1;
    assert_eq!(
        bench.hear(&forged[2].authentication()),
        "1: authentication 0"
    );
    bench.end_of(1, Acknowledged);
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
fn computing(bench: &mut Bench<'_>) -> Completion<ResponderAsker> {
    bench.curve = CurveEngine::Holds(Vec::new());
    let (_, frame) = Client::wpa3(1).commit();
    assert_eq!(bench.hear(&frame), "compute");
    let CurveEngine::Holds(held) = &mut bench.curve else {
        panic!("the engine holds");
    };
    held.pop().unwrap()
}

#[test]
fn a_stop_waits_for_the_operation_that_is_on_its_way() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = serving(&mut slot);
    let completion = computing(&mut bench);
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "", "neither the key nor the end");
    bench.ap.computed(completion, at(1), &mut bench.random);
    assert_eq!(bench.steps(), "remove group key");
    bench.ap.group_key_ended();
    assert_eq!(bench.steps(), "stopped");
    assert_eq!(bench.ap.sae_counts(), SaeCounts::default());
}

/// `finish` does not wait: the operation is the curve engine's. Its answer
/// may meet another network, and says nothing to it.
#[test]
fn a_finished_run_leaves_its_operation_to_the_engine() {
    for security in [wpa3, || ApSecurity::Open] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = serving(&mut slot);
        let completion = computing(&mut bench);
        bench.ap.finish();
        assert_eq!(bench.steps(), "stopped");
        bench.ap.set_profile(&profile(security(), CLIENTS)).unwrap();
        bench.ap.start(&mut bench.random).unwrap();
        bench.steps();
        bench.ap.group_key_ended();
        bench.steps();
        // One operation of an asker at a time: the next one waits for it.
        let (_, frame) = Client::wpa3(2).commit();
        assert_eq!(bench.hear(&frame), "");
        bench.ap.computed(completion, at(1), &mut bench.random);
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
        bench.ap.computed(completion, at(1), &mut bench.random);
        did = bench.steps();
    }
    assert_eq!(did, "sae: commit 126");
    let keys = client.keys(commit, &bench.frame);
    let confirm = client.sae(2, 0, &keys.own_confirm(1));
    assert_eq!(
        bench.take(&confirm, Integrity::Unverified),
        ApReceived::Taken
    );
    bench.sae_ended();
    assert_eq!(bench.steps(), "sae: confirm 0");
    assert_eq!(bench.state(0), "authenticated");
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
    assert_eq!(bench.steps(), "");
    bench.sae_ended();
    assert_eq!(bench.steps(), "remove group key");
}
