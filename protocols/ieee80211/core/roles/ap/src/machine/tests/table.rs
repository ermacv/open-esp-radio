//! Every input against every state of a client: the table of the design, in
//! the test's own words. Each cell runs on a fresh access point, whose client
//! was brought to the state through the public inputs.

use super::*;
use oer_protocols_ieee80211_wire::data::PeerQos;

/// The states, in the tables' order.
const STATES: [&str; 8] = [
    "free",
    "authenticated",
    "associating",
    "m1",
    "keying",
    "m3",
    "authorized",
    "leaving",
];

/// Bring `client` to `state` in place 0. In `associating`, `keying` and
/// `leaving` the frame or the key's write is on its way; in the others
/// nothing is.
pub(super) fn bring(bench: &mut Bench<'_>, client: &mut Client, state: &str) {
    use ApFrameEnd::Acknowledged;
    let position = STATES.iter().position(|name| *name == state).unwrap();
    let last = position.min(6);
    if last >= 1 {
        if client.akm == Akm::Sae {
            assert_eq!(client.prove(bench), "sae: commit 126, sae: confirm 0");
        } else {
            assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
            assert_eq!(bench.ended(Acknowledged), "");
        }
    }
    if last >= 2 {
        assert_eq!(
            bench.hear(&client.association()),
            "0: link made Ccmp, 0: association 0"
        );
    }
    if last >= 3 {
        assert_eq!(bench.ended(Acknowledged), "0: m1 #1");
        client.learn(&bench.frame);
        assert_eq!(bench.ended(Acknowledged), "");
    }
    if last >= 4 {
        assert_eq!(bench.hear(&client.message2()), "0: install key");
    }
    if last >= 5 {
        assert_eq!(bench.key_ended(0), "0: m3 #2");
        assert_eq!(bench.ended(Acknowledged), "");
    }
    if last >= 6 {
        assert_eq!(
            bench.hear(&client.message4()),
            "0: link Carrying, 0: joined"
        );
    }
    if position == 7 {
        bench.ap.remove(client.individual()).unwrap();
        assert_eq!(
            bench.steps(),
            if client.akm == Akm::Sae {
                "0: protected deauthentication 2"
            } else {
                "0: link ended, 0: deauthentication 2"
            }
        );
    }
    assert_eq!(bench.state(0), state);
}

