//! Every input against every state of a client: the table of the design, in
//! the test's own words. Each cell runs on a fresh access point, whose client
//! was brought to the state through the public inputs.

use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::he::{
    BssColor, HeAdvertisement, HeLocalCapabilities, HeMacCapabilities, HeMcsNssSupport,
    HeOperationFields, HePhyCapabilities,
};

/// The states, in the tables' order.
const STATES: [&str; 8] = [
    "free",
    "authenticated",
    "associating",
    "m1",
    "asked",
    "m3",
    "authorized",
    "leaving",
];

/// Bring `client` to `state` in place 0. In `associating` and
/// `leaving` the frame is on its way, in `asked` the question for the group's number, whose lane
/// holds its words from then on; in the others nothing is.
pub(super) fn bring(bench: &mut Bench<'_>, client: &mut Client, state: &str) {
    use FrameEnd::Delivered;
    let position = STATES.iter().position(|name| *name == state).unwrap();
    let last = position.min(6);
    if last >= 1 {
        if client.akm == Akm::Sae {
            assert_eq!(client.prove(bench), "sae: commit 126, sae: confirm 0");
        } else {
            assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
            assert_eq!(bench.ended(Delivered), "");
        }
    }
    if last >= 2 {
        assert_eq!(
            bench.hear(&client.association()),
            "0: link made, 0: association 0"
        );
    }
    if last >= 3 {
        assert_eq!(bench.ended(Delivered), "0: m1 #1");
        client.learn(&bench.frame);
        assert_eq!(bench.ended(Delivered), "");
    }
    if last == 4 {
        bench.holds_words();
        assert_eq!(bench.hear(&client.message2()), "0: asks");
    }
    if last >= 5 {
        assert_eq!(bench.hear(&client.message2()), "0: m3 #2 behind its key");
        assert_eq!(bench.ended(Delivered), "");
    }
    if last >= 6 {
        assert_eq!(bench.hear(&client.message4()), "0: link carries, 0: joined");
    }
    if position == 7 {
        bench.ap.remove(client.individual()).unwrap();
        assert_eq!(
            bench.steps(),
            if client.protects() {
                "0: protected deauthentication 2, then its link's end"
            } else {
                "0: deauthentication 2, then its link's end"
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

/// What a stop did behind its first word, that the network closes.
pub(super) fn stops(bench: &mut Bench<'_>) -> String {
    let did = bench.steps();
    let behind = did.strip_prefix("bss closes").expect("it is the first");
    behind.trim_start_matches(", ").to_string()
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
        let first = format!("0: link made, 0: {response} 0 -> associating");
        let again = format!("0: link ended, {first}");
        check(
            response,
            [
                "reply: deauthentication 9",
                &first,
                // The response is out: the new one waits for its end.
                "0: link ended, 0: link made",
                &again,
                // The question is out: its end comes first.
                "-> associating",
                &again,
                &again,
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
        (&RSN[..], "0: link made, 0: association 0"),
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
/// QoS no agreement.) So has the EAPOL that goes to it.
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
            "0: link made, 0: association 0"
        );
        let facts = bench.made.expect("its link was made");
        assert_eq!(facts.qos, qos);
        let link = bench.link.expect("and told to the engine");
        assert_eq!(link.link.ends.peer_qos(), qos);
        assert_eq!(link.link.ht.is_some(), !ht.is_empty());
        assert_eq!(link.link.management, FrameProtection::Unprotected);
        // The rates of its link start from what the request said and how it was heard.
        assert_eq!(link.rates.metric, METRIC);
        assert_eq!(link.rates.peer.legacy_rates, facts.legacy_rates);
        assert_eq!(link.rates.peer.format.ht().is_some(), !ht.is_empty());
        assert_eq!(matches!(facts.format, ClientFormat::Ht(_)), !ht.is_empty());
        assert_eq!(bench.ended(FrameEnd::Delivered), "0: m1 #1");
        assert_eq!(bench.frame[0] & 0x80 != 0, qos == PeerQos::Qos);
    }
}

/// What an access point of HE-MCS 0 to 7 says of its HE.
const HE: HeAdvertisement = HeAdvertisement::new(
    HeLocalCapabilities {
        mac: HeMacCapabilities::from_bytes([0; 6]),
        phy: HePhyCapabilities::from_bytes([0; 11]),
        receive: HeMcsNssSupport::Mcs0To7,
        transmit: HeMcsNssSupport::Mcs0To7,
    },
    HeOperationFields::from_bytes([0; 6]),
    HeMcsNssSupport::Mcs0To7,
);

const WITH_HE: Advertisement = ADVERTISEMENT.with_he(HE);

/// An access point of `advertisement` whose network of `width` is on its way, and the color that its data goes by.
fn of_he<'p>(
    place: &'p mut MaybeUninit<ApRoom<'p>>,
    advertisement: &'static Advertisement,
    width: ChannelWidth,
) -> (Bench<'p>, Option<u8>) {
    let config = ApConfig {
        advertisement,
        ..config()
    };
    let mut bench = Bench::by(place, config, permits(AP_FRAME_CAPACITY));
    bench.network = profile(wpa2(), CLIENTS);
    let channel = Channel::ghz2_4(6, width).unwrap();
    let [channel] = BssChannel::all(&TEST_DOMAIN, &ADVERTISEMENT, [channel]).unwrap();
    bench
        .ap
        .start(&bench.network, channel, INTERVAL, &mut bench.random)
        .unwrap();
    assert_eq!(bench.steps(), "bss starts");
    let (facts, _) = bench.starting.as_ref().unwrap();
    let said = facts.says.he.map(|he| he.color());
    assert_eq!(facts.bss.color, said.unwrap_or(BssColor::ZERO));
    let color = said.map(BssColor::get);
    assert_eq!(bench.started(Ok(())), "started");
    (bench, color)
}

/// A network has HE where the access point has it and begins 20 MHz wide, with a color of its own (IEEE Std 802.11-2024,
/// 26.17.3.2).
#[test]
fn a_network_of_20_mhz_has_the_access_point_s_he_and_a_color() {
    use ChannelWidth::{Mhz20, Mhz40Above};
    for (he, width, colored) in [
        (&WITH_HE, Mhz20, true),
        (&WITH_HE, Mhz40Above, false),
        (&ADVERTISEMENT, Mhz20, false),
    ] {
        let mut slot = MaybeUninit::uninit();
        let (_, color) = of_he(&mut slot, he, width);
        assert_eq!(color.is_some(), colored, "{width:?}");
        assert!(color.is_none_or(|color| (1..=63).contains(&color)));
    }
}

/// A client is served by HE where the network has it and the client says HT and HE-MCS 0 to 7 of one stream both ways
/// (26.17.1, 27.1.1); else by what is left. It is answered with the network's HE where it is served so, and nowhere else.
#[test]
fn a_client_is_served_by_he_where_both_have_it() {
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let ht = oer_protocols_ieee80211_wire::ht::ht_capability_ie(ADVERTISEMENT.ht, channel);
    let color = BssColor::new(1).unwrap();
    let whole: [u8; 24] = *HE.network(color).elements().first_chunk().unwrap();
    let mut deaf = whole;
    // It receives no HE-MCS of one stream.
    deaf[20] = 0xff;
    for (access_point, ht, he, expected) in [
        (&WITH_HE, &ht[..], &whole[..], PhyFormat::He),
        (&WITH_HE, &ht, &[], PhyFormat::Ht),
        (&WITH_HE, &ht, &deaf, PhyFormat::Ht),
        (&WITH_HE, &[], &whole, PhyFormat::NonHt),
        (&ADVERTISEMENT, &ht, &whole, PhyFormat::Ht),
    ] {
        let mut slot = MaybeUninit::uninit();
        let (mut bench, _) = of_he(&mut slot, access_point, ChannelWidth::Mhz20);
        let mut client = Client::new(1);
        bring(&mut bench, &mut client, "authenticated");
        let wmm = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
        let elements = Client::elements(&[&RSN[..], ht, he, &wmm].concat());
        assert_eq!(
            bench.hear(&client.association_with(&elements)),
            "0: link made, 0: association 0"
        );
        let link = bench.link.expect("the engine is told of its link");
        assert_eq!(link.rates.peer.format.mode().format(), expected);
        assert_eq!(link.link.ht.is_some(), !ht.is_empty());
        // HE Capabilities and HE Operation, one behind the other.
        let answered = bench
            .frame
            .windows(27)
            .any(|octets| octets[..3] == [255, 22, 35] && octets[24..] == [255, 7, 36]);
        assert_eq!(answered, expected == PhyFormat::He, "{expected:?}");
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
        "-> leaving",
        "0: link ended, 0: left Departed -> free",
        "0: link ended, 0: left Departed -> free",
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
    let taken = "0: m3 #2 behind its key -> m3";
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
    let ended = "0: deauthentication 2, then its link's end -> leaving";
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
    let opened = "0: link carries, 0: joined -> authorized";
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
            "0: left Removed -> free",
        ],
        |bench, _| bench.ended(FrameEnd::Delivered),
    );
    for end in [FrameEnd::NotAcknowledged, NOT_SENT] {
        check(
            "an end without an answer",
            ["=", "=", "=", "=", "=", "=", "=", "0: left Removed -> free"],
            |bench, _| bench.ended(end),
        );
    }
}

#[test]
fn the_group_s_number_sends_message3() {
    check(
        "the engine answers",
        [
            "=",
            "=",
            "=",
            "=",
            "0: m3 #2 behind its key -> m3",
            "=",
            "=",
            "=",
        ],
        |bench, _| bench.words_end(),
    );
}

#[test]
fn a_removed_client_is_told_and_leaves() {
    let told = "0: deauthentication 2, then its link's end -> leaving";
    check(
        "remove",
        [
            "=",
            "0: deauthentication 2 -> leaving",
            "-> leaving",
            told,
            "-> leaving",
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
    let told = "0: disassociation 8, then more -> leaving";
    check(
        "stop",
        [
            "bss stops",
            "0: deauthentication 3 -> leaving",
            "-> leaving",
            told,
            "-> leaving",
            told,
            told,
            "=",
        ],
        |bench, _| {
            bench.ap.stop().unwrap();
            stops(bench)
        },
    );
}

#[test]
fn a_data_frame_without_a_link_is_answered_by_the_sender_s_state() {
    check(
        "a stranger's data",
        [
            "reply: deauthentication 6",
            "reply: disassociation 7",
            "=",
            "=",
            "=",
            "=",
            "=",
            "=",
        ],
        |bench, client| {
            bench.ap.stranger(at(bench.now), client.individual());
            bench.steps()
        },
    );
}

#[test]
fn time_ends_what_nobody_answers() {
    check(
        "the next deadline",
        [
            // By the day's end.
            "the group goes under 2",
            "0: deauthentication 2 -> leaving",
            // Its response is still out.
            "-> leaving",
            "0: m1 #2",
            "=",
            "0: m3 #3",
            "0: disassociation 4, then more -> leaving",
            // Behind who leaves.
            "the group goes under 2",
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

/// The Listen Interval of an association request, behind its capabilities.
fn listens(mut request: Vec<u8>, beacons: u16) -> Vec<u8> {
    request[26..28].copy_from_slice(&beacons.to_le_bytes());
    request
}

/// The policy lets a client sleep for twenty beacons: so many are taken, and one more is refused in
/// every state, an association anew among them, with nothing of the client changed. The longest that
/// the field can say, two hours, is one of those.
#[test]
fn a_client_that_would_sleep_too_long_is_refused_and_left_as_it_is() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bring(&mut bench, &mut client, "authenticated");
    let request = listens(client.association(), 20);
    assert_eq!(bench.hear(&request), "0: link made, 0: association 0");
    let link = bench.link.expect("the engine was told");
    assert_eq!(link.link.sleeps, POLICY.sleep.get());
    for beacons in [21, u16::MAX] {
        check(
            "association for too long a sleep",
            refused("reply: association 51"),
            |bench, client| bench.hear(&listens(client.association(), beacons)),
        );
        check(
            "reassociation for too long a sleep",
            refused("reply: reassociation 51"),
            |bench, client| bench.hear(&listens(client.reassociation(), beacons)),
        );
    }
}
