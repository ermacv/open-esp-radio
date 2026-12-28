//! A network of WPA2 and WPA3: each client is admitted by the way that it asks for, and has the key of
//! that way.

use super::table::{bring, check_on};
use super::*;
use FrameEnd::Delivered;

const fn rsn(akm: Akm, management: FrameProtection) -> LinkSecurity {
    LinkSecurity::Rsn { akm, management }
}

#[test]
fn each_client_joins_by_its_own_way_beside_the_others() {
    use FrameProtection::{Protected, Unprotected};
    /// A kind of client, and how its link is protected.
    type Way = (fn(u8) -> Client, LinkSecurity);
    let ways: [Way; 4] = [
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