/// Run `input` in each state of a client of a WPA2 network: what the machine
/// did and where the client is then. `=` is nothing done and the state kept.
fn check(input: &str, expected: [&str; 8], run: impl Fn(&mut Bench<'_>, &mut Client) -> String) {
    check_on(wpa2, Client::new, input, expected, run);
}

/// The same of the `client` of a network of `security`.
pub(super) fn check_on(
    security: impl Fn() -> ApSecurity,
    client: impl Fn(u8) -> Client,
    input: &str,
    expected: [&str; 8],
    run: impl Fn(&mut Bench<'_>, &mut Client) -> String,
) {
    let mut wrong = Vec::new();
    for (state, expected) in STATES.into_iter().zip(expected) {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, security(), CLIENTS);
        let mut client = client(1);
        bring(&mut bench, &mut client, state);
        let did = run(&mut bench, &mut client);
        let after = bench.state(0);
        let got = match (did.is_empty(), after == state) {
            (true, true) => "=".to_string(),
            (true, false) => format!("-> {after}"),
            (false, true) => did,
            (false, false) => format!("{did} -> {after}"),
        };
        if got != expected {
            wrong.push(format!(
                "{input} in {state}:\n  got  {got}\n  want {expected}"
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The nonce a Message 2 and a Message 4 need in a state that heard no
/// Message 1.
pub(super) fn known(client: &mut Client) {
    client.anonce.get_or_insert(Nonce::new([9; 32]));
}

#[test]
fn authentication_changes_no_associated_client() {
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
}

#[test]
fn an_association_request_begins_the_association_anew_in_every_state() {
    for (kind, response) in [(0, "association"), (2, "reassociation")] {
        let first = format!("0: link made Ccmp, 0: {response} 0 -> associating");
        let again = format!("0: link ended, {first}");
        check(
            response,
            [
                "reply: deauthentication 9",
                &first,
                // The response is out: the new one waits for its end.
                "0: link ended, 0: link made Ccmp",
                &again,
                // The key's write is out: its end comes first.
                "0: link ended -> associating",
                "0: link ended, 0: remove key -> associating",
                "0: link ended, 0: remove key -> associating",
                "=",
            ],
            |bench, client| {
                let request = if kind == 0 {
                    client.association()
                } else {
                    client.reassociation()
                };
                bench.hear(&request)
            },
        );
    }
}

/// The response tells WMM's parameters to a client that asked with WMM's
/// element, whether it accepts or refuses, and to no other.
#[test]
fn the_response_has_wmms_parameters_when_the_request_had_its_element() {
    const INFORMATION: [u8; 9] = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
    const PARAMETERS: [u8; 7] = [221, 24, 0, 0x50, 0xf2, 2, 1];
    for (rsn, did) in [
        (&RSN[..], "0: link made Ccmp, 0: association 0"),
        (&[], "reply: association 40"),
    ] {
        for (asked, told) in [(&[][..], 0), (&INFORMATION, 1)] {
            let mut slot = MaybeUninit::uninit();
            let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
            let mut client = Client::new(1);
            bring(&mut bench, &mut client, "authenticated");
            let elements = Client::elements(&[rsn, asked].concat());
            assert_eq!(bench.hear(&client.association_with(&elements)), did);
            let parameters = bench
                .frame
                .windows(7)
                .filter(|octets| *octets == PARAMETERS);
            assert_eq!(parameters.count(), told, "{did}, {asked:?}");
        }
    }
}

/// A client's data has QoS framing if its request had WMM's element, with HT
/// or without. (Its link says so to the engine, which gives a link without
/// QoS no agreement.)
#[test]
fn a_clients_link_has_qos_when_its_request_had_wmms_element() {
    const INFORMATION: [u8; 9] = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
    let channel =
        oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let ht = oer_protocols_ieee80211_wire::ht::ht_capability_ie(ADVERTISEMENT.ht, channel);
    for (ht, wmm, qos) in [
        (&ht[..], &INFORMATION[..], PeerQos::Qos),
        (&ht, &[], PeerQos::NonQos),
        (&[], &INFORMATION, PeerQos::Qos),
        (&[], &[], PeerQos::NonQos),
    ] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
        let mut client = Client::new(1);
        bring(&mut bench, &mut client, "authenticated");
        let elements = Client::elements(&[&RSN[..], ht, wmm].concat());
        assert_eq!(
            bench.hear(&client.association_with(&elements)),
            "0: link made Ccmp, 0: association 0"
        );
        let facts = bench.made.expect("its link was made");
        assert_eq!(facts.qos, qos);
        assert_eq!(matches!(facts.format, ClientFormat::Ht(_)), !ht.is_empty());
    }
}

/// A refused request's answer in each state.
const fn refused(status: &'static str) -> [&'static str; 8] {
    [
        "reply: deauthentication 9",
        status,
        status,
        status,
        status,
        status,
        status,
        "=",
    ]
}

#[test]
fn a_refused_association_request_leaves_the_client_as_it_is() {
    check(
        "association without RSN",
        refused("reply: association 40"),
        |bench, client| {
            let request = client.association_with(&Client::elements(&[]));
            bench.hear(&request)
        },
    );
    check(
        "association without a common rate",
        refused("reply: association 18"),
        |bench, client| {
            let mut elements = vec![0, 0, 1, 1, 0x7f];
            elements.extend_from_slice(&RSN);
            let request = client.association_with(&elements);
            bench.hear(&request)
        },
    );
    check(
        "association without a nonce",
        refused("reply: association 17"),
        |bench, client| {
            bench.random = Random::Spent;
            bench.hear(&client.association())
        },
    );
}

#[test]
fn a_client_that_leaves_is_told_nothing_and_its_key_comes_off() {
    let expected = [
        "=",
        "-> free",
        // Its response is out: its end comes first.
        "0: link ended -> leaving",
        "0: link ended, 0: left Departed -> free",
        "0: link ended -> leaving",
        "0: link ended, 0: remove key -> leaving",
        "0: link ended, 0: remove key -> leaving",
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
        bench.hear(&frame)
    });
}

#[test]
fn a_management_frame_that_says_it_is_protected_changes_nothing() {
    for (subtype, integrity) in [
        (12, Integrity::Unverified),
        (10, Integrity::Unverified),
        (12, Integrity::DecryptedAndVerified),
    ] {
        check("a protected end", ["="; 8], |bench, client| {
            let mut frame = client.management(subtype, &[1, 0, 0, 0x20, 0, 0, 0, 0, 3, 0]);
            frame[1] |= 0x40;
            let received = bench.take(&frame, integrity);
            assert_eq!(received, ApReceived::Dropped(ApDrop::Unverified));
            bench.steps()
        });
    }
}

#[test]
fn a_retransmission_of_the_last_management_frame_is_dropped() {
    check("a repeated frame", ["="; 8], |bench, client| {
        // The sender of nothing yet has no last frame.
        if client.sequence == 0 {
            return String::new();
        }
        client.sequence -= 1;
        let mut frame = client.association();
        frame[1] |= 0x08;
        let received = bench.take(&frame, Integrity::Unverified);
        assert_eq!(received, ApReceived::Dropped(ApDrop::Duplicate));
        bench.steps()
    });
}

#[test]
fn message2_is_taken_while_message1_is_awaited_alone() {
    let taken = "0: install key -> keying";
    check(
        "message 2",
        ["=", "=", "=", taken, "=", "=", "=", "="],
        |bench, client| {
            known(client);
            bench.hear(&client.message2())
        },
    );
    check(
        "a message 2 with octets behind it",
        ["=", "=", "=", taken, "=", "=", "=", "="],
        |bench, client| {
            known(client);
            bench.hear(&padded(client.message2()))
        },
    );
    check("a forged message 2", ["="; 8], |bench, client| {
        known(client);
        bench.hear(&forged(client.message2()))
    });
    check(
        "a message 2 of another passphrase",
        ["="; 8],
        |bench, client| {
            known(client);
            client.pmk = Pmk::from_bytes([0x44; 32]);
            bench.hear(&client.message2())
        },
    );
    let ended = "0: link ended, 0: deauthentication 2 -> leaving";
    check(
        "a message 2 of other elements",
        ["=", "=", "=", ended, "=", "=", "=", "="],
        |bench, client| {
            known(client);
            let mut other = RSN;
            other[20] = 0x80;
            bench.hear(&client.message2_naming(&other))
        },
    );
}

/// `frame` with octets behind its packet, more than an EAPOL buffer has room
/// for: they are ignored (IEEE Std 802.1X-2020, 11.4).
fn padded(mut frame: Vec<u8>) -> Vec<u8> {
    frame.extend([0xa5; 450]);
    frame
}

/// `client`'s first Message 4 as a protected frame, decrypted by the port.
fn protected_message4(client: &Client) -> Vec<u8> {
    let open = client.message4();
    let mut frame = open[..24].to_vec();
    frame[1] |= 0x40;
    frame.extend_from_slice(&[1, 0, 0, 0x20, 0, 0, 0, 0]);
    frame.extend_from_slice(&open[24..]);
    frame
}

#[test]
fn message4_opens_the_port_only_after_message3() {
    let opened = "0: link Carrying, 0: joined -> authorized";
    let expected = ["=", "=", "=", "=", "=", opened, "=", "="];
    check("message 4", expected, |bench, client| {
        known(client);
        bench.hear(&client.message4())
    });
    check(
        "a message 4 with octets behind it",
        expected,
        |bench, client| {
            known(client);
            bench.hear(&padded(client.message4()))
        },
    );
    check("a protected message 4", expected, |bench, client| {
        known(client);
        bench.take(&protected_message4(client), Integrity::DecryptedAndVerified);
        bench.steps()
    });
    check("a forged message 4", ["="; 8], |bench, client| {
        known(client);
        bench.hear(&forged(client.message4()))
    });
    check("an unverified message 4", ["="; 8], |bench, client| {
        known(client);
        let received = bench.take(&protected_message4(client), Integrity::Unverified);
        assert_eq!(received, ApReceived::Dropped(ApDrop::Unverified));
        bench.steps()
    });
}

#[test]
fn eapol_that_is_no_answer_and_data_change_nothing() {
    for (ether_type, payload) in [
        (EtherType::EAPOL, &[1, 3, 0, 0][..]),
        (EtherType::EAPOL, &[2, 1, 0, 0]),
        (EtherType::IPV4, &[0x45, 0]),
    ] {
        check("other data", ["="; 8], |bench, client| {
            bench.hear(&client.data(ether_type, payload))
        });
    }
}

/// In the states without a frame out no end can come; the machine keeps its
/// state all the same.
#[test]
fn the_end_of_the_frame_that_is_out_moves_the_state_it_was_sent_in() {
    check(
        "an acknowledged end",
        [
            "=",
            "=",
            "0: m1 #1 -> m1",
            "=",
            "=",
            "=",
            "=",
            "0: remove key",
        ],
        |bench, _| bench.ended(ApFrameEnd::Acknowledged),
    );
    for end in [ApFrameEnd::Unacknowledged, ApFrameEnd::NotSent] {
        check(
            "an end without an answer",
            ["=", "=", "=", "=", "=", "=", "=", "0: remove key"],
            |bench, _| bench.ended(end),
        );
    }
}

#[test]
fn the_key_s_end_sends_message3() {
    check(
        "the key is written",
        ["=", "=", "=", "=", "0: m3 #2 -> m3", "=", "=", "="],
        |bench, _| bench.key_ended(0),
    );
}

#[test]
fn a_removed_client_is_told_and_leaves() {
    let told = "0: link ended, 0: deauthentication 2 -> leaving";
    check(
        "remove",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            "0: link ended -> leaving",
            told,
            told,
            told,
            told,
            "=",
        ],
        |bench, client| {
            let present = !matches!(bench.state(0), "free" | "leaving");
            assert_eq!(bench.ap.remove(client.individual()).is_ok(), present);
            bench.steps()
        },
    );
}

#[test]
fn a_stop_ends_every_client_and_then_the_group_key() {
    let told = "0: link ended, 0: disassociation 2 -> leaving";
    check(
        "stop",
        [
            "remove group key",
            "0: deauthentication 2 -> leaving",
            "0: link ended -> leaving",
            told,
            told,
            told,
            told,
            "=",
        ],
        |bench, _| {
            bench.ap.stop().unwrap();
            bench.steps()
        },
    );
}

#[test]
fn a_data_frame_without_a_link_is_answered_by_the_sender_s_state() {
    check(
        "a stranger's data",
        [
            "reply: deauthentication 6",
            "reply: deauthentication 7",
            "=",
            "=",
            "=",
            "=",
            "=",
            "=",
        ],
        |bench, client| {
            bench.ap.stranger(client.individual());
            bench.steps()
        },
    );
}

#[test]
fn a_sleeping_client_s_link_and_the_group_are_held() {
    let held = "group Held, 0: link Held";
    check(
        "asleep",
        ["=", "=", "=", "=", "=", "=", held, "="],
        |bench, _| {
            bench.ap.power(place(0), StaPowerManagement::PowerSave);
            bench.steps()
        },
    );
    let carried = "group Held, 0: link Held, group Carrying, 0: link Carrying";
    check(
        "asleep and awake again",
        ["=", "=", "=", "=", "=", "=", carried, "="],
        |bench, _| {
            let mut did = Vec::new();
            for power in [StaPowerManagement::PowerSave, StaPowerManagement::Active] {
                bench.ap.power(place(0), power);
                did.push(bench.steps());
            }
            did.retain(|steps| !steps.is_empty());
            did.join(", ")
        },
    );
}

#[test]
fn time_ends_what_nobody_answers() {
    check(
        "the next deadline",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            // Its response is still out.
            "0: link ended -> leaving",
            "0: m1 #2",
            "=",
            "0: m3 #3",
            "0: link ended, 0: disassociation 4 -> leaving",
            "=",
        ],
        |bench, _| {
            let Some(due) = bench.ap.poll_deadline() else {
                return String::new();
            };
            // One moment earlier nothing is due.
            bench.now = due.as_micros() - 1;
            assert_eq!(bench.steps(), "");
            bench.now = due.as_micros();
            bench.steps()
        },
    );
}
