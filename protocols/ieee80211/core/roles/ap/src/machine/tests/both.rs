//! A network of WPA2 and WPA3: each client is admitted by the way that it asks for, and has the key of
//! that way.

use super::table::{bring, check_on};
use super::*;
use FrameEnd::Delivered;
use oer_protocols_ieee80211_testing_model::engines::software;

/// A client by its number, and what is expected of it.
type Kind<W> = (fn(u8) -> Client, W);

const fn rsn(akm: Akm, management: FrameProtection) -> LinkSecurity {
    LinkSecurity::Rsn { akm, management }
}

#[test]
fn each_client_joins_by_its_own_way_beside_the_others() {
    use FrameProtection::{Protected, Unprotected};
    let ways: [Kind<LinkSecurity>; 4] = [
        (Client::new, rsn(Akm::Psk, Unprotected)),
        (Client::able, rsn(Akm::Psk, Protected)),
        (Client::sha256, rsn(Akm::PskSha256, Protected)),
        (Client::wpa3, rsn(Akm::Sae, Protected)),
    ];
    for shift in 0..ways.len() {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, both(), CLIENTS);
        let clients = ways.iter().cycle().skip(shift).take(CLIENTS);
        for (at_place, (client, security)) in clients.enumerate() {
            let mut client = client(u8::try_from(at_place).unwrap() + 1);
            bench.admit(&mut client, at_place);
            assert_eq!(bench.joined, Some(*security));
            let LinkSecurity::Rsn { management, .. } = *security else {
                panic!("each of them has a key");
            };
            assert_eq!(bench.link.unwrap().link.management, management);
        }
    }
}

/// The PMK of a client's messages is that of its association, whatever its address proved before: here
/// it joined by SAE, left, and joins by the pre-shared key.
#[test]
fn a_client_that_comes_back_by_the_other_way_has_the_key_of_that_way() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, both(), CLIENTS);
    let mut first = Client::wpa3(1);
    bench.admit(&mut first, 0);
    let leave = first.protected(12, &[3, 0]);
    assert_eq!(bench.hear(&leave), "0: link ended, 0: left Departed");
    let mut again = Client::able(1);
    again.sequence = first.sequence;
    bench.admit(&mut again, 0);
    assert_eq!(
        bench.joined,
        Some(rsn(Akm::Psk, FrameProtection::Protected))
    );
}

/// A client that proved itself by SAE and asks for the pre-shared key.
fn asks_for_less(bench: &mut Bench<'_>, client: &mut Client) -> String {
    let rsn = Client::able(1).rsn;
    let request = client.association_with(&Client::elements(&rsn));
    bench.hear(&request)
}

#[test]
fn a_client_proven_by_sae_is_not_admitted_by_the_pre_shared_key() {
    let refused = "reply: association 43";
    check_on(
        both,
        Client::wpa3,
        "a request by the pre-shared key",
        [
            "reply: deauthentication 9",
            refused,
            refused,
            refused,
            refused,
            refused,
            // It is asked whether it holds its association.
            "0: protected query 9252, reply: association 30",
            "=",
        ],
        |bench, client| {
            bench.random = Random::Next(2);
            asks_for_less(bench, client)
        },
    );
}

/// The proof ends with the association: who lost it comes back by either way.
#[test]
fn an_authorized_client_that_does_not_answer_comes_back_by_the_pre_shared_key() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, both(), CLIENTS);
    let mut client = Client::wpa3(1);
    bring(&mut bench, &mut client, "authorized");
    bench.now += 1;
    let mut back = Client::able(1);
    back.sequence = client.sequence;
    super::wpa3::asked(&mut bench, &back.association(), Delivered);
    assert_eq!(
        bench.hear(&back.association()),
        "0: protected disassociation 2, then more"
    );
    assert_eq!(
        bench.ended(Delivered),
        "0: link ended, 0: link made, 0: association 0"
    );
    assert_eq!(bench.ended(Delivered), "0: m1 #1");
    back.learn(&bench.frame);
    bench.ended(Delivered);
    assert_eq!(bench.hear(&back.message2()), "0: m3 #2 behind its key");
    bench.ended(Delivered);
    assert_eq!(bench.hear(&back.message4()), "0: link carries, 0: joined");
    assert_eq!(
        bench.joined,
        Some(rsn(Akm::Psk, FrameProtection::Protected))
    );
}

#[test]
fn open_system_admits_by_the_pre_shared_key_alone() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, both(), CLIENTS);
    let mut client = Client::wpa3(1);
    bench.hear(&client.authentication());
    bench.ended(Delivered);
    assert_eq!(bench.hear(&client.association()), "reply: association 53");
    bench.reply_ended();
    assert_eq!(
        asks_for_less(&mut bench, &mut client),
        "0: link made, 0: association 0"
    );
}

