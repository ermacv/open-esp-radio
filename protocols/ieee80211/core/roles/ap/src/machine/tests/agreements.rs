//! The agreements for what the access point sends to a client, beside the rest of what it does with it.

use super::*;
use FrameEnd::{Delivered, NotAcknowledged};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    Idleness, TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckRetry,
};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckWindow, DelbaInitiator, encode_delba,
};

static AGREEMENTS: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
    window: BlockAckWindow::constant::<8>(),
    negotiation_timeout: NonZeroDuration::constant::<100_000>(),
    retry: TxBlockAckRetry {
        attempts: core::num::NonZeroU8::new(2).unwrap(),
        interval: Duration::from_millis(10),
    },
    idle: Idleness::Never,
    member_attempts: core::num::NonZeroU8::new(4).unwrap(),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};

/// What a station of HT with QoS says of itself: an HT Capabilities element and the WMM Information.
fn capable() -> Vec<u8> {
    let mut more = vec![45, 26, 0x0c, 0x10, 3, 0xff];
    more.resize(28, 0);
    more.extend_from_slice(&[221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0]);
    more
}

fn of(tid: WmmUserPriority) -> Priorities {
    Priorities::EMPTY.with(tid)
}

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP5: WmmUserPriority = WmmUserPriority::UP5;

/// The body of the client's answer that grants the last request.
fn grants(bench: &Bench<'_>) -> Vec<u8> {
    let request = bench.ask.expect("a request").body(SequenceNumber::ZERO);
    [&[3, 1, request[2], 0, 0][..], &request[3..7]].concat()
}

/// The recipient's DELBA of `tid`.
fn leaves(tid: WmmUserPriority) -> Vec<u8> {
    encode_delba(
        tid.tid(),
        DelbaInitiator::Recipient,
        ReasonCode::UNSPECIFIED,
    )
    .to_vec()
}