/// The network's word that its transition is over goes to who came by SAE, and to nobody who came by the
/// pre-shared key.
#[test]
fn the_end_of_the_transition_is_said_to_who_came_by_sae() {
    use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
    let security = ApSecurity::Wpa2AndWpa3 {
        pmk: Pmk::from_bytes(PMK),
        credential: credential(),
        transition: PersonalTransition::Over,
        overriding: RsnOverriding::Without,
    };
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, security, CLIENTS);
    let kinds: [Kind<bool>; 2] = [(Client::able, false), (Client::wpa3, true)];
    for (at_place, (client, hears)) in kinds.into_iter().enumerate() {
        let mut client = client(u8::try_from(at_place).unwrap() + 1);
        if client.akm == Akm::Sae {
            client.prove(&mut bench);
        } else {
            bench.hear(&client.authentication());
            bench.end_of(at_place, Delivered);
        }
        bench.hear(&client.association());
        bench.end_of(at_place, Delivered);
        client.learn(&bench.frame);
        bench.end_of(at_place, Delivered);
        bench.hear(&client.message2());
        let plain = told(&bench, &client);
        let said = plain
            .windows(7)
            .any(|octets| octets == PersonalTransition::over());
        assert_eq!(said, hears);
    }
}

/// The key data of the Message 3 that went last, to `client`.
fn told(bench: &Bench<'_>, client: &Client) -> Vec<u8> {
    let frame = message(&bench.frame);
    let mut wrapped = EapolKeyFrame::parse(&frame).unwrap().key_data().to_vec();
    oer_portable_crypto_modes::rfc3394::unwrap(
        &mut software().aes,
        &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(client.ptk().kek().as_bytes()),
        &mut wrapped,
    )
    .unwrap()
    .to_vec()
}

/// Bring `client` to its Message 3 in place 0: what it was told.
fn to_message3(bench: &mut Bench<'_>, client: &mut Client) -> Vec<u8> {
    bring(bench, client, "m3");
    told(bench, client)
}

/// Each joins by the element that it knows, and Message 3 has those that override for who reads them.
#[test]
fn a_network_that_overrides_its_element_serves_each_by_what_it_reads() {
    use FrameProtection::{Protected, Unprotected};
    let psk = rsn(Akm::Psk, Unprotected);
    let sae = rsn(Akm::Sae, Protected);
    let elements = ApSecurityPolicy::Wpa2AndWpa3(RsnOverriding::With).advertisement();
    let kinds: [Kind<(LinkSecurity, bool)>; 5] = [
        (Client::new, (psk, false)),
        // The element says no protection, so there is none, whatever the client is able to.
        (Client::able, (psk, false)),
        (
            |last| Client::able(last).naming(RsnVariant::Rsne),
            (psk, true),
        ),
        (
            |last| Client::wpa3(last).naming(RsnVariant::RsneOverride),
            (sae, true),
        ),
        // One that knows of SAE from elsewhere.
        (Client::wpa3, (sae, false)),
    ];
    for (client, (security, reads)) in kinds {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, overridden(), CLIENTS);
        let mut client = client(1);
        let told = to_message3(&mut bench, &mut client);
        assert!(told.starts_with(elements.rsne()));
        let overriding = elements.overriding();
        let has = told
            .windows(overriding.len())
            .any(|octets| octets == overriding);
        assert_eq!(has, reads);
        assert_eq!(bench.hear(&client.message4()), "0: link carries, 0: joined");
        assert_eq!(bench.joined, Some(security));
    }
}

/// Message 2 names what the request did: another name, or none, is somebody's between the two.
#[test]
fn a_message2_that_names_another_element_ends_the_handshake() {
    for selection in [
        None,
        Some(RsnVariant::Rsne),
        Some(RsnVariant::RsneOverride2),
    ] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, overridden(), CLIENTS);
        let mut client = Client::wpa3(1).naming(RsnVariant::RsneOverride);
        bring(&mut bench, &mut client, "m1");
        client.selection = selection;
        bench.hear(&client.message2());
        assert_eq!(bench.state(0), "leaving");
    }
}

/// Hunting and pecking of a client that is able of better is refused where it heard of better.
#[test]
fn a_client_that_did_not_hear_of_hash_to_element_joins_by_hunting_and_pecking() {
    for (names, answer) in [
        (false, "0: link made, 0: association 0"),
        (true, "reply: association 1"),
    ] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, overridden(), CLIENTS);
        let mut client = Client::wpa3(1);
        if names {
            client = client.naming(RsnVariant::RsneOverride);
        }
        client.method = SaePwe::HuntingAndPecking;
        client.prove(&mut bench);
        assert_eq!(bench.hear(&client.association()), answer);
    }
}