/// An access point that negotiates, with one client that can: of WPA3, whose management frames are
/// protected, or of an open network.
fn on_a_client(protected: bool, body: impl FnOnce(&mut Bench<'_>, &mut Client)) {
    let mut place = MaybeUninit::uninit();
    let mut config = config();
    config.policy = ApPolicy::new(ApPolicyValues {
        agreements: ClientAgreements::By(&AGREEMENTS),
        ..POLICY
    })
    .unwrap();
    let mut bench = Bench::by(&mut place, config, permits(AP_FRAME_CAPACITY));
    let security = if protected { wpa3() } else { ApSecurity::Open };
    bench.ap.set_profile(&profile(security, CLIENTS)).unwrap();
    bench.start();
    let mut client = if protected {
        Client::wpa3(1)
    } else {
        let mut open = Client::new(1);
        open.rsn.clear();
        open
    };
    client.more = capable();
    assert_eq!(joins(&mut bench, &mut client), "0: joined, 0: watches");
    body(&mut bench, &mut client);
}

/// The client comes in: what the machine did behind its last step.
fn joins(bench: &mut Bench<'_>, client: &mut Client) -> String {
    if client.akm == Akm::Sae {
        client.prove(bench);
    } else {
        bench.hear(&client.authentication());
        bench.ended(Delivered);
    }
    bench.hear(&client.association());
    if client.rsn.is_empty() {
        return bench.ended(Delivered);
    }
    bench.ended(Delivered);
    client.learn(&bench.frame);
    bench.ended(Delivered);
    bench.hear(&client.message2());
    bench.ended(Delivered);
    let did = bench.hear(&client.message4());
    did.replace("0: link carries, ", "")
}

/// The Block Ack Action `body` of the client, as its association has it: under its key, or open.
fn says(client: &mut Client, protected: bool, body: &[u8]) -> Vec<u8> {
    if protected {
        client.protected(13, body)
    } else {
        client.management(13, body)
    }
}

/// Data of a TID has the client asked, the engine hears its window, and its TIDs are watched again. The
/// client's DELBA ends the agreement, and the next data asks for another.
#[test]
fn a_client_grants_an_agreement_and_ends_it() {
    for protected in [false, true] {
        on_a_client(protected, |bench, client| {
            let link = bench.link.unwrap().link;
            assert_eq!(link.retry, Some(AggregateRetry { attempts: 4 }));
            assert_eq!(bench.watch_says(Watched::Wants(of(UP5))), "0: asks for 5");
            assert_eq!(
                bench.until,
                Some(at(bench.now).saturating_add(POLICY.frame.get()))
            );
            assert_eq!(bench.question_ended(Delivered), "");
            let answer = says(client, protected, &grants(bench));
            assert_eq!(bench.hear(&answer), "0: 5 has 8, 0: watches");
            let delba = says(client, protected, &leaves(UP5));
            assert_eq!(bench.hear(&delba), "0: 5 has nothing");
            assert_eq!(bench.watch_says(Watched::Wants(of(UP5))), "0: asks for 5");
        });
    }
}

/// Who protects its management frames is answered and left under its key alone: an open answer and an open
/// DELBA in its name change nothing.
#[test]
fn an_open_action_is_no_word_of_a_protected_client() {
    on_a_client(true, |bench, client| {
        bench.watch_says(Watched::Wants(of(UP0)));
        bench.question_ended(Delivered);
        let forged = client.management(13, &grants(bench));
        let dropped = ApReceived::Dropped(ApDrop::Unprotected);
        assert_eq!(bench.take(&forged, Integrity::Unverified), dropped);
        assert_eq!(bench.steps(), "");
        let answer = client.protected(13, &grants(bench));
        assert_eq!(bench.hear(&answer), "0: 0 has 8, 0: watches");
        let forged = client.management(13, &leaves(UP0));
        assert_eq!(bench.take(&forged, Integrity::Unverified), dropped);
        assert_eq!(bench.steps(), "");
    });
}

/// The end of each negotiation is told, and the last attempt without an answer closes the TID.
#[test]
fn the_engine_hears_of_every_end() {
    on_a_client(false, |bench, _| {
        bench.watch_says(Watched::Wants(of(UP0)));
        // It fell asleep, and was not asked: it costs nothing.
        assert_eq!(
            bench.question_ended(NOT_SENT),
            "0: 0 has nothing, 0: watches"
        );
        assert_eq!(bench.watch_says(Watched::Wants(of(UP0))), "0: asks for 0");
        assert_eq!(bench.question_ended(NotAcknowledged), "0: 0 has nothing");
        bench.now += 10_000;
        assert_eq!(bench.ap.poll_deadline(), Some(at(bench.now)));
        assert_eq!(bench.steps(), "0: asks for 0");
        assert_eq!(bench.question_ended(Delivered), "");
        bench.now += 100_000;
        assert_eq!(bench.ap.poll_deadline(), Some(at(bench.now)));
        assert_eq!(bench.steps(), "0: 0 has nothing, 0: watches");
        let (_, watched) = bench.watched[0];
        assert!(!watched.has(UP0) && watched.has(UP5));
    });
}

/// An idle agreement ends by a DELBA, which waits for the end of the engine's word.
#[test]
fn an_idle_agreement_ends_with_a_delba() {
    on_a_client(false, |bench, client| {
        bench.watch_says(Watched::Wants(of(UP0)));
        bench.question_ended(Delivered);
        let answer = client.management(13, &grants(bench));
        bench.hear(&answer);
        bench.holds_words();
        assert_eq!(bench.watch_says(Watched::Idle(of(UP0))), "0: 0 has nothing");
        assert_eq!(bench.words_end(), "0: ends 0 by 37, 0: watches");
        // Nobody waits for what came of it.
        assert_eq!(bench.question_ended(NotAcknowledged), "");
    });
}

/// Whether a client is there is asked first: while that runs it is asked for no agreement, and a request that
/// is out keeps the first question from nobody.
#[test]
fn an_sa_query_goes_before_a_request_for_an_agreement() {
    on_a_client(true, |bench, client| {
        // Somebody asks to associate in the client's name.
        bench.hear(&client.association());
        bench.reply_ended();
        assert_eq!(
            bench.watch_says(Watched::Wants(of(UP0))),
            "",
            "the client is asked whether it is there"
        );
        let request = bench
            .sent
            .iter()
            .rev()
            .find(|sent| sent[0] == 0xd0)
            .unwrap();
        let identifier =
            u16::from_le_bytes([request[request.len() - 2], request[request.len() - 1]]);
        bench.ended(Delivered);
        let answer = client.sa_query(1, identifier);
        assert_eq!(bench.hear(&answer), "0: asks for 0");
    });
}

/// A client that begins anew or leaves takes its agreements along: it is told nothing of them, and the
/// watch of its last link ends before the next link is made.
#[test]
fn agreements_end_with_their_association() {
    on_a_client(false, |bench, client| {
        bench.watch_says(Watched::Wants(of(UP0)));
        bench.question_ended(Delivered);
        let answer = client.management(13, &grants(bench));
        bench.hear(&answer);
        assert_eq!(bench.hear(&client.association()), "0: link ended");
        let did = bench.watch_says(Watched::Over);
        assert!(did.starts_with("0: link made"), "{did}");
        assert_eq!(bench.ended(Delivered), "0: joined, 0: watches");
        assert_eq!(bench.hear(&answer), "", "it is of the last association");
        let leaves = client.management(10, &[8, 0]);
        assert_eq!(bench.hear(&leaves), "0: link ended");
        assert_eq!(bench.watch_says(Watched::Over), "0: left Departed");
        assert!(bench.ap.courier.quiet());
    });
}

/// The network's stop waits for the watch of each client.
#[test]
fn a_stop_waits_for_the_watch() {
    on_a_client(false, |bench, _| {
        bench.ap.stop().unwrap();
        let did = bench.steps();
        assert!(!did.contains("bss stops"), "{did}");
        for _ in 0..3 {
            bench.ended(Delivered);
        }
        let did = bench.watch_says(Watched::Over);
        assert_eq!(did, "0: left Stopped, bss stops");
    });
}

/// A client without HT or without QoS is not watched, and neither is one of a network that negotiates nothing.
#[test]
fn a_client_that_admits_no_agreement_is_not_watched() {
    on_a_client(false, |bench, _| {
        for (last, more) in [(2, Vec::new()), (3, capable()[..28].to_vec())] {
            let mut other = Client::new(last);
            other.rsn.clear();
            other.more = more;
            let place = usize::from(last) - 1;
            bench.hear(&other.authentication());
            bench.end_of(place, Delivered);
            bench.hear(&other.association());
            assert_eq!(bench.end_of(place, Delivered), format!("{place}: joined"));
        }
    });
}
